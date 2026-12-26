use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use image::ImageFormat;

use super::{CHUNK, Document, MAX_BYTES, Skip, office, running};

pub(super) fn read(mut file: &File, path: &Path, stop: &AtomicBool) -> Result<Document, Skip> {
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_str()
        .ok_or(Skip::InvalidName)?
        .to_ascii_lowercase();
    if matches!(
        extension.as_str(),
        "doc" | "xls" | "xlsb" | "docm" | "xlsm" | "ppt" | "pptx" | "pdf" | "rtf" | "odt" | "ods"
    ) {
        return Err(Skip::Unsupported);
    }
    let before = file.metadata()?;
    if !before.is_file() {
        return Err(Skip::Special);
    }
    let len = usize::try_from(before.len()).map_err(|_| Skip::TooLarge)?;
    let web_page = matches!(extension.as_str(), "html" | "htm");
    if len > MAX_BYTES || web_page && len > 1024 * 1024 {
        return Err(Skip::TooLarge);
    }
    let office = matches!(extension.as_str(), "docx" | "xlsx");
    let mut bytes = Vec::with_capacity(len.min(CHUNK));
    while bytes.len() < len {
        running(stop)?;
        let start = bytes.len();
        bytes.resize((start + CHUNK).min(len), 0);
        file.read_exact(&mut bytes[start..])?;
        if start == 0 {
            if !office && !matches!(bytes.as_slice(), [0xff, 0xfe, ..] | [0xfe, 0xff, ..]) {
                if matches!(
                    image::guess_format(&bytes),
                    Ok(ImageFormat::Jpeg
                        | ImageFormat::Png
                        | ImageFormat::Gif
                        | ImageFormat::Tiff
                        | ImageFormat::WebP)
                ) {
                    return Err(Skip::Unsupported);
                }
                if len > CHUNK
                    && (bytes.contains(&0)
                        || std::str::from_utf8(&bytes).is_err_and(|e| e.error_len().is_some()))
                {
                    return Err(Skip::Encoding);
                }
            }
            bytes.reserve_exact(len - bytes.len());
        }
    }
    let after = file.metadata()?;
    if before.len() != after.len() || before.modified()? != after.modified()? {
        return Err(Skip::Changed);
    }
    running(stop)?;
    let mut unread = Vec::new();
    let text = match extension.as_str() {
        "docx" => office::word(&bytes, stop, &mut unread)?,
        "xlsx" => office::excel(&bytes, stop, &mut unread)?,
        _ => {
            let text = decode(bytes)?;
            if text.contains('\0') {
                return Err(Skip::Encoding);
            }
            if web_page { html(&text, stop)? } else { text }
        }
    };
    running(stop)?;
    Ok(Document {
        path: path.to_owned(),
        source_bytes: len,
        unread,
        text,
    })
}

fn decode(bytes: Vec<u8>) -> Result<String, Skip> {
    let decode_unit = match bytes.as_slice() {
        [0xff, 0xfe, ..] => u16::from_le_bytes,
        [0xfe, 0xff, ..] => u16::from_be_bytes,
        _ => {
            let mut text = String::from_utf8(bytes).map_err(|_| Skip::Encoding)?;
            if text.starts_with('\u{feff}') {
                text.drain(..3);
            }
            return Ok(text);
        }
    };
    let (units, tail) = bytes[2..].as_chunks::<2>();
    if !tail.is_empty() {
        return Err(Skip::Encoding);
    }
    char::decode_utf16(units.iter().copied().map(decode_unit))
        .collect::<Result<_, _>>()
        .map_err(|_| Skip::Encoding)
}

#[derive(Default)]
struct PageText {
    text: String,
    hidden: bool,
}

impl TokenSink for PageText {
    type Handle = ();

    fn process_token(&mut self, token: Token, _: u64) -> TokenSinkResult<()> {
        match token {
            Token::CharacterTokens(chars) if !self.hidden => self.text.push_str(&chars),
            Token::TagToken(tag) => {
                let name = tag.name.as_ref();
                let start = matches!(tag.kind, TagKind::StartTag);
                match name {
                    "script" | "style" | "iframe" | "noembed" | "noframes" => {
                        self.hidden = start;
                        if start {
                            return TokenSinkResult::RawData(if name == "script" {
                                RawKind::ScriptData
                            } else {
                                RawKind::Rawtext
                            });
                        }
                    }
                    "title" | "textarea" if start => {
                        return TokenSinkResult::RawData(RawKind::Rcdata);
                    }
                    "br" | "p" | "div" | "li" | "tr" | "td" | "title" | "h1" | "h2" | "h3"
                    | "h4" | "h5" | "h6"
                        if !self.text.is_empty() && !self.text.ends_with('\n') =>
                    {
                        self.text.push('\n');
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn html(mut source: &str, stop: &AtomicBool) -> Result<String, Skip> {
    let mut tokenizer = Tokenizer::new(PageText::default(), TokenizerOpts::default());
    let mut input = BufferQueue::default();
    while !source.is_empty() {
        running(stop)?;
        let (chunk, rest) = source.split_at(source.floor_char_boundary(CHUNK));
        input.push_back(StrTendril::from(chunk));
        let _ = tokenizer.feed(&mut input);
        source = rest;
    }
    tokenizer.end();
    Ok(std::mem::take(&mut tokenizer.sink.text))
}

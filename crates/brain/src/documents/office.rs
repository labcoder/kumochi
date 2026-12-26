use std::io::{Cursor, Read};
use std::sync::atomic::AtomicBool;

use roxmltree::{Document, ParsingOptions};
use zip::ZipArchive;

use super::{CHUNK, Omission, Part, Skip, running};

mod excel;
pub(super) use excel::excel;

const MAX_PART: usize = 2 * 1024 * 1024;
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const COMPAT: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

fn archive(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, Skip> {
    let zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| Skip::Broken)?;
    if zip.len() > 512 {
        return Err(Skip::TooLarge);
    }
    Ok(zip)
}

fn inflate(mut file: impl Read, limit: usize, stop: &AtomicBool) -> Result<String, Skip> {
    let mut bytes = Vec::new();
    let mut block = vec![0; CHUNK];
    loop {
        running(stop)?;
        let count = file.read(&mut block).map_err(|_| Skip::Broken)?;
        if count == 0 {
            break;
        }
        if bytes.len() + count > limit {
            return Err(Skip::TooLarge);
        }
        bytes.extend_from_slice(&block[..count]);
    }
    String::from_utf8(bytes).map_err(|_| Skip::Encoding)
}

fn parse(xml: &str) -> Result<Document<'_>, Skip> {
    // Bound the parser's initial node/attribute reservations and inherited namespace sets too.
    if xml.matches(['<', '=']).count() > 180_000
        || xml.matches("xmlns").count() > 256
        || xml.split('<').any(|tag| tag.matches('=').count() > 128)
    {
        return Err(Skip::TooLarge);
    }
    Document::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 120_000,
            ..Default::default()
        },
    )
    .map_err(|_| Skip::Broken)
}

pub(super) fn word(
    bytes: &[u8],
    stop: &AtomicBool,
    unread: &mut Vec<Omission>,
) -> Result<String, Skip> {
    let mut zip = archive(bytes)?;
    let mut omit = |part, reason| {
        let omission = Omission { part, reason };
        if !unread.contains(&omission) {
            unread.push(omission);
        }
    };
    for name in zip.file_names() {
        let name = name.map_err(|_| Skip::Broken)?;
        if name.starts_with("word/header") && name.ends_with(".xml") {
            omit(Part::Header, Skip::Unsupported);
        } else if name.starts_with("word/footer") && name.ends_with(".xml") {
            omit(Part::Footer, Skip::Unsupported);
        } else if name == "word/comments.xml" {
            omit(Part::Comment, Skip::Unsupported);
        }
    }
    let part = zip.by_name("word/document.xml").map_err(|_| Skip::Broken)?;
    let xml = inflate(part, MAX_PART, stop)?;
    let doc = parse(&xml)?;
    let body = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name((WORD, "body")))
        .ok_or(Skip::Broken)?;
    if !doc.root_element().has_tag_name((WORD, "document")) {
        return Err(Skip::Broken);
    }
    let mut text = String::new();
    let mut skip_until = 0;
    for n in body.descendants().filter(roxmltree::Node::is_element) {
        running(stop)?;
        if n.range().start < skip_until {
            continue;
        }
        if n.has_tag_name((COMPAT, "Choice")) || n.has_tag_name((COMPAT, "Fallback")) {
            let parent = n.parent().ok_or(Skip::Broken)?;
            if parent.first_element_child() != Some(n) {
                skip_until = n.range().end;
            }
            continue;
        }
        if n.tag_name().namespace() != Some(WORD) {
            continue;
        }
        match n.tag_name().name() {
            "ins" | "del" | "moveFrom" | "moveTo" | "delText" => {
                omit(Part::Revision, Skip::Revision);
                if matches!(n.tag_name().name(), "del" | "moveFrom" | "delText") {
                    skip_until = n.range().end;
                }
            }
            "altChunk" => omit(Part::Embedded, Skip::Unsupported),
            "footnoteReference" => omit(Part::Footnote, Skip::Unsupported),
            "endnoteReference" => omit(Part::Endnote, Skip::Unsupported),
            "commentReference" => omit(Part::Comment, Skip::Unsupported),
            "headerReference" => omit(Part::Header, Skip::Unsupported),
            "footerReference" => omit(Part::Footer, Skip::Unsupported),
            "sym" => {
                omit(Part::Symbol, Skip::Unsupported);
                text.push('\u{fffc}');
            }
            "noBreakHyphen" => text.push('\u{2011}'),
            "softHyphen" => text.push('\u{ad}'),
            "t" => {
                for child in n.children() {
                    if !child.is_text() {
                        return Err(Skip::Broken);
                    }
                    text.push_str(child.text().ok_or(Skip::Broken)?);
                }
            }
            "tab" | "ptab" if !n.parent().is_some_and(|p| p.has_tag_name((WORD, "tabs"))) => {
                text.push('\t');
            }
            "p" if !text.is_empty() => text.push('\n'),
            "br" | "cr" => text.push('\n'),
            _ => {}
        }
    }
    Ok(text)
}

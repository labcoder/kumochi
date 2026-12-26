use std::io::{Cursor, Read};
use std::sync::atomic::AtomicBool;

use roxmltree::{Document, ParsingOptions};
use zip::ZipArchive;

use super::{CHUNK, Skip, running};

mod excel;
mod word;
pub(super) use excel::excel;
pub(super) use word::word;

const MAX_PART: usize = 2 * 1024 * 1024;

fn archive(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, Skip> {
    if bytes.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        let compound = cfb::CompoundFile::open(Cursor::new(bytes)).map_err(|_| Skip::Broken)?;
        if compound.is_stream("EncryptionInfo") && compound.is_stream("EncryptedPackage") {
            return Err(Skip::Password);
        }
        return Err(Skip::Broken);
    }
    let zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| Skip::Broken)?;
    if zip.len() > 512 {
        return Err(Skip::TooLarge);
    }
    for index in 0..zip.len() {
        if zip
            .by_index_data(index)
            .map_err(|_| Skip::Broken)?
            .encrypted()
        {
            return Err(Skip::Password);
        }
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

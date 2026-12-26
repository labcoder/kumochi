use std::fmt::Write as _;
use std::io::{Cursor, Read};
use std::sync::atomic::AtomicBool;

use calamine::{DataRef, Reader as _, SheetType, Xlsx};
use roxmltree::{Document, Node, ParsingOptions};
use time::{Date, Duration};
use zip::ZipArchive;

use super::{CHUNK, MAX_BYTES, Skip, running};

const MAX_PART: usize = 2 * 1024 * 1024;
const MAX_EXPANDED: usize = 12 * 1024 * 1024;
const MAX_CELL: usize = 32_767;
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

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

pub(super) fn word(bytes: &[u8], stop: &AtomicBool) -> Result<String, Skip> {
    let mut zip = archive(bytes)?;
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
    for n in body
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(WORD))
    {
        running(stop)?;
        match n.tag_name().name() {
            "ins" | "del" | "moveFrom" | "moveTo" | "delText" => return Err(Skip::Revision),
            "altChunk" | "fldSimple" | "instrText" => return Err(Skip::Unsupported),
            "t" => {
                for child in n.children() {
                    if !child.is_text() {
                        return Err(Skip::Broken);
                    }
                    text.push_str(child.text().ok_or(Skip::Broken)?);
                }
            }
            "tab" => text.push('\t'),
            "p" if !text.is_empty() => text.push('\n'),
            "br" | "cr" => text.push('\n'),
            _ => {}
        }
    }
    Ok(text)
}

/// Calamine decodes numeric cells through f64. Do not let a lossy conversion,
/// including a fractional date rounded to midnight, become an answer.
fn exact_number(value: &str) -> Result<(), Skip> {
    let short = if value.contains('.') {
        value.trim_end_matches('0').trim_end_matches('.')
    } else {
        value
    };
    let number = value.parse::<f64>().map_err(|_| Skip::Number)?;
    if !number.is_finite() || number.to_string() != short {
        return Err(Skip::Number);
    }
    Ok(())
}

fn check_cell(cell: Node<'_, '_>) -> Result<usize, Skip> {
    if cell.range().len() > 4 * MAX_CELL {
        return Err(Skip::TooLarge);
    }
    let style = cell
        .attribute("s")
        .unwrap_or("0")
        .parse::<usize>()
        .map_err(|_| Skip::Broken)?;
    let mut seen = false;
    for node in cell.children().filter(Node::is_element) {
        if node.has_tag_name("f") {
            return Err(Skip::Formula);
        }
        if !node.has_tag_name("v") {
            continue;
        }
        if seen || node.children().count() > 1 || node.first_child().is_some_and(|c| !c.is_text()) {
            return Err(Skip::Broken);
        }
        seen = true;
        let Some(value) = node.text() else {
            continue;
        };
        match cell.attribute("t") {
            None | Some("n") => exact_number(value)?,
            Some("s") => {
                value.parse::<u32>().map_err(|_| Skip::Broken)?;
            }
            _ => {}
        }
    }
    Ok(style)
}

fn check_excel(bytes: &[u8], stop: &AtomicBool) -> Result<(), Skip> {
    let mut zip = archive(bytes)?;
    let mut remaining = MAX_EXPANDED;
    let mut sheets = 0;
    let mut styles = 0;
    let mut max_style = 0;
    for i in 0..zip.len() {
        let part = zip.by_index(i).map_err(|_| Skip::Broken)?;
        if part.is_dir() && part.size() == 0 {
            continue;
        }
        let name = part.name().map_err(|_| Skip::Broken)?;
        if !name.ends_with(".xml") && !name.ends_with(".rels") {
            return Err(Skip::Unsupported);
        }
        let xml = inflate(part, remaining.min(MAX_PART), stop)?;
        remaining -= xml.len();
        let doc = parse(&xml)?;
        for node in doc.descendants().filter(Node::is_element) {
            running(stop)?;
            if node.attributes().any(|a| a.value().len() > 1024) {
                return Err(Skip::TooLarge);
            }
            match node.tag_name().name() {
                "c" => max_style = max_style.max(check_cell(node)?),
                "f" => return Err(Skip::Formula),
                "sheet" => sheets += 1,
                "xf" if node.parent().is_some_and(|p| p.has_tag_name("cellXfs")) => styles += 1,
                "t" if node.text().is_some_and(|s| s.len() > MAX_CELL) => {
                    return Err(Skip::TooLarge);
                }
                _ => {}
            }
        }
        if sheets > 64 || styles > 4096 {
            return Err(Skip::TooLarge);
        }
    }
    if max_style >= styles.max(1) {
        return Err(Skip::Broken);
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Epoch {
    Excel1900,
    Excel1904,
}

fn date(value: &calamine::ExcelDateTime, epoch: Epoch) -> Result<Date, Skip> {
    if !value.is_datetime() {
        return Err(Skip::Date);
    }
    let serial = value
        .as_f64()
        .to_string()
        .parse::<i64>()
        .map_err(|_| Skip::Date)?;
    if !(0..=2_958_465).contains(&serial) {
        return Err(Skip::Date);
    }
    let start = if matches!(epoch, Epoch::Excel1904) {
        Date::from_ordinal_date(1904, 1)
    } else {
        match serial {
            0 | 60 => return Err(Skip::Date),
            1..60 => Date::from_ordinal_date(1899, 365),
            _ => Date::from_ordinal_date(1899, 364),
        }
    };
    start
        .map_err(|_| Skip::Date)?
        .checked_add(Duration::days(serial))
        .ok_or(Skip::Date)
}

pub(super) fn excel(bytes: &[u8], stop: &AtomicBool) -> Result<String, Skip> {
    check_excel(bytes, stop)?;
    let mut book = Xlsx::new(Cursor::new(bytes)).map_err(|_| Skip::Broken)?;
    let epoch = if book.has_1904_epoch() {
        Epoch::Excel1904
    } else {
        Epoch::Excel1900
    };
    let sheets = book.sheets_metadata().to_vec();
    if sheets.is_empty() {
        return Err(Skip::Broken);
    }
    let mut text = String::new();
    for sheet in sheets {
        if sheet.typ != SheetType::WorkSheet {
            return Err(Skip::Unsupported);
        }
        writeln!(text, "[{}]", sheet.name).expect("writing a String");
        let mut cells = book
            .worksheet_cells_reader(&sheet.name)
            .map_err(|_| Skip::Broken)?;
        while let Some(cell) = cells.next_cell().map_err(|_| Skip::Broken)? {
            running(stop)?;
            let (row, col) = cell.get_position();
            if matches!(cell.get_value(), DataRef::Empty) {
                continue;
            }
            write!(text, "R{}C{}\t", row + 1, col + 1).expect("writing a String");
            match cell.get_value() {
                DataRef::Int(n) => text.push_str(&n.to_string()),
                DataRef::Float(n) => text.push_str(&n.to_string()),
                DataRef::DateTime(d) => text.push_str(&date(d, epoch)?.to_string()),
                DataRef::Bool(b) => text.push_str(if *b { "TRUE" } else { "FALSE" }),
                DataRef::String(s) | DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => {
                    if s.len() > MAX_CELL {
                        return Err(Skip::TooLarge);
                    }
                    text.push_str(s);
                }
                DataRef::SharedString(s) => {
                    if s.len() > MAX_CELL {
                        return Err(Skip::TooLarge);
                    }
                    text.push_str(s);
                }
                DataRef::Error(_) | DataRef::Empty => return Err(Skip::Broken),
            }
            text.push('\n');
            if text.len() > MAX_BYTES {
                return Err(Skip::TooLarge);
            }
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use calamine::{ExcelDateTime, ExcelDateTimeType};

    use super::*;

    #[test]
    fn both_workbook_epochs_and_no_invented_leap_day_or_rounded_time() {
        for (days, epoch, expected) in [
            (1.0, Epoch::Excel1900, Some("1900-01-01")),
            (59.0, Epoch::Excel1900, Some("1900-02-28")),
            (60.0, Epoch::Excel1900, None),
            (61.0, Epoch::Excel1900, Some("1900-03-01")),
            (0.0, Epoch::Excel1904, Some("1904-01-01")),
            (61.125, Epoch::Excel1904, None),
        ] {
            let value = ExcelDateTime::new(
                days,
                ExcelDateTimeType::DateTime,
                matches!(epoch, Epoch::Excel1904),
            );
            let output = date(&value, epoch).map(|day| day.to_string());
            assert_eq!(output.as_deref(), expected.ok_or(&Skip::Date));
        }
    }
}

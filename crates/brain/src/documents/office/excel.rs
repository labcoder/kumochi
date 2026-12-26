use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufReader, Cursor, Read};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use calamine::{DataRef, ExcelDateTime, Reader as _, SheetType, Xlsx};
use quick_xml::events::Event;

use super::{MAX_PART, Skip, archive, inflate, parse, running};
use crate::documents::{MAX_BYTES, Omission, Part};

const MAX_EXPANDED: u64 = 40 * 1024 * 1024;
const MAX_CELL: usize = 32_767;
const MAX_OMISSIONS: usize = 32_768;

#[derive(Default)]
struct Sheet {
    cells: Vec<Hint>,
    invalid: BTreeMap<usize, String>,
}

#[derive(Clone, Copy, Default)]
struct Hint {
    formula: bool,
    error: Option<Skip>,
}

/// Calamine converts through f64. Check the saved digits before losing them.
fn number(raw: &str) -> Result<(), Skip> {
    let value = raw.trim();
    if !value.is_empty() && value.len() <= 15 && value.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(());
    }
    let n = value.parse::<f64>().map_err(|_| Skip::Number)?;
    if !n.is_finite() {
        return Err(Skip::Number);
    }
    let count = digits(value).count();
    if count > 17 || (n == 0.0 && count != 0) {
        return Err(Skip::Number);
    }
    if (count > 15 || n.is_subnormal())
        && !digits(value).eq(digits(&format!("{n:e}")))
        && !digits(value).eq(digits(&format!("{n:.16e}")))
    {
        return Err(Skip::Number);
    }
    Ok(())
}

fn digits(value: &str) -> impl Iterator<Item = u8> + '_ {
    value
        .split(['e', 'E'])
        .next()
        .unwrap_or_default()
        .trim_end_matches(['0', '.'])
        .bytes()
        .filter(u8::is_ascii_digit)
        .skip_while(|b| *b == b'0')
}

fn cell_header(
    e: &quick_xml::events::BytesStart<'_>,
    address: &mut String,
    kind: &mut String,
) -> Result<Hint, Skip> {
    address.clear();
    kind.clear();
    let mut hint = Hint::default();
    for attr in e.attributes() {
        let attr = attr.map_err(|_| Skip::Broken)?;
        match attr.key.as_ref() {
            "r" if attr.value.len() <= 16 => address.push_str(&attr.value),
            "t" => kind.push_str(&attr.value),
            "s" if attr.value.parse::<usize>().is_err() => hint.error = Some(Skip::Broken),
            _ => {}
        }
    }
    Ok(hint)
}

/// Keep only flags in sheet order. Do not allocate a grid from dimensions.
fn scan(input: impl Read, limit: u64, stop: &AtomicBool) -> Result<(Sheet, u64), Skip> {
    let mut reader = quick_xml::Reader::from_reader(BufReader::new(input.take(limit + 1)));
    reader.config_mut().expand_empty_elements = true;
    let mut buf = Vec::new();
    let mut sheet = Sheet::default();
    let mut hint = Hint::default();
    let mut address = String::new();
    let mut kind = String::new();
    let mut value = false;
    let mut seen_value = false;
    let mut depth = 0_u32;
    let mut strings = 0;
    let mut in_data = false;
    let mut cell_start = None;
    loop {
        running(stop)?;
        buf.clear();
        let event = reader.read_event_into(&mut buf).map_err(|_| Skip::Broken)?;
        let pos = reader.buffer_position();
        if pos > limit || event.len() > 4 * MAX_CELL || depth > 128 {
            return Err(Skip::TooLarge);
        }
        match event {
            Event::Start(e) => {
                depth += 1;
                match e.local_name().as_ref() {
                    "sheetData" => in_data = true,
                    "sstItem" => return Err(Skip::Unsupported),
                    "si" => {
                        strings += 1;
                        if strings > 250_000 {
                            return Err(Skip::TooLarge);
                        }
                    }
                    "c" if in_data => {
                        if cell_start.replace(pos).is_some() {
                            return Err(Skip::Broken);
                        }
                        hint = cell_header(&e, &mut address, &mut kind)?;
                        seen_value = false;
                    }
                    "f" if cell_start.is_some() => hint.formula = true,
                    "v" if cell_start.is_some() => {
                        if seen_value {
                            return Err(Skip::Broken);
                        }
                        value = true;
                        seen_value = true;
                    }
                    _ => {}
                }
            }
            Event::End(e) => {
                depth = depth.checked_sub(1).ok_or(Skip::Broken)?;
                match e.local_name().as_ref() {
                    "sheetData" => in_data = false,
                    "v" => value = false,
                    "c" if in_data => {
                        let start = cell_start.take().ok_or(Skip::Broken)?;
                        if pos - start > 131_072 || sheet.cells.len() >= 1_000_000 {
                            return Err(Skip::TooLarge);
                        }
                        if hint.error.is_some() && !address.is_empty() {
                            if sheet.invalid.len() >= MAX_OMISSIONS {
                                return Err(Skip::TooLarge);
                            }
                            sheet.invalid.insert(sheet.cells.len(), address.clone());
                        }
                        sheet.cells.push(hint);
                    }
                    _ => {}
                }
            }
            Event::Text(t) if t.len() > MAX_CELL => return Err(Skip::TooLarge),
            Event::Text(t) if value => {
                let raw: &str = t.as_ref();
                match kind.as_str() {
                    "" | "n" if number(raw).is_err() => hint.error = Some(Skip::Number),
                    "s" if raw.trim().parse::<usize>().is_err() => hint.error = Some(Skip::Broken),
                    _ => {}
                }
            }
            Event::CData(_) | Event::GeneralRef(_)
                if value && matches!(kind.as_str(), "" | "n" | "s") =>
            {
                hint.error = Some(Skip::Number);
            }
            Event::Eof if depth == 0 => return Ok((sheet, pos)),
            Event::DocType(_) | Event::Eof => return Err(Skip::Broken),
            _ => {}
        }
    }
}

fn check(bytes: &[u8], stop: &AtomicBool) -> Result<BTreeMap<String, Sheet>, Skip> {
    let mut zip = archive(bytes)?;
    let mut remaining = MAX_EXPANDED;
    let mut paths = BTreeMap::new();
    let mut sheets = BTreeMap::new();
    let mut relations = BTreeMap::new();
    let names: Vec<_> = zip
        .file_names_raw()
        .map(|raw| {
            String::from_utf8_lossy(raw)
                .replace('\\', "/")
                .to_ascii_lowercase()
        })
        .collect();
    for (i, name) in names.into_iter().enumerate() {
        if name.starts_with("xl/worksheets/") && name.rsplit('.').next() == Some("xml")
            || name == "xl/sharedstrings.xml"
        {
            let part = zip.by_index(i).map_err(|_| Skip::Broken)?;
            let limit = if name == "xl/sharedstrings.xml" {
                12 << 20
            } else {
                32 << 20
            };
            let (sheet, used) = scan(part, remaining.min(limit), stop)?;
            remaining -= used;
            if sheets.insert(name, sheet).is_some() {
                return Err(Skip::Broken);
            }
            continue;
        }
        if !matches!(
            name.as_str(),
            "_rels/.rels"
                | "xl/workbook.xml"
                | "xl/_rels/workbook.xml.rels"
                | "xl/styles.xml"
                | "xl/theme/theme1.xml"
        ) {
            continue;
        }
        let part = zip.by_index(i).map_err(|_| Skip::Broken)?;
        let xml = inflate(part, MAX_PART, stop)?;
        remaining = remaining
            .checked_sub(u64::try_from(xml.len()).map_err(|_| Skip::TooLarge)?)
            .ok_or(Skip::TooLarge)?;
        let doc = parse(&xml)?;
        for node in doc.descendants().filter(roxmltree::Node::is_element) {
            if node.attributes().any(|a| a.value().len() > 4096) {
                return Err(Skip::TooLarge);
            }
            if node.has_tag_name("Relationship") {
                let target = node.attribute("Target").ok_or(Skip::Broken)?;
                let kind = node.attribute("Type").ok_or(Skip::Broken)?;
                if kind.ends_with("/officeDocument")
                    && !target
                        .strip_prefix('/')
                        .unwrap_or(target)
                        .eq_ignore_ascii_case("xl/workbook.xml")
                {
                    return Err(Skip::Unsupported);
                }
                if kind.ends_with("/worksheet") {
                    let id = node.attribute("Id").ok_or(Skip::Broken)?;
                    let path = target
                        .strip_prefix('/')
                        .map_or_else(|| format!("xl/{target}"), str::to_owned);
                    relations.insert(id.to_owned(), path.replace('\\', "/").to_ascii_lowercase());
                }
            } else if node.has_tag_name("sheet") {
                let id = node
                    .attributes()
                    .find(|a| a.name() == "id")
                    .ok_or(Skip::Broken)?;
                let name = node.attribute("name").ok_or(Skip::Broken)?;
                if paths.len() >= 128 {
                    return Err(Skip::TooLarge);
                }
                if paths
                    .insert(name.to_owned(), id.value().to_owned())
                    .is_some()
                {
                    return Err(Skip::Broken);
                }
            }
        }
    }
    let mut checked = BTreeMap::new();
    for (name, id) in paths {
        if let Some(path) = relations.get(&id) {
            checked.insert(name, sheets.remove(path).ok_or(Skip::Broken)?);
        }
    }
    Ok(checked)
}

#[derive(Clone, Copy)]
enum Epoch {
    Excel1900,
    Excel1904,
}

fn date(value: &ExcelDateTime, epoch: Epoch) -> Result<String, Skip> {
    let n = value.as_f64();
    let epoch_1904 = matches!(epoch, Epoch::Excel1904);
    let end = if epoch_1904 { 2_957_004.0 } else { 2_958_466.0 };
    if !value.is_datetime()
        || !(0.0..end).contains(&n)
        || (!epoch_1904 && ((60.0..61.0).contains(&n) || n == 0.0))
    {
        return Err(Skip::Date);
    }
    let midnight = ExcelDateTime::new(n.trunc(), calamine::ExcelDateTimeType::DateTime, epoch_1904);
    let (year, month, day, ..) = midnight.to_ymd_hms_milli();
    let mut text = if !epoch_1904 && n < 1.0 {
        String::new()
    } else {
        format!("{year:04}-{month:02}-{day:02}")
    };
    if n.fract() != 0.0 {
        let mut scale = 86_400.0;
        let mut ticks = None;
        for precision in 0..=9 {
            let rounded = (n.fract() * scale).round();
            if rounded < scale && (n.trunc() + rounded / scale).to_bits() == n.to_bits() {
                ticks = Some((
                    rounded.to_string().parse::<u64>().map_err(|_| Skip::Date)?,
                    precision,
                ));
                break;
            }
            scale *= 10.0;
        }
        let (units, precision) = ticks.ok_or(Skip::Date)?;
        let factor = 10_u64.pow(precision);
        let seconds = units / factor;
        if !text.is_empty() {
            text.push('T');
        }
        write!(
            text,
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
        .expect("writing a String");
        if precision != 0 {
            let width = usize::try_from(precision).expect("at most nanoseconds");
            write!(text, ".{:0width$}", units % factor).expect("writing a String");
        }
    }
    Ok(text)
}

fn append(text: &mut String, cell: &DataRef<'_>, epoch: Epoch) -> Result<(), Skip> {
    match cell {
        DataRef::Int(n) => write!(text, "{n}").expect("writing a String"),
        DataRef::Float(n) if n.is_finite() && *n != 0.0 && !(1.0e-6..1.0e17).contains(&n.abs()) => {
            write!(text, "{n:e}").expect("writing a String");
        }
        DataRef::Float(n) if n.is_finite() => write!(text, "{n}").expect("writing a String"),
        DataRef::Float(_) => return Err(Skip::Number),
        DataRef::DateTime(d) => text.push_str(&date(d, epoch)?),
        DataRef::Bool(b) => text.push_str(if *b { "TRUE" } else { "FALSE" }),
        DataRef::String(s) | DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => text.push_str(s),
        DataRef::SharedString(s) => text.push_str(s),
        DataRef::Error(e) => write!(text, "{e}").expect("writing a String"),
        DataRef::Empty => return Err(Skip::Broken),
    }
    Ok(())
}

pub(in crate::documents) fn excel(
    bytes: &[u8],
    stop: &AtomicBool,
    unread: &mut Vec<Omission>,
) -> Result<String, Skip> {
    let mut checks = check(bytes, stop)?;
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
        let name = Arc::<str>::from(sheet.name);
        if sheet.typ != SheetType::WorkSheet {
            unread.push(Omission {
                part: Part::Sheet(name),
                reason: Skip::Unsupported,
            });
            continue;
        }
        let check = checks.remove(name.as_ref()).ok_or(Skip::Broken)?;
        let mut cells = book
            .worksheet_cells_reader(&name)
            .map_err(|_| Skip::Broken)?;
        let styles = cells.styles().len().max(1);
        writeln!(text, "[{name}]").expect("writing a String");
        for (index, hint) in check.cells.into_iter().enumerate() {
            running(stop)?;
            let (cell, style) = match cells.next_cell_with_style_id() {
                Ok(Some(next)) => next,
                Err(calamine::XlsxError::ParseFloat(_)) if hint.error == Some(Skip::Number) => {
                    let address = check.invalid.get(&index).ok_or(Skip::Broken)?.clone();
                    unread.push(Omission {
                        part: Part::Cell {
                            sheet: Arc::clone(&name),
                            address,
                        },
                        reason: Skip::Number,
                    });
                    continue;
                }
                _ => return Err(Skip::Broken),
            };
            let (row, col) = cell.get_position();
            let value = cell.get_value();
            if !hint.formula && matches!(value, DataRef::Empty) {
                continue;
            }
            let start = text.len();
            let mark = if hint.formula { "=" } else { "" };
            write!(text, "R{}C{}{mark}\t", row + 1, col + 1).expect("writing a String");
            let prefix = text.len();
            let result = if let Some(reason) = hint.error {
                Err(reason)
            } else if style >= styles {
                Err(Skip::Broken)
            } else if hint.formula && matches!(value, DataRef::Empty) {
                Err(Skip::Formula)
            } else {
                append(&mut text, value, epoch)
            };
            if let Err(reason) = result {
                text.truncate(start);
                let address = format!("R{}C{}", row + 1, col + 1);
                unread.push(Omission {
                    part: Part::Cell {
                        sheet: Arc::clone(&name),
                        address,
                    },
                    reason,
                });
            } else {
                if text.len() - prefix > MAX_CELL {
                    return Err(Skip::TooLarge);
                }
                text.push('\n');
            }
            if text.len() > MAX_BYTES || unread.len() > MAX_OMISSIONS {
                return Err(Skip::TooLarge);
            }
        }
        if cells.next_cell().map_err(|_| Skip::Broken)?.is_some() {
            return Err(Skip::Broken);
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use calamine::ExcelDateTimeType;

    use super::*;

    #[test]
    fn seventeen_saved_digits_round_trip_across_exponents_without_losing_an_integer() {
        for n in [
            1.234_567_8e142_f64,
            -4.094_711_806_131_958e231,
            45.3,
            1.234_567_8e-220,
            1.0e-3,
        ] {
            assert_eq!(number(&format!("{n:.16E}")), Ok(()));
            assert_eq!(number(&n.to_string()), Ok(()));
        }
        for value in [
            "9007199254740993",
            "9.007199254740993E15",
            "1.0000000000000001",
            "1.234567890123456789",
        ] {
            assert_eq!(number(value), Err(Skip::Number));
        }
    }

    #[test]
    fn both_workbook_epochs_and_no_invented_leap_day_or_rounded_time() {
        for (days, epoch, expected) in [
            (1.0, false, Some("1900-01-01")),
            (59.0, false, Some("1900-02-28")),
            (60.0, false, None),
            (61.0, false, Some("1900-03-01")),
            (0.0, true, Some("1904-01-01")),
            (61.125, true, Some("1904-03-02T03:00:00")),
            (0.5, false, Some("12:00:00")),
            (61.000_000_000_001, false, None),
        ] {
            let value = ExcelDateTime::new(days, ExcelDateTimeType::DateTime, epoch);
            let system = if epoch {
                Epoch::Excel1904
            } else {
                Epoch::Excel1900
            };
            assert_eq!(date(&value, system).as_deref(), expected.ok_or(&Skip::Date));
        }
    }
}

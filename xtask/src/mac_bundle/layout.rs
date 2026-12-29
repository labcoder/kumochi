//! The layout file (`.DS_Store`) that tells Finder how a disk image's window opens: its place and
//! size, the icon view with its background picture, and where each icon sits. [`write`] makes only
//! the records that window needs, and the same bytes for the same window, so reading one back is
//! a comparison with what `write` makes. More: `docs/development/mac-disk-image.md`.

use anyhow::{Result, ensure};

/// The hidden folder on the volume that holds the picture.
pub(super) const PICTURE_FOLDER: &str = ".background";
/// The picture's file name in that folder.
pub(super) const PICTURE_FILE: &str = "background.tiff";

/// One page of the file's tree, which the records must fit: this writer never splits a node.
const PAGE: usize = 4096;
/// Where the allocator's own table sits, after the file's four-byte prefix.
const TABLE_AT: usize = 4 + 2048;
/// Where the tree's single node sits, in a block of two pages.
const NODE_AT: usize = 4 + 8192;
/// An icon's place ends with these bytes.
const PLACE_END: [u8; 8] = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0];

/// How a volume's window opens.
#[derive(Debug)]
pub(super) struct Layout<'a> {
    /// The volume's name, which the picture is found by.
    pub(super) volume: &'a str,
    /// The window's left, top, width and height in points; the height includes the title bar.
    pub(super) window: [u32; 4],
    /// The side of an icon's slot in points.
    pub(super) icon_size: u8,
    /// The size of the names in points.
    pub(super) text_size: u8,
    /// Each item's name and its icon's centre, from the content's top left, in the file's own
    /// order: by lowercased name.
    pub(super) items: &'a [(&'a str, u32, u32)],
}

/// A value in one of the file's two property lists.
#[derive(Debug, PartialEq)]
enum Value {
    Bool(bool),
    Int(u8),
    Real(f64),
    Text(String),
    Data(Vec<u8>),
}
use Value::{Bool, Data, Int, Real, Text};

/// The layout file for `layout`: the same bytes every time, since nothing in it depends on the
/// volume it lands on.
pub(super) fn write(layout: &Layout<'_>) -> Result<Vec<u8>> {
    let [left, top, width, height] = layout.window;
    let window = plist(&[
        ("ContainerShowSidebar", Bool(false)),
        ("PreviewPaneVisibility", Bool(false)),
        ("ShowPathbar", Bool(false)),
        ("ShowSidebar", Bool(false)),
        ("ShowStatusBar", Bool(false)),
        ("ShowTabView", Bool(false)),
        ("ShowToolbar", Bool(false)),
        ("SidebarWidth", Int(180)),
        (
            "WindowBounds",
            Text(format!("{{{{{left}, {top}}}, {{{width}, {height}}}}}")),
        ),
    ])?;
    let view = plist(&[
        ("arrangeBy", Text("none".to_owned())),
        ("backgroundColorBlue", Real(1.0)),
        ("backgroundColorGreen", Real(1.0)),
        ("backgroundColorRed", Real(1.0)),
        ("backgroundImageAlias", Data(alias(layout.volume)?)),
        ("backgroundType", Int(2)),
        ("gridOffsetX", Real(0.0)),
        ("gridOffsetY", Real(0.0)),
        ("gridSpacing", Real(100.0)),
        ("iconSize", Real(layout.icon_size.into())),
        ("labelOnBottom", Bool(true)),
        ("scrollPositionX", Real(0.0)),
        ("scrollPositionY", Real(0.0)),
        ("showIconPreview", Bool(true)),
        ("showItemInfo", Bool(false)),
        ("textSize", Real(layout.text_size.into())),
        ("viewOptionsVersion", Int(1)),
    ])?;
    let mut records = vec![
        (".", *b"bwsp", blob(&window)?),
        (".", *b"icvl", b"typeicnv".to_vec()),
        (".", *b"icvp", blob(&view)?),
        (".", *b"vSrn", b"long\0\0\0\x01".to_vec()),
    ];
    for (name, x, y) in layout.items {
        let place = [&x.to_be_bytes()[..], &y.to_be_bytes(), &PLACE_END].concat();
        records.push((name, *b"Iloc", blob(&place)?));
    }
    ensure!(
        records.is_sorted_by_key(|(name, code, _)| (name.to_lowercase(), *code)),
        "the layout's items aren't in name order"
    );
    // A leaf, so no child comes first; then how many records it holds.
    let mut node = [[0; 4], long(records.len())?].concat();
    for (name, code, value) in &records {
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
        node.extend(long(name.len() / 2)?);
        node.extend(name);
        node.extend(code);
        node.extend(value);
    }
    ensure!(node.len() <= PAGE, "the layout's records pass one page");

    let mut file = vec![0; NODE_AT + 2 * PAGE];
    let mut put = |at: usize, bytes: &[u8]| file[at..at + bytes.len()].copy_from_slice(bytes);
    // The allocator's header: its table's place and size, twice, then sixteen bytes nobody has
    // documented, as `ds_store`'s writer leaves them (linked from the docs page).
    put(0, b"\0\0\0\x01Bud1\0\0\x08\0\0\0\x08\0\0\0\x08\0");
    put(20, b"\0\0\x10\x0c\0\0\0\x87\0\0\x20\x0b\0\0\0\0");
    // The tree's own record: its root node's block, no levels below it, the records, one node,
    // the page size.
    let tree = [2, 0, records.len(), 1, PAGE].map(long);
    for (at, field) in (36..).step_by(4).zip(tree) {
        put(at, &field?);
    }
    // The table: three blocks, each an address with its size as a power of two in the low bits
    // (itself, the tree's record and the node), then the one named block, then the free blocks
    // of each size.
    put(
        TABLE_AT,
        b"\0\0\0\x03\0\0\0\0\0\0\x08\x0b\0\0\0\x25\0\0\x20\x0d",
    );
    let mut at = TABLE_AT + 8 + 4 * 256;
    put(at, b"\0\0\0\x01\x04DSDB\0\0\0\x01");
    at += 13;
    for power in 0..32_u32 {
        let free = (6..=30).contains(&power) && power != 11 && power != 13;
        put(at, &u32::from(free).to_be_bytes());
        at += 4;
        if free {
            put(at, &(1_u32 << power).to_be_bytes());
            at += 4;
        }
    }
    put(NODE_AT, &node);
    Ok(file)
}

/// A record's value as a `blob`: its length, then its bytes.
fn blob(bytes: &[u8]) -> Result<Vec<u8>> {
    Ok([b"blob", &long(bytes.len())?[..], bytes].concat())
}

/// A count or length as the file keeps it: four bytes, big end first.
fn long(value: usize) -> Result<[u8; 4]> {
    Ok(u32::try_from(value)?.to_be_bytes())
}

/// An alias record to the picture that finds it by the volume's name and the picture's path
/// alone. It carries no file numbers or dates, so one volume name always gives the same bytes.
// shortcut: the name must be 1 to 27 ASCII characters, which the classic record stores as they
// are; encode Mac OS Roman here when a product name needs more.
fn alias(volume: &str) -> Result<Vec<u8>> {
    ensure!(
        (1..=27).contains(&volume.len())
            && volume
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
            && !volume.contains([':', '/']),
        "a disk image's volume name is 1 to 27 ASCII characters without ':' or '/'"
    );
    // The fixed part: version 2, a file, on an HFS+ volume, with no folder or file number and
    // no alias to climb from.
    let mut out = vec![0; 150];
    let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
    put(7, &[2]);
    put(10, &[u8::try_from(volume.len())?]);
    put(11, volume.as_bytes());
    put(42, b"H+");
    put(46, &[0xff; 4]);
    put(50, &[u8::try_from(PICTURE_FILE.len())?]);
    put(51, PICTURE_FILE.as_bytes());
    put(114, &[0xff; 4]);
    put(130, &[0xff; 4]);
    // Then tagged parts, each padded to an even length: the folder's name, two zero dates, the
    // classic path, both names in UTF-16, the path on the volume and where the volume mounts.
    let utf16 = |text: &str| -> Result<Vec<u8>> {
        let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        Ok([&u16::try_from(units.len() / 2)?.to_be_bytes()[..], &units].concat())
    };
    for (tag, body) in [
        (0_u16, PICTURE_FOLDER.as_bytes().to_vec()),
        (16, vec![0; 8]),
        (17, vec![0; 8]),
        (
            2,
            format!("{volume}:{PICTURE_FOLDER}:\0{PICTURE_FILE}").into_bytes(),
        ),
        (14, utf16(PICTURE_FILE)?),
        (15, utf16(volume)?),
        (18, format!("/{PICTURE_FOLDER}/{PICTURE_FILE}").into_bytes()),
        (19, format!("/Volumes/{volume}").into_bytes()),
    ] {
        out.extend(tag.to_be_bytes());
        out.extend(u16::try_from(body.len())?.to_be_bytes());
        out.extend(&body);
        out.resize(out.len().next_multiple_of(2), 0);
    }
    out.extend([0xff, 0xff, 0, 0]);
    let length = u16::try_from(out.len())?.to_be_bytes();
    out[4..6].copy_from_slice(&length);
    Ok(out)
}

/// A binary property list of one dictionary, whose `entries` come sorted by key: the dictionary,
/// its keys, then each distinct value once, as Python's `plistlib` lays them out.
fn plist(entries: &[(&str, Value)]) -> Result<Vec<u8>> {
    let mut values: Vec<&Value> = Vec::new();
    let mut out = b"bplist00".to_vec();
    let mut offsets = vec![out.len()];
    head(0xd0, entries.len(), &mut out)?;
    for key in 1..=entries.len() {
        out.push(u8::try_from(key)?);
    }
    for (_, value) in entries {
        let known = values.iter().position(|known| *known == value);
        let index = known.unwrap_or_else(|| {
            values.push(value);
            values.len() - 1
        });
        out.push(u8::try_from(1 + entries.len() + index)?);
    }
    for (key, _) in entries {
        offsets.push(out.len());
        head(0x50, key.len(), &mut out)?;
        out.extend(key.as_bytes());
    }
    for value in values {
        offsets.push(out.len());
        match value {
            Bool(value) => out.push(8 + u8::from(*value)),
            Int(value) => out.extend([0x10, *value]),
            Real(value) => {
                out.push(0x23);
                out.extend(value.to_be_bytes());
            }
            Text(text) => {
                ensure!(text.is_ascii(), "a layout text is ASCII");
                head(0x50, text.len(), &mut out)?;
                out.extend(text.as_bytes());
            }
            Data(bytes) => {
                head(0x40, bytes.len(), &mut out)?;
                out.extend(bytes);
            }
        }
    }
    // The trailer: each offset's width, one byte per reference, the object count, the top
    // object and the offset table's place.
    let table = out.len();
    let wide = table > 0xff;
    for offset in &offsets {
        let offset = u16::try_from(*offset)?.to_be_bytes();
        out.extend(&offset[usize::from(!wide)..]);
    }
    out.extend([0, 0, 0, 0, 0, 0, 1 + u8::from(wide), 1]);
    for field in [offsets.len(), 0, table] {
        out.extend([[0; 4], long(field)?].concat());
    }
    Ok(out)
}

/// An object's first bytes: its kind with a length under 15, or the kind with 15 and the length
/// after it as an integer of one or two bytes.
fn head(kind: u8, length: usize, out: &mut Vec<u8>) -> Result<()> {
    match (u8::try_from(length), u16::try_from(length)?) {
        (Ok(short @ ..15), _) => out.push(kind | short),
        (Ok(short), _) => out.extend([kind | 15, 0x10, short]),
        (Err(_), long) => {
            out.extend([kind | 15, 0x11]);
            out.extend(long.to_be_bytes());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A layout file that dmgbuild's Python libraries (`ds_store` 1.3.4, `mac_alias` 2.2.4) wrote
    /// for the window below, with an alias made by hand to carry no file numbers or dates.
    const RECORDED: &[u8] = include_bytes!("../../fixtures/disk-image-layout.bin");
    /// How many bytes the recorded file's records take in their node.
    const RECORDED_NODE: usize = 1230;

    fn layout<'a>(volume: &'a str, items: &'a [(&'a str, u32, u32)]) -> Layout<'a> {
        Layout {
            volume,
            window: [200, 120, 680, 432],
            icon_size: 128,
            text_size: 12,
            items,
        }
    }

    #[test]
    fn the_window_is_written_byte_for_byte_as_the_recorded_layout_file() {
        let items = [("Applications", 504, 238), ("Sample.app", 176, 238)];
        let written = write(&layout("Sample", &items)).expect("a layout file");
        let differs = written
            .iter()
            .zip(RECORDED)
            .position(|(ours, theirs)| ours != theirs);
        assert_eq!(differs, None, "the first byte that differs");
        assert_eq!(written.len(), RECORDED.len(), "the file's length");
    }

    #[test]
    fn a_volume_name_the_alias_cannot_hold_is_refused() {
        let longest = "a".repeat(27);
        write(&layout(&longest, &[])).expect("27 characters fit");
        for name in [&"a".repeat(28), "", "a:b", "a/b", "caf\u{e9}", "a\nb"] {
            assert!(write(&layout(name, &[])).is_err(), "{name:?} was written");
        }
    }

    #[test]
    fn items_fill_one_page_and_no_more_and_stay_in_name_order() {
        // A record takes 32 bytes and its name, two bytes a character.
        let fills = "b".repeat((PAGE - RECORDED_NODE - 32) / 2);
        let passes = format!("{fills}b");
        let items = |middle| {
            [
                ("Applications", 504, 238),
                (middle, 0, 0),
                ("Sample.app", 176, 238),
            ]
        };
        write(&layout("Sample", &items(&fills))).expect("a full page");
        assert!(
            write(&layout("Sample", &items(&passes))).is_err(),
            "more than a page"
        );
        let unordered = [("Sample.app", 176, 238), ("Applications", 504, 238)];
        assert!(
            write(&layout("Sample", &unordered)).is_err(),
            "out of order"
        );
    }
}

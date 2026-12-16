//! The shell's Finder and Dock icon, an `.icns` built from the app icon PNGs in `assets/icon`.

use anyhow::{Context as _, Result, ensure};

/// The file the shell's `Info.plist` names, in `Contents/Resources`.
pub(super) const ICON_FILE: &str = "AppIcon";

/// Each `.icns` PNG slot the sources fill, as `iconutil` names them: 16, 32, 128 and 256 pt at
/// 1x, and 16, 32 and 128 pt at 2x, with their type and size in pixels.
// shortcut: the sources stop at 256 px, so the 256 pt @2x and 512 pt slots stay empty and macOS
// scales up there; fill ic14, ic09 and ic10 when larger sources exist.
const SLOTS: [(&[u8; 4], u32, &[u8]); 7] = [
    (
        b"icp4",
        16,
        include_bytes!("../../../assets/icon/app-16.png"),
    ),
    (
        b"ic11",
        32,
        include_bytes!("../../../assets/icon/app-32.png"),
    ),
    (
        b"icp5",
        32,
        include_bytes!("../../../assets/icon/app-32.png"),
    ),
    (
        b"ic12",
        64,
        include_bytes!("../../../assets/icon/app-64.png"),
    ),
    (
        b"ic07",
        128,
        include_bytes!("../../../assets/icon/app-128.png"),
    ),
    (
        b"ic13",
        256,
        include_bytes!("../../../assets/icon/app-256.png"),
    ),
    (
        b"ic08",
        256,
        include_bytes!("../../../assets/icon/app-256.png"),
    ),
];

/// The app icon as `.icns` bytes.
pub(super) fn app_icon() -> Result<Vec<u8>> {
    icns(&SLOTS)
}

/// An `.icns` of PNG entries: `icns` and the file's length, then each entry's type, its length
/// with its 8-byte header, and its PNG, all lengths big-endian. Each PNG must be exactly its
/// slot's size, so a resized or swapped source can't land in the wrong slot.
fn icns(slots: &[(&[u8; 4], u32, &[u8])]) -> Result<Vec<u8>> {
    let mut entries = Vec::new();
    for &(kind, size, png) in slots {
        ensure!(
            png_size(png) == Some((size, size)),
            "the {} icon isn't a {size}x{size} PNG",
            String::from_utf8_lossy(kind)
        );
        entries.extend_from_slice(kind);
        entries.extend_from_slice(&length(png.len())?);
        entries.extend_from_slice(png);
    }
    let mut file = b"icns".to_vec();
    file.extend_from_slice(&length(entries.len())?);
    file.extend(entries);
    Ok(file)
}

/// The big-endian length of `body` bytes behind an 8-byte header.
fn length(body: usize) -> Result<[u8; 4]> {
    body.checked_add(8)
        .and_then(|len| u32::try_from(len).ok())
        .map(u32::to_be_bytes)
        .context("the app icon is too large for an .icns")
}

/// A PNG's width and height, from the `IHDR` chunk every PNG starts with.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    let header = png.strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")?;
    let width = u32::from_be_bytes(header.get(..4)?.try_into().ok()?);
    let height = u32::from_be_bytes(header.get(4..8)?.try_into().ok()?);
    Some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `.icns` entries' types and bodies, read back by the format's own rules.
    fn entries(file: &[u8]) -> Vec<(String, &[u8])> {
        let read = |at: usize| {
            usize::try_from(u32::from_be_bytes(
                file[at..at + 4].try_into().expect("four bytes"),
            ))
            .expect("a length")
        };
        assert_eq!(&file[..4], b"icns");
        assert_eq!(read(4), file.len());
        let mut found = Vec::new();
        let mut at = 8;
        while at < file.len() {
            let end = at + read(at + 4);
            found.push((
                String::from_utf8(file[at..at + 4].to_vec()).expect("a type"),
                &file[at + 8..end],
            ));
            at = end;
        }
        assert_eq!(at, file.len());
        found
    }

    #[test]
    fn the_app_icon_carries_each_source_png_in_its_slot_and_iconutil_reads_it() {
        let file = app_icon().expect("the app icon");
        let read = entries(&file);
        let kinds: Vec<&str> = read.iter().map(|(kind, _)| kind.as_str()).collect();
        assert_eq!(
            kinds,
            ["icp4", "ic11", "icp5", "ic12", "ic07", "ic13", "ic08"]
        );
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/icon");
        for ((_, body), pixels) in read.iter().zip([16, 32, 32, 64, 128, 256, 256]) {
            let source = std::fs::read(assets.join(format!("app-{pixels}.png"))).expect("a source");
            assert_eq!(*body, source.as_slice());
        }
        let root = crate::scratch::dir("mac-bundle-icon");
        let icns = root.join("AppIcon.icns");
        std::fs::write(&icns, &file).expect("written");
        let iconset = root.join("AppIcon.iconset");
        super::super::command(
            "/usr/bin/iconutil",
            &[
                "-c",
                "iconset",
                "-o",
                iconset.to_str().expect("a text path"),
            ],
            &icns,
        )
        .expect("iconutil reads the icon");
        let mut names: Vec<String> = std::fs::read_dir(&iconset)
            .expect("the iconset")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .into_string()
                    .expect("a name")
            })
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "icon_128x128.png",
                "icon_128x128@2x.png",
                "icon_16x16.png",
                "icon_16x16@2x.png",
                "icon_256x256.png",
                "icon_32x32.png",
                "icon_32x32@2x.png",
            ]
        );
    }

    #[test]
    fn a_png_of_another_size_or_no_png_is_refused() {
        let png16 = SLOTS[0].2;
        let refusal = |png: &[u8]| {
            icns(&[(b"ic11", 32, png)])
                .expect_err("refused")
                .to_string()
        };
        let wanted = "the ic11 icon isn't a 32x32 PNG";
        assert_eq!(refusal(png16), wanted);
        assert_eq!(refusal(&png16[..23]), wanted);
        assert_eq!(refusal(b""), wanted);
        assert_eq!(refusal(b"GIF89a"), wanted);
        let mut wide = SLOTS[1].2.to_vec();
        wide[16..20].copy_from_slice(&33u32.to_be_bytes());
        assert_eq!(refusal(&wide), wanted);
        assert_eq!(png_size(&png16[..24]), Some((16, 16)));
        let one = icns(&[(b"icp4", 16, png16)]).expect("one entry");
        assert_eq!(entries(&one), [("icp4".to_owned(), png16)]);
        assert_eq!(one.len(), 16 + png16.len());
        assert_eq!(icns(&[]).expect("empty"), b"icns\0\0\0\x08");
    }
}

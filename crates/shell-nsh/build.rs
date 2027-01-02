//! Packs `assets/icon`'s PNGs into the icon resources Windows reads from the executable: 1 for the
//! app, which every window, the taskbar and Alt+Tab show, and 2 and 3 for the tray's outline on a
//! dark and on a light taskbar. New art is new PNGs under the same names. It also writes the
//! version resource, whose description Explorer names the taskbar button by. This build owns the
//! executable's icons, version and manifest, so no packaging step may write them into it too.

#[path = "../windows_resource.rs"]
mod windows_resource;

use std::path::Path;
use std::{env, fs};

use kumochi_protocol::constants::ProductIdentity;
use windows_resource::resource;

/// Each icon resource's ID, its PNGs' name and their sizes. `platform/windows/tray.rs` loads 2
/// and 3; the framework's window class loads 1.
const ICONS: [(u16, &str, &[u16]); 3] = [
    (1, "app", &[16, 20, 24, 32, 40, 48, 64, 96, 128, 256]),
    (2, "tray-white", &[16, 20, 24, 32]),
    (3, "tray-dark", &[16, 20, 24, 32]),
];
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;

fn main() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon");
    println!("cargo:rerun-if-changed={}", assets.display());
    let target = |key, value| env::var(key).is_ok_and(|found| found == value);
    if !target("CARGO_CFG_TARGET_OS", "windows") || !target("CARGO_CFG_TARGET_ENV", "msvc") {
        return;
    }
    let mut res = Vec::new();
    let mut image: u16 = 0;
    for (group, name, sizes) in ICONS {
        let count = u16::try_from(sizes.len()).expect("an icon has few sizes");
        let mut directory = [0, 1, count].map(u16::to_le_bytes).concat();
        for &size in sizes {
            let path = assets.join(format!("{name}-{size}.png"));
            let png = fs::read(&path).unwrap_or_else(|_| panic!("{} is missing", path.display()));
            assert_eq!(
                dimensions(&png),
                Some((size, size, 6)),
                "{} is a {size} px RGBA PNG",
                path.display()
            );
            image += 1;
            // A 256 px image's width and height are written as 0.
            let side = u8::try_from(size).unwrap_or(0);
            directory.extend([side, side, 0, 0]);
            directory.extend([1u16, 32].map(u16::to_le_bytes).concat());
            directory.extend(
                u32::try_from(png.len())
                    .expect("a PNG under 4 GiB")
                    .to_le_bytes(),
            );
            directory.extend(image.to_le_bytes());
            res.extend(resource(RT_ICON, image, &png));
        }
        res.extend(resource(RT_GROUP_ICON, group, &directory));
    }
    res.extend(resource(RT_MANIFEST, 1, include_bytes!("shell.manifest")));
    windows_resource::link(ProductIdentity::ACTIVE.display_name, &res);
}

/// A PNG's width, height and colour type (6 is RGBA), from its header.
fn dimensions(png: &[u8]) -> Option<(u16, u16, u8)> {
    let header = png.get(..26)?;
    if header[..8] != *b"\x89PNG\r\n\x1a\n" || header[12..16] != *b"IHDR" {
        return None;
    }
    let side = |at: usize| {
        let bytes = header[at..at + 4].try_into().ok()?;
        u16::try_from(u32::from_be_bytes(bytes)).ok()
    };
    Some((side(16)?, side(20)?, header[25]))
}

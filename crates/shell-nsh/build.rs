//! Packs `assets/icon`'s PNGs into the icon resources Windows reads from the executable: 1 for the
//! app, which every window, the taskbar and Alt+Tab show, and 2 and 3 for the tray's outline on a
//! dark and on a light taskbar. New art is new PNGs under the same names. This build owns the
//! executable's icon resources, so no packaging step may write icons into it too.

use std::path::{Path, PathBuf};
use std::{env, fs};

/// Each icon resource's ID, its PNGs' name and their sizes. `platform/windows/tray.rs` loads 2
/// and 3; the framework's window class loads 1.
const ICONS: [(u16, &str, &[u16]); 3] = [
    (1, "app", &[16, 20, 24, 32, 40, 48, 64, 96, 128, 256]),
    (2, "tray-white", &[16, 20, 24, 32]),
    (3, "tray-dark", &[16, 20, 24, 32]),
];
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon");
    println!("cargo:rerun-if-changed={}", assets.display());
    let target = |key, value| env::var(key).is_ok_and(|found| found == value);
    if !target("CARGO_CFG_TARGET_OS", "windows") || !target("CARGO_CFG_TARGET_ENV", "msvc") {
        return;
    }
    // A `.res` file opens with an empty resource.
    let mut res = resource(0, 0, &[]);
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
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR")).join("icons.res");
    fs::write(&out, res).expect("the build's own folder takes the resource file");
    // The linker turns a `.res` input into the executable's resources; tests get them too.
    println!("cargo:rustc-link-arg={}", out.display());
}

/// One resource of a 32-bit `.res` file, by numeric type and name: its header, then its data
/// padded to four bytes.
fn resource(kind: u16, name: u16, data: &[u8]) -> Vec<u8> {
    let size = u32::try_from(data.len()).expect("a resource under 4 GiB");
    // Moveable and discardable, as resource compilers mark icons; the empty resource has none.
    let flags: u16 = if kind == 0 { 0 } else { 0x1010 };
    let mut out = [size, 32].map(u32::to_le_bytes).concat();
    out.extend([0xFFFF, kind, 0xFFFF, name].map(u16::to_le_bytes).concat());
    out.extend(0u32.to_le_bytes());
    out.extend([flags, 0].map(u16::to_le_bytes).concat());
    out.extend([0u32, 0].map(u32::to_le_bytes).concat());
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
    out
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

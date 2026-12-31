//! Windows version resource writer included by both the shell's and the brain's build scripts.

use std::path::PathBuf;
use std::{env, fs};

use kumochi_protocol::constants::{COPYRIGHT, ProductIdentity};

const RT_VERSION: u16 = 16;

pub(crate) fn link(description: &str, extra: &[u8]) {
    // A `.res` file opens with an empty resource.
    let mut res = resource(0, 0, &[]);
    res.extend(resource(RT_VERSION, 1, &version_info(description)));
    res.extend(extra);
    let out =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR")).join("windows.res");
    fs::write(&out, res).expect("the build's own folder takes the resource file");
    println!("cargo:rustc-link-arg={}", out.display());
}

/// One resource of a 32-bit `.res` file, by numeric type and name: its header, then its data
/// padded to four bytes.
pub(crate) fn resource(kind: u16, name: u16, data: &[u8]) -> Vec<u8> {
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

fn version_info(description: &str) -> Vec<u8> {
    let version = env!("CARGO_PKG_VERSION");
    let [major, minor, patch] = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|part| u32::from(part.parse::<u16>().expect("a version part fits a word")));
    // `VS_FIXEDFILEINFO`: its signature and layout version, the file and product versions, every
    // flag known and none set, a Windows NT application, and no subtype or date.
    let fixed = [
        0xFEEF_04BD,
        0x0001_0000,
        major << 16 | minor,
        patch << 16,
        major << 16 | minor,
        patch << 16,
        0x3F,
        0,
        0x0004_0004,
        1,
        0,
        0,
        0,
    ]
    .map(u32::to_le_bytes)
    .concat();
    let strings = [
        ("FileDescription", description),
        ("ProductName", ProductIdentity::ACTIVE.display_name),
        ("LegalCopyright", COPYRIGHT),
        ("FileVersion", version),
        ("ProductVersion", version),
    ]
    .map(|(key, value)| {
        let text = wide(value);
        node(key, 1, &text, text.len() / 2, &[])
    });
    // US English (0x0409) in Unicode (1200), the table's own key.
    let translation = node("Translation", 0, &[0x09, 0x04, 0xB0, 0x04], 4, &[]);
    node(
        "VS_VERSION_INFO",
        0,
        &fixed,
        fixed.len(),
        &[
            node(
                "StringFileInfo",
                1,
                &[],
                0,
                &[node("040904B0", 1, &[], 0, &strings)],
            ),
            node("VarFileInfo", 1, &[], 0, &[translation]),
        ],
    )
}

/// One version resource node: its length, its value's length (in characters for text, type 1),
/// its type and key, then its value and each child from a four-byte boundary.
fn node(key: &str, kind: u16, value: &[u8], value_len: usize, children: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend(
        u16::try_from(value_len)
            .expect("a short value")
            .to_le_bytes(),
    );
    out.extend(kind.to_le_bytes());
    out.extend(wide(key));
    for part in std::iter::once(value).chain(children.iter().map(Vec::as_slice)) {
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(part);
    }
    let len = u16::try_from(out.len()).expect("a version resource under 64 KiB");
    out[..2].copy_from_slice(&len.to_le_bytes());
    out
}

/// A string as NUL-terminated UTF-16 bytes.
fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

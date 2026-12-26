use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use kumochi_protocol::voice::mac_arm64::{ORT, SHERPA};

use super::{BRAIN_EXE, command};

pub(super) fn check(brain: &Path) -> Result<()> {
    let folder = brain.join("Contents/Frameworks");
    for (path, library) in [
        (brain.join("Contents/MacOS").join(BRAIN_EXE), None),
        (folder.join(ORT.name), Some(ORT.name)),
        (folder.join(SHERPA.name), Some(SHERPA.name)),
    ] {
        let output = command("/usr/bin/otool", &["-arch", "all", "-hlv"], &path)?;
        validate(std::str::from_utf8(&output)?, library)?;
    }
    Ok(())
}

pub(super) fn validate(text: &str, library: Option<&str>) -> Result<()> {
    let mut blocks = text.split("\nLoad command ");
    let header = blocks.next().context("missing Mach-O header")?;
    let mut fields = header
        .lines()
        .find(|line| line.starts_with("MH_"))
        .context("missing Mach-O slice")?
        .split_whitespace();
    let kind = library.map_or("EXECUTE", |_| "DYLIB");
    ensure!(
        fields
            .by_ref()
            .take(5)
            .eq(["MH_MAGIC_64", "ARM64", "ALL", "0x00", kind]),
        "expected one arm64 image of the right type"
    );
    let count = fields
        .next()
        .context("missing load command count")?
        .parse::<usize>()?;
    ensure!(
        count > 0 && blocks.clone().count() == count && fields.any(|s| s == "TWOLEVEL"),
        "ambiguous Mach-O load commands"
    );
    let mut ids = Vec::new();
    let mut rpaths = Vec::new();
    let mut private = Vec::new();
    let mut linkers = Vec::new();
    for (i, block) in blocks.enumerate() {
        let mut lines = block.lines().map(str::trim);
        ensure!(
            lines.next() == Some(i.to_string().as_str()),
            "unexpected load command index"
        );
        let kind = lines
            .next()
            .and_then(|s| s.strip_prefix("cmd "))
            .context("missing load command")?;
        let value = |key| {
            lines
                .clone()
                .find_map(|line| line.strip_prefix(key))?
                .rsplit_once(" (offset ")
                .map(|(name, _)| name)
        };
        match kind {
            "LC_ID_DYLIB" => ids.push(value("name ").context("missing install name")?),
            "LC_RPATH" => rpaths.push(value("path ").context("missing run path")?),
            "LC_LOAD_DYLINKER" => linkers.push(value("name ").context("missing dynamic linker")?),
            "LC_LOAD_DYLIB" => {
                ensure!(
                    !lines
                        .clone()
                        .any(|line| line.split_whitespace().next() == Some("options")),
                    "unexpected LC_LOAD_DYLIB options"
                );
                let name = value("name ").context("missing library import")?;
                if !(name.starts_with("/System/Library/") || name.starts_with("/usr/lib/"))
                    || name.split('/').any(|part| part == "..")
                {
                    private.push(name);
                }
            }
            "LC_SEGMENT_64"
            | "LC_DYLD_INFO_ONLY"
            | "LC_DYLD_CHAINED_FIXUPS"
            | "LC_DYLD_EXPORTS_TRIE"
            | "LC_SYMTAB"
            | "LC_DYSYMTAB"
            | "LC_UUID"
            | "LC_BUILD_VERSION"
            | "LC_SOURCE_VERSION"
            | "LC_MAIN"
            | "LC_FUNCTION_STARTS"
            | "LC_DATA_IN_CODE"
            | "LC_CODE_SIGNATURE" => {}
            _ => bail!("unexpected speech load command: {kind}"),
        }
    }
    if let Some(name) = library {
        ensure!(
            ids == [format!("@rpath/{name}")] && rpaths == ["@loader_path"] && linkers.is_empty(),
            "wrong speech library install name or run path"
        );
    } else {
        ensure!(
            ids.is_empty() && rpaths.is_empty() && linkers == ["/usr/lib/dyld"],
            "the brain must have only the system dynamic linker and no run paths"
        );
    }
    if library == Some(SHERPA.name) {
        ensure!(
            private == [format!("@rpath/{}", ORT.name)],
            "sherpa must link only to the pinned runtime"
        );
    } else {
        ensure!(private.is_empty(), "unexpected private startup dependency");
    }
    Ok(())
}

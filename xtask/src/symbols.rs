//! Private sibling of the release output. Only a complete, matched pair gets an index.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::BUILD_ID;

#[cfg(target_os = "macos")]
use crate::mac_bundle::copy_symbols;
#[cfg(windows)]
use crate::package_windows::copy_symbols;

pub(crate) fn archive(
    output: &Path,
    images: impl IntoIterator<Item = (PathBuf, PathBuf)>,
) -> Result<()> {
    let dir = std::path::absolute(output.with_added_extension("symbols"))?;
    #[cfg(windows)]
    let _held = {
        let mut held = kumochi_storage::hold_chain(dir.parent().context("no archive parent")?)?;
        held.push(kumochi_storage::new_owner_only_dir(&dir)?);
        held
    };
    #[cfg(target_os = "macos")]
    crate::mac_bundle::private_output(&dir)?;

    let mut index = format!("build={BUILD_ID}\n");
    for (built, staged) in images {
        let name = staged.file_name().context("missing executable name")?;
        let exe = dir.join(name);
        fs::copy(&staged, &exe)?;
        let (image, symbols) = copy_symbols(&built, &exe)?;
        ensure!(image == symbols, "symbols don't match {}", name.display());
        writeln!(index, "{} image={image}", name.display())?;
    }
    fs::write(dir.join("index.txt"), index)?;
    println!("private symbols (keep locally): {}", dir.display());
    Ok(())
}

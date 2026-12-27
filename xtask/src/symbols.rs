//! Local sibling of the release output. Only a complete, matched pair gets an index.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::BUILD_ID;

#[cfg(target_os = "macos")]
use crate::mac_bundle::copy_symbols;
#[cfg(windows)]
use crate::package_windows::copy_symbols;

pub(crate) const PROFILE: [&str; 4] = [
    "--config",
    "profile.release.debug=\"line-tables-only\"",
    "--config",
    "profile.release.split-debuginfo=\"packed\"",
];

pub(crate) fn create(output: &Path) -> Result<PathBuf> {
    let dir = std::path::absolute(output.with_added_extension("symbols"))?;
    #[cfg(windows)]
    fs::create_dir(&dir).context("creating the symbols folder, which must not exist")?;
    #[cfg(target_os = "macos")]
    crate::mac_bundle::private_output(&dir)?;
    Ok(dir)
}

pub(crate) fn archive(
    dir: &Path,
    images: impl IntoIterator<Item = (PathBuf, PathBuf)>,
) -> Result<()> {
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
    println!("keep the .symbols folder beside the output on this machine");
    Ok(())
}

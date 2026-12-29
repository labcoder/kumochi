use std::fmt::Write as _;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use anyhow::{Context as _, Result};
use ring::digest::{Context, SHA256};

/// A file's size and its SHA-256 in lowercase hex.
pub(crate) fn measure(path: &Path) -> Result<(u64, String)> {
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hash = Context::new(&SHA256);
    let mut size = 0;
    let mut chunk = [0; 8 * 1024];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hash.update(&chunk[..read]);
        size += u64::try_from(read)?;
    }
    let mut sha256 = String::new();
    for byte in hash.finish().as_ref() {
        write!(sha256, "{byte:02x}")?;
    }
    Ok((size, sha256))
}

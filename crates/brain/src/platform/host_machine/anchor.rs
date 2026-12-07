//! The installed anchor: its name, how it's loaded or first published, and each platform's
//! custody of it. Fixture builds never resolve it, so this module owns that rule once.

use std::{
    fs::File,
    io::{self, Read as _},
};

use super::Access;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
pub(super) mod native;
#[cfg(windows)]
#[path = "windows.rs"]
pub(super) mod native;
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
#[path = "unix.rs"]
pub(super) mod unix;

pub(super) const ANCHOR: &str = "host.anchor";

pub(super) fn load_anchor(
    access: Access,
    open: impl Fn() -> io::Result<File>,
    publish: impl FnOnce(&[u8; 32]) -> io::Result<()>,
) -> io::Result<[u8; 32]> {
    let (mut file, expected) = match open() {
        Err(error) if access == Access::Ordinary && error.kind() == io::ErrorKind::NotFound => {
            let bytes = random_bytes()?;
            if bytes == [0; 32] {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let published = publish(&bytes);
            match open() {
                Ok(winner) => (winner, published.is_ok().then_some(bytes)),
                Err(error) => return Err(published.err().unwrap_or(error)),
            }
        }
        result => (result?, None),
    };
    let mut bytes = [0; 32];
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0
        || bytes == [0; 32]
        || expected.is_some_and(|expected| expected != bytes)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| io::ErrorKind::Other)?;
    Ok(bytes)
}

fn stage_name() -> io::Result<String> {
    Ok(format!(
        "{:032x}.part",
        u128::from_le_bytes(random_bytes()?)
    ))
}

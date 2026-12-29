//! The installed anchor: its name, how it's loaded or first published, and each platform's
//! custody of it. Fixture builds never resolve it, so this module owns that rule once.

use std::{
    fs::{self, File},
    io::{self, Read as _},
    path::Path,
};

use kumochi_protocol::constants::HOST_ANCHOR_DIR;

use super::{Access, Machine};
use crate::platform::{Untrusted, hold_chain, marker, unmark};

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
pub(super) mod native;
#[cfg(windows)]
#[path = "windows.rs"]
pub(super) mod native;

pub(super) const ANCHOR: &str = "host.anchor";
/// What a file being published is called until it takes the anchor's name.
const STAGE_SUFFIX: &str = ".part";

/// Whether an adapter makes the anchor folder or only holds the one already there.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Folder {
    Create,
    Hold,
}

/// Takes custody of the authority at `authority_path` and loads the anchor below `root`, through
/// the platform's adapter. Ordinary startup creates the anchor folder, may publish a missing
/// anchor and refuses without a valid one; Maintenance creates nothing and can hold custody alone.
pub(super) fn in_root(authority_path: &Path, root: &Path, access: Access) -> Option<Machine> {
    let ordinary = access == Access::Ordinary;
    let folder = if ordinary {
        Folder::Create
    } else {
        Folder::Hold
    };
    let held = native::Held::new(authority_path, root, &root.join(HOST_ANCHOR_DIR), folder)?;
    let custody = held.custody()?;
    let anchor = load_anchor(access, || held.read_anchor(), |bytes| held.publish(bytes)).ok();
    if ordinary && anchor.is_none() {
        return None;
    }
    Some(Machine {
        anchor,
        custody,
        held: Some(held),
    })
}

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

/// Removes the anchor below `root` and what stopped publishes left, each checked first, then the
/// folder if nothing else is in it.
pub(super) fn forget(root: &Path) -> Result<(), Untrusted> {
    let folder = root.join(HOST_ANCHOR_DIR);
    let held = match hold_chain(&folder) {
        Err(Untrusted::Missing) => return Ok(()),
        held => held?,
    };
    for entry in fs::read_dir(&folder).map_err(|_| Untrusted::Io)? {
        let name = entry.map_err(|_| Untrusted::Io)?.file_name();
        if (name == ANCHOR || name.to_str().is_some_and(is_stage))
            && let Some(file) = marker(&folder.join(name))?
        {
            unmark(file)?;
        }
    }
    drop(held);
    fs::remove_dir(folder).ok();
    Ok(())
}

/// Whether `name` is one [`stage_name`] makes.
fn is_stage(name: &str) -> bool {
    name.strip_suffix(STAGE_SUFFIX).is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| io::ErrorKind::Other)?;
    Ok(bytes)
}

fn stage_name() -> io::Result<String> {
    Ok(format!(
        "{:032x}{STAGE_SUFFIX}",
        u128::from_le_bytes(random_bytes()?)
    ))
}

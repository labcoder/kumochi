//! Custody on the local, ownership-enforcing APFS volumes admitted by storage.

use std::fs::{File, Metadata};
use std::io::{self, Write as _};
use std::os::fd::{AsFd, AsRawFd as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use kumochi_storage::{
    Left, PublishRefused, Seal, Untrusted, create_private_dir, create_private_file, discard_entry,
    hold_private_chain, open_sealed, seal_and_publish,
};
use rustix::fs::{AtFlags, Stat, fstat, statat};
use sha2::{Digest as _, Sha256};

use super::{ANCHOR, Folder, stage_name};
use crate::platform::macos::held_store;

/// A dataless file placeholder, from Darwin's sys/stat.h.
const SF_DATALESS: u32 = 0x4000_0000;

#[cfg(not(any(test, all(debug_assertions, feature = "test-support"))))]
pub(in crate::platform::host_machine) fn local_root() -> Option<PathBuf> {
    kumochi_storage::application_support_dir().ok()
}

/// Holds no descriptor to the authority: closing one would release SQLite's POSIX locks on it.
pub(in crate::platform::host_machine) struct Held {
    authority_parent: PathBuf,
    authority_name: std::ffi::OsString,
    authority_chain: Vec<File>,
    directory: File,
    _directory_ancestors: Vec<File>,
    directory_path: PathBuf,
    root: PathBuf,
}

impl Held {
    /// Holds the authority's folder chain and the anchor folder, creating that folder only for
    /// [`Folder::Create`].
    pub(in crate::platform::host_machine) fn new(
        authority_path: &Path,
        root: &Path,
        directory_path: &Path,
        folder: Folder,
    ) -> Option<Self> {
        let authority_parent = authority_path.parent()?.to_path_buf();
        let authority_chain = hold_private_chain(root, &authority_parent).ok()?;
        // A held store's authority is in the bound product folder, never one at its old name.
        if held_store::bound() && !held_store::is_product(authority_chain.last()?) {
            return None;
        }
        let authority_name = authority_path.file_name()?.to_os_string();
        let mut directory_chain = if folder == Folder::Create {
            create_private_dir(root, directory_path)
        } else {
            hold_private_chain(root, directory_path)
        }
        .ok()?;
        let directory = directory_chain.pop()?;
        Some(Self {
            authority_parent,
            authority_name,
            authority_chain,
            directory,
            _directory_ancestors: directory_chain,
            directory_path: directory_path.to_path_buf(),
            root: root.to_path_buf(),
        })
    }

    pub(in crate::platform::host_machine) fn read_anchor(&self) -> io::Result<File> {
        read_anchor(
            &self.root,
            &self.directory_path.join(ANCHOR),
            &self.directory,
        )
    }

    pub(in crate::platform::host_machine) fn publish(&self, bytes: &[u8; 32]) -> io::Result<()> {
        publish(&self.root, &self.directory_path, &self.directory, bytes)
    }

    pub(in crate::platform::host_machine) fn custody(&self) -> Option<[u8; 32]> {
        let parent = self.authority_chain.last()?;
        let directory = &self.directory;
        for (name, held) in [
            (&self.authority_parent, parent),
            (&self.directory_path, directory),
        ] {
            let named = hold_private_chain(&self.root, name).ok()?;
            if !same_object(&held.metadata().ok()?, &named.last()?.metadata().ok()?) {
                return None;
            }
        }
        let authority = admitted(parent, &self.authority_name)?;
        // Both chains are held on the volume of the root storage admitted.
        let mut hash = Sha256::new_with_prefix(b"kumochi/profile-custody/macos/v1\0");
        hash.update(volume_uuid(directory)?);
        hash_object(&mut hash, &fstat(directory).ok()?)?;
        hash_object(&mut hash, &authority)?;
        Some(hash.finalize().into())
    }
}

pub(in crate::platform::host_machine) fn admitted_path(path: &Path) -> bool {
    if held_store::bound() {
        return held_store::resolve_path(path).is_ok_and(|(folder, name)| {
            admitted(folder, std::ffi::OsStr::from_bytes(name.as_bytes())).is_some()
        });
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    File::open(parent).is_ok_and(|dir| admitted(&dir, name).is_some())
}

/// The authority's name in its held folder, if it names this user's one-link regular file there,
/// not writable by others and not a dataless placeholder.
fn admitted(parent: impl AsFd, name: &std::ffi::OsStr) -> Option<Stat> {
    let named = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    let folder = fstat(parent).ok()?;
    (named.st_mode & libc::S_IFMT == libc::S_IFREG
        && named.st_nlink == 1
        && named.st_flags & SF_DATALESS == 0
        && named.st_dev == folder.st_dev
        && named.st_uid == folder.st_uid
        && named.st_mode & 0o022 == 0)
        .then_some(named)
}

const fn birth(stat: &Stat) -> (i64, i64) {
    (stat.st_birthtime, stat.st_birthtime_nsec)
}

fn same_object(left: &Metadata, right: &Metadata) -> bool {
    left.ino() == right.ino() && left.dev() == right.dev()
}

fn read_anchor(root: &Path, name: &Path, directory: &File) -> io::Result<File> {
    let file = open_sealed(root, name, Seal::ReadOnly).map_err(|error| {
        if error == Untrusted::Missing {
            io::ErrorKind::NotFound
        } else {
            io::ErrorKind::PermissionDenied
        }
    })?;
    let named = statat(directory, ANCHOR, AtFlags::SYMLINK_NOFOLLOW)?;
    let metadata = file.metadata()?;
    if u64::try_from(named.st_dev).ok() != Some(metadata.dev()) || named.st_ino != metadata.ino() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    rustix::fs::fsync(directory)?;
    Ok(file)
}

/// Publishes the anchor through storage's admitted partial and sealed, no-replacement publish,
/// discarding the partial when it isn't published.
pub(in crate::platform::host_machine) fn publish(
    root: &Path,
    folder: &Path,
    held: &File,
    bytes: &[u8; 32],
) -> io::Result<()> {
    let stage = folder.join(stage_name()?);
    let mut file =
        create_private_file(root, &stage).map_err(|_| io::ErrorKind::PermissionDenied)?;
    let refused = if file.write_all(bytes).is_err() {
        PublishRefused {
            why: Untrusted::Io,
            left: Left::Partial(file),
        }
    } else {
        let target = folder.join(ANCHOR);
        match seal_and_publish(root, file, held, &stage, &target, Seal::ReadOnly) {
            Ok(_) => return Ok(()),
            Err(refused) => refused,
        }
    };
    let error = refused.why;
    // A final whose flush failed stays, as a published anchor; only an unpublished partial goes.
    if let Left::Partial(file) = refused.left {
        discard_entry(root, file, held, &stage).map_err(|_| io::ErrorKind::PermissionDenied)?;
    }
    Err(
        if error == Untrusted::Io && statat(held, ANCHOR, AtFlags::SYMLINK_NOFOLLOW).is_ok() {
            io::ErrorKind::AlreadyExists
        } else {
            io::ErrorKind::PermissionDenied
        }
        .into(),
    )
}

fn hash_object(hash: &mut Sha256, stat: &Stat) -> Option<()> {
    let (seconds, nanoseconds) = birth(stat);
    if (seconds, nanoseconds) == (0, 0) || stat.st_ino == 0 {
        return None;
    }
    hash.update(stat.st_ino.to_le_bytes());
    hash.update(seconds.to_le_bytes());
    hash.update(nanoseconds.to_le_bytes());
    Some(())
}

#[expect(unsafe_code, reason = "Darwin volume UUID from a held object")]
fn volume_uuid(file: &File) -> Option<[u8; 16]> {
    #[repr(C)]
    struct VolumeId {
        length: u32,
        uuid: [u8; 16],
    }
    let mut attributes = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut volume = VolumeId {
        length: 0,
        uuid: [0; 16],
    };
    // SAFETY: the descriptor is held and both records are initialized and writable for the call.
    let result = unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            (&raw mut attributes).cast(),
            (&raw mut volume).cast(),
            size_of::<VolumeId>(),
            0,
        )
    };
    (result == 0
        && usize::try_from(volume.length).ok() == Some(size_of::<VolumeId>())
        && volume.uuid != [0; 16])
        .then_some(volume.uuid)
}

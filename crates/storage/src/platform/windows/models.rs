//! Model storage on a held chain: a model folder, its partial writes, their publication and the
//! tree's deletion, built from the chain check in [`super::protected`], which documents the
//! threat model.
#![expect(
    clippy::missing_errors_doc,
    reason = "every error is an Untrusted, which names the check that refused"
)]

use std::fs::File;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::{Component, Path, PathBuf, Prefix};

use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO,
    FILE_SHARE_READ, FileRenameInfo, GetDriveTypeW, READ_CONTROL, SetFileInformationByHandle,
};
use windows_sys::Win32::System::WindowsProgramming::{
    DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE,
};

use super::files::{check_marker, hold_file, names, unlink_on_close};
use super::protected::{
    Kind, Security, Trusted, attributes, check, hold_chain, no_untrusted_heirs, open,
    owner_only_dir, same_final_path,
};
use crate::platform::Untrusted;
use crate::{PartialFile, PublishRefused};

/// Refuses a model path that isn't absolute and normalized on a local drive.
pub fn validate_model_path(path: &Path) -> Result<(), Untrusted> {
    validate_path(path, |root| {
        // SAFETY: `root` is a live NUL-terminated drive-root string.
        unsafe { GetDriveTypeW(root.as_ptr()) }
    })
}

fn validate_path(path: &Path, drive_kind: impl FnOnce(&[u16; 4]) -> u32) -> Result<(), Untrusted> {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(Untrusted::Unsafe);
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        return Err(Untrusted::Unsafe);
    };
    if components.next() != Some(Component::RootDir)
        || components.any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(Untrusted::Unsafe);
    }
    let normalized: PathBuf = path.components().collect();
    if normalized.as_os_str() != path.as_os_str() {
        return Err(Untrusted::Unsafe);
    }
    let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    let kind = drive_kind(&root);
    if !matches!(
        kind,
        DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK | DRIVE_CDROM
    ) {
        return Err(Untrusted::Unsafe);
    }
    Ok(())
}

/// Holds `path`'s chain, creating each missing folder owner-only.
pub fn create_model_dir(path: &Path) -> Result<Vec<File>, Untrusted> {
    validate_model_path(path)?;
    let mut missing = Vec::new();
    let mut parent = path;
    let mut held = loop {
        match hold_chain(parent) {
            Ok(held) => break held,
            Err(Untrusted::Missing) => {
                missing.push(parent);
                parent = parent.parent().ok_or(Untrusted::Unsafe)?;
            }
            Err(error) => return Err(error),
        }
    };
    for path in missing.into_iter().rev() {
        held.push(owner_only_dir(path)?);
    }
    Ok(held)
}

/// A held model file for loading.
pub fn model_file(path: &Path) -> Result<File, Untrusted> {
    let file = hold_file(path)?;
    if !file.metadata().map_err(|_| Untrusted::Io)?.is_file() {
        return Err(Untrusted::Unsafe);
    }
    Ok(file)
}

/// The checked folder `path`, held while a model is created in it. A folder that would give anyone
/// untrusted write on what's made in it is refused here, before anything is.
pub fn hold_model_creation(path: &Path) -> Result<File, Untrusted> {
    let bound = File::options()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| Untrusted::Io)?;
    check(&bound, path, Kind::Folder, &Trusted::new()?)?;
    no_untrusted_heirs(&Security::read(&bound)?)?;
    Ok(bound)
}

/// Reopens a partial for writing, locked.
pub fn open_model_write(path: &Path) -> Result<PartialFile, Untrusted> {
    let file = open(path, Kind::File, FILE_GENERIC_WRITE | DELETE)?;
    check_marker(&file, path)?;
    PartialFile::acquire(file)
}

/// A published final, held so it can be deleted.
pub fn model_final(path: &Path) -> Result<File, Untrusted> {
    let file = open(path, Kind::File, DELETE)?;
    check(&file, path, Kind::File, &Trusted::new()?)?;
    if !file.metadata().map_err(|_| Untrusted::Io)?.is_file() {
        return Err(Untrusted::Unsafe);
    }
    Ok(file)
}

/// Checks a held final as a marker.
pub fn check_model_final(file: &File, path: &Path) -> Result<(), Untrusted> {
    check_marker(file, path)
}

/// A valid final is kept as it is: its held handle denies renaming and deleting it already.
/// Fallible like the macOS adapter's keep, which re-checks the name.
pub fn keep_model_final(_: &File, _: &Path) -> Result<(), Untrusted> {
    Ok(())
}

/// An opened partial is already writable: Windows opens it so, and a stopped publish leaves
/// nothing sealed. Fallible like the macOS adapter, which unseals a stopped publish's partial.
pub fn resume_model_write(file: PartialFile, _: &Path) -> Result<PartialFile, Untrusted> {
    Ok(file)
}

/// Creates a new partial for writing, locked, and removes it again if its check refuses.
pub fn create_model_write(path: &Path) -> Result<PartialFile, Untrusted> {
    let file = File::options()
        .write(true)
        .access_mode(
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES,
        )
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .create_new(true)
        .open(path)
        .map_err(|_| Untrusted::Io)?;
    #[cfg(any(test, feature = "test-support"))]
    crate::pause::paused(path);
    // Removal happens only under this handle's own lock, the rule macOS keeps too: a partial
    // another holder locked first is left where it is.
    let partial = PartialFile::acquire(file)?;
    match check_marker(partial.file(), path) {
        Ok(()) => Ok(partial),
        Err(refused) => unlink_on_close(partial.file()).and(Err(refused)),
    }
}

/// Deletes through the held handle, which already guards the name, so the parent and name go unused.
pub fn discard_model(file: File, _: &File, _: &Path) -> Result<(), Untrusted> {
    unlink_on_close(&file)?;
    drop(file);
    Ok(())
}

/// Deletes a partial through its held owner, as [`discard_model`] deletes a final.
pub fn discard_model_partial(file: PartialFile, _: &File, _: &Path) -> Result<(), Untrusted> {
    unlink_on_close(file.file())?;
    drop(file);
    Ok(())
}

/// Deletes a model tree after checking every entry; a file is refused and a missing tree is
/// already gone.
pub fn remove_model_tree(path: &Path) -> Result<(), Untrusted> {
    remove_model(path, Some(Kind::Folder))
}

/// Deletes one model file after the check a tree's file gets; a folder is refused and a missing
/// file is already gone.
pub fn remove_model_file(path: &Path) -> Result<(), Untrusted> {
    remove_model(path, Some(Kind::File))
}

/// Deletes `path`, which must be of kind `top` when one is given, and everything under it.
fn remove_model(path: &Path, top: Option<Kind>) -> Result<(), Untrusted> {
    let mut held = Vec::new();
    match collect_model_tree(path, top, &Trusted::new()?, &mut held) {
        Ok(()) => {}
        Err(Untrusted::Missing) => return Ok(()),
        Err(error) => return Err(error),
    }
    for entry in held {
        unlink_on_close(&entry)?;
        drop(entry);
    }
    Ok(())
}

fn collect_model_tree(
    path: &Path,
    top: Option<Kind>,
    trusted: &Trusted,
    held: &mut Vec<File>,
) -> Result<(), Untrusted> {
    let entry = open(path, Kind::Folder, DELETE | FILE_LIST_DIRECTORY)?;
    let attributes = attributes(&entry)?;
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Untrusted::Reparse);
    }
    let kind = if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        Kind::Folder
    } else {
        Kind::File
    };
    if top.is_some_and(|top| top != kind) {
        return Err(Untrusted::Unsafe);
    }
    check(&entry, path, kind, trusted)?;
    if kind == Kind::Folder {
        for name in names(&entry)? {
            match collect_model_tree(&path.join(name), None, trusted, held) {
                Ok(()) | Err(Untrusted::Missing) => {}
                Err(error) => return Err(error),
            }
        }
    } else if attributes & FILE_ATTRIBUTE_READONLY != 0 {
        return Err(Untrusted::Io);
    }
    held.push(entry);
    Ok(())
}

/// Renames the held partial to `target`, never replacing an arrival, and returns its handle, which
/// keeps anything from replacing the final while it's held. `parent` names the folder the caller
/// holds; a parent whose final path isn't `target`'s folder is refused. A refusal hands the owner
/// back, since nothing is renamed.
pub fn publish_model(
    file: PartialFile,
    parent: &File,
    target: &Path,
) -> Result<File, PublishRefused> {
    match rename_held(file.file(), parent, target) {
        Ok(()) => Ok(into_final(file)),
        Err(why) => Err(PublishRefused::partial(why, file)),
    }
}

/// The partial's descriptor, unlocked, kept as the handle of the final it was published as.
fn into_final(partial: PartialFile) -> File {
    let mut lock = partial.lock;
    let file = lock
        .0
        .take()
        .expect("a lock holds its file until a publish hands it on");
    crate::platform::unlock::unlock(&file);
    file
}

fn rename_held(file: &File, parent: &File, target: &Path) -> Result<(), Untrusted> {
    validate_model_path(target)?;
    if !same_final_path(parent, target.parent().ok_or(Untrusted::Unsafe)?)? {
        return Err(Untrusted::Reparse);
    }
    let name = target.file_name().ok_or(Untrusted::Unsafe)?;
    if !matches!(
        Path::new(name).components().next(),
        Some(Component::Normal(_))
    ) || Path::new(name).components().count() != 1
        || name
            .encode_wide()
            .any(|unit| unit == 0 || unit == u16::from(b':'))
    {
        return Err(Untrusted::Unsafe);
    }
    let name: Vec<u16> = target.as_os_str().encode_wide().collect();
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let size = (offset + (name.len() + 1) * size_of::<u16>()).max(size_of::<FILE_RENAME_INFO>());
    let mut buffer = vec![0_u64; size.div_ceil(size_of::<u64>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let header = FILE_RENAME_INFO {
        FileNameLength: u32::try_from(name.len() * size_of::<u16>()).map_err(|_| Untrusted::Io)?,
        ..FILE_RENAME_INFO::default()
    };
    // SAFETY: the buffer is large enough and aligned for the header.
    unsafe { info.write(header) };
    let destination = buffer
        .as_mut_ptr()
        .cast::<u16>()
        .wrapping_add(offset / size_of::<u16>());
    // SAFETY: the buffer has room for the name and its already-zero terminator.
    unsafe { std::ptr::copy_nonoverlapping(name.as_ptr(), destination, name.len()) };
    let size = u32::try_from(size).map_err(|_| Untrusted::Io)?;
    // SAFETY: the live buffer holds the sized rename record; both handles remain open.
    let renamed = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            buffer.as_ptr().cast(),
            size,
        )
    };
    if renamed == 0 {
        return Err(Untrusted::Io);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;
    use std::io::Write as _;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_WRITE};

    /// A case folder, which nothing creates until a test does, under a trusted root.
    fn trusted(name: &str) -> (Scratch, PathBuf) {
        let scratch = super::super::trusted_scratch(name);
        let case = scratch.join("case");
        (scratch, case)
    }

    #[test]
    fn a_model_tree_is_deleted_while_another_handle_reads_a_file() {
        let (_scratch, case) = trusted("model-delete-held");
        let part = case.join("part");
        std::fs::create_dir_all(&part).unwrap();
        let model = part.join("model.bin");
        std::fs::write(&model, b"fixture").unwrap();
        // As an on-access scan opens a file just written: reading, sharing everything.
        let scan = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(&model)
            .unwrap();
        assert_eq!(remove_model_tree(&part), Ok(()));
        assert_eq!(
            std::fs::symlink_metadata(&part).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        drop(scan);
    }

    #[test]
    fn conformance_operations_go_through_the_owner() {
        let (_scratch, case) = trusted("model-partial-operations");
        create_model_dir(&case).unwrap();
        crate::platform::partial::conformance::operations_go_through_the_owner(
            create_model_write(&case.join("model.bin.part")).unwrap(),
        );
    }

    #[test]
    fn conformance_one_owner_at_a_time() {
        let (_scratch, case) = trusted("model-partial-owner");
        crate::platform::partial::conformance::one_owner_at_a_time(&case.join("part"));
    }

    #[test]
    fn conformance_resume_keeps_the_one_owner() {
        let (_scratch, case) = trusted("model-partial-resume");
        crate::platform::partial::conformance::resume_keeps_the_one_owner(&case.join("part"));
    }

    #[test]
    fn conformance_publish_returns_the_final() {
        let (_scratch, case) = trusted("model-partial-published");
        crate::platform::partial::conformance::publish_returns_the_final(&case.join("part"));
    }

    #[test]
    fn conformance_publish_keeps_an_arrival() {
        let (_scratch, case) = trusted("model-partial-arrival");
        crate::platform::partial::conformance::publish_keeps_an_arrival(&case.join("part"));
    }

    #[test]
    fn a_model_file_is_removed_where_a_folder_at_its_name_is_refused() {
        let (_scratch, case) = trusted("model-file-remove");
        let part = case.join("part");
        let inner = part.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("kept.bin"), b"kept").unwrap();
        let left = part.join("left.part");
        std::fs::write(&left, b"partial").unwrap();

        assert_eq!(remove_model_file(&inner), Err(Untrusted::Unsafe));
        assert_eq!(std::fs::read(inner.join("kept.bin")).unwrap(), b"kept");
        assert_eq!(remove_model_tree(&left), Err(Untrusted::Unsafe));
        assert_eq!(std::fs::read(&left).unwrap(), b"partial");
        assert_eq!(remove_model_file(&left), Ok(()));
        assert_eq!(
            std::fs::symlink_metadata(&left).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert_eq!(remove_model_file(&left), Ok(()), "a missing file is gone");
    }

    #[test]
    fn a_created_partial_that_its_check_refuses_is_removed() {
        let (_scratch, case) = trusted("model-create-refused");
        let dir = case.join("part");
        std::fs::create_dir_all(&dir).unwrap();
        // Everyone may append to whatever is made here, so the new partial is untrusted.
        crate::set_dacl(&dir, |user| {
            format!("D:P(A;OICI;FA;;;{user})(A;OICI;0x4;;;WD)")
        });
        let partial = dir.join("model.part");
        assert_eq!(create_model_write(&partial).err(), Some(Untrusted::Unsafe));
        assert_eq!(
            std::fs::symlink_metadata(&partial).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn a_part_folder_whose_children_would_inherit_untrusted_append_is_refused_before_any_write() {
        let (_scratch, case) = trusted("model-hold-heirs");
        let dir = case.join("part");
        std::fs::create_dir_all(&dir).unwrap();
        // Everyone may append to whatever is made here, though not to the folder itself.
        crate::set_dacl(&dir, |user| {
            format!("D:P(A;OICI;FA;;;{user})(A;OICIIO;0x4;;;WD)")
        });
        assert_eq!(hold_model_creation(&dir).err(), Some(Untrusted::Unsafe));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn a_created_partial_another_holder_locks_first_is_left_in_place() {
        let (_scratch, case) = trusted("model-create-locked");
        let dir = case.join("part");
        std::fs::create_dir_all(&dir).unwrap();
        let partial = dir.join("model.part");
        let (held, holder) = std::sync::mpsc::channel();
        let at = partial.clone();
        crate::pause_after_check(
            partial.clone(),
            Box::new(move || {
                // Another holder opens and locks the new partial before its creator does.
                let other = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .open(&at)
                    .unwrap();
                other.lock().unwrap();
                held.send(other).unwrap();
            }),
        );
        assert_eq!(create_model_write(&partial).err(), Some(Untrusted::Io));
        drop(
            holder
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap(),
        );
        assert_eq!(
            std::fs::symlink_metadata(&partial)
                .map(|found| found.is_file())
                .map_err(|error| error.kind()),
            Ok(true),
            "the other holder's partial stays"
        );
    }

    #[test]
    fn model_paths_refuse_unc_before_querying_a_drive_and_refuse_network_mappings() {
        assert_eq!(
            validate_path(Path::new(r"\\127.0.0.1\never-contact\models"), |_| panic!(
                "UNC must be lexical"
            )),
            Err(Untrusted::Unsafe)
        );
        assert_eq!(
            validate_path(Path::new(r"Z:\models"), |root| {
                assert_eq!(
                    root,
                    &[u16::from(b'Z'), u16::from(b':'), u16::from(b'\\'), 0]
                );
                windows_sys::Win32::System::WindowsProgramming::DRIVE_REMOTE
            }),
            Err(Untrusted::Unsafe)
        );
    }

    #[test]
    fn model_paths_publish_the_held_partial_without_replacing_an_unexpected_arrival() {
        let (_scratch, case) = trusted("model-publication");
        let held = create_model_dir(&case).unwrap();
        let parent = held.last().unwrap();
        let source = case.join("fixture.part");
        let target = case.join("fixture.bin");
        let mut file = create_model_write(&source).unwrap();
        file.write_all(b"verified").unwrap();
        file.sync_all().unwrap();
        assert_eq!(
            std::fs::rename(&source, source.with_extension("moved"))
                .map_err(|error| error.raw_os_error()),
            Err(Some(32))
        );
        let other = case.join("other");
        std::fs::create_dir(&other).unwrap();
        let refused = publish_model(file, parent, &other.join("fixture.bin")).unwrap_err();
        assert_eq!(refused.why, Untrusted::Reparse);
        let crate::Left::Partial(file) = refused.left else {
            panic!("a refusal before the rename hands the owner back");
        };
        drop(file);
        assert_eq!(std::fs::read(&source).unwrap(), b"verified");
        assert_eq!(
            std::fs::symlink_metadata(other.join("fixture.bin"))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );
        let file = open_model_write(&source).unwrap();
        std::fs::write(&target, b"arrival").unwrap();
        let refused = publish_model(file, parent, &target).unwrap_err();
        assert_eq!(refused.why, Untrusted::Io);
        assert!(matches!(refused.left, crate::Left::Partial(_)));
        drop(refused);
        assert_eq!(std::fs::read(&target).unwrap(), b"arrival");
        assert_eq!(std::fs::read(&source).unwrap(), b"verified");
        std::fs::remove_file(&target).unwrap();
        let file = open_model_write(&source).unwrap();
        let published = publish_model(file, parent, &target).unwrap_or_else(|refused| {
            panic!(
                "publication refused {:?}, OS code {:?}",
                refused.why,
                std::io::Error::last_os_error().raw_os_error()
            )
        });
        assert_eq!(std::fs::read(&target).unwrap(), b"verified");
        let probe = File::open(&target).unwrap();
        assert_eq!(
            probe
                .try_lock()
                .map_err(|error| matches!(error, std::fs::TryLockError::WouldBlock)),
            Ok(()),
            "the final's handle comes back unlocked"
        );
        drop(probe);
        let arrival = case.join("arrival.bin");
        std::fs::write(&arrival, b"arrival").unwrap();
        assert_eq!(
            std::fs::rename(&arrival, &target).map_err(|error| error.raw_os_error()),
            Err(Some(5)),
            "the published final's handle refuses a replacement (ERROR_ACCESS_DENIED)"
        );
        drop(published);
        assert_eq!(
            std::fs::rename(&arrival, &target).map_err(|error| error.raw_os_error()),
            Ok(()),
            "once the handle is dropped, nothing refuses the replacement"
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"arrival");
        assert_eq!(
            std::fs::symlink_metadata(source).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn the_default_local_app_data_chain_passes_the_existing_boundary() {
        let (_scratch, root) = trusted("local-app-data-chain");
        drop(owner_only_dir(&root).expect("an owner-only folder"));
        let roaming_profile = root.join("Profile");
        let local = roaming_profile.join("AppData").join("Local");
        std::fs::create_dir_all(&local).expect("ordinary profile chain");
        validate_model_path(&local).expect("ordinary local profile drive");

        let moved = root.join("Moved");
        let held = hold_chain(&local).expect("ordinary local application data");
        assert!(
            std::fs::rename(&roaming_profile, &moved).is_err(),
            "a held ancestor cannot move"
        );
        assert!(
            local.is_dir(),
            "a refused move preserves the original chain"
        );
        assert!(!moved.exists());
        drop(held);
        std::fs::rename(&roaming_profile, &moved).expect("releasing the chain allows the move");
        assert!(moved.join("AppData").join("Local").is_dir());
    }
}

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::CloudFilters::{
    CF_CONVERT_FLAG_MARK_IN_SYNC, CF_CREATE_FLAG_NONE, CF_FS_METADATA, CF_HYDRATION_POLICY,
    CF_HYDRATION_POLICY_FULL, CF_HYDRATION_POLICY_MODIFIER_NONE,
    CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC, CF_PLACEHOLDER_CREATE_INFO, CF_POPULATION_POLICY,
    CF_POPULATION_POLICY_ALWAYS_FULL, CF_POPULATION_POLICY_MODIFIER_NONE, CF_REGISTER_FLAG_NONE,
    CF_SYNC_POLICIES, CF_SYNC_REGISTRATION, CfConvertToPlaceholder, CfCreatePlaceholders,
    CfRegisterSyncRoot, CfUnregisterSyncRoot,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SPARSE_FILE, FILE_BASIC_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, SetFileAttributesW,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::{cancel, check, open, options, refuse, unread};
use crate::attach::{SealError, Unread};
use crate::scratch;

/// `ERROR_PRIVILEGE_NOT_HELD`: making a symbolic link needs admin or Developer Mode.
const NO_LINK_PRIVILEGE: i32 = 1314;
/// `ERROR_ACCESS_DENIED`, `ERROR_BAD_NETPATH` and `ERROR_BAD_NET_NAME`: the administrative share
/// needs admin and the Server service.
const NO_SHARE: [i32; 3] = [5, 53, 67];
/// `ERROR_OPERATION_ABORTED`: a cancelled read.
const ABORTED: i32 = 995;

/// Says a test skipped on the stderr handle, past the harness's capture, so a passing run shows it.
fn skipped(why: &str) {
    writeln!(std::io::stderr(), "skipped: {why}").expect("stderr");
}

fn refused<T>(result: Result<T, SealError>, why: Unread, what: &str) {
    assert_eq!(result.map(drop), Err(SealError::Unreadable(why)), "{what}");
}

/// A file holding `abc`, marked offline as a placeholder whose content isn't here would be.
fn offline(dir: &Path) -> PathBuf {
    let path = dir.join("offline.png");
    std::fs::write(&path, b"abc").expect("written");
    // SAFETY: the path is a NUL-terminated wide string that outlives the call.
    unsafe { SetFileAttributesW(&HSTRING::from(path.as_path()), FILE_ATTRIBUTE_OFFLINE) }
        .expect("marked offline");
    path
}

#[test]
fn a_local_regular_file_opens_with_its_length() {
    let dir = scratch::dir("picked-plain");
    let path = dir.join("picture.png");
    std::fs::write(&path, b"abc").expect("written");
    let (mut file, len) = open(&path).expect("opened");
    let mut read = Vec::new();
    file.read_to_end(&mut read).expect("read");
    assert_eq!((len, read.as_slice()), (3, &b"abc"[..]));
}

#[test]
fn a_directory_or_an_offline_file_is_refused() {
    let dir = scratch::dir("picked-refused");
    refused(open(&dir), Unread::NotAFile, "a directory");
    refused(open(&offline(&dir)), Unread::NotHere, "an offline file");
}

#[test]
fn a_file_someone_is_writing_is_refused() {
    let dir = scratch::dir("picked-written");
    let path = dir.join("picture.png");
    let writer = File::create(&path).expect("created");
    refused(open(&path), Unread::InUse, "a file someone is writing");
    drop(writer);
}

#[test]
fn a_handle_on_a_directory_a_device_or_an_offline_file_is_refused() {
    let dir = scratch::dir("picked-handles");
    let directory = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(&dir)
        .expect("the directory opens");
    refused(check(&directory), Unread::NotAFile, "a directory");
    let device = options().open(r"\\.\NUL").expect("the device opens");
    refused(check(&device), Unread::NotAFile, "a device");
    let offline = options().open(offline(&dir)).expect("the file opens");
    refused(check(&offline), Unread::NotHere, "an offline file");
}

#[test]
fn a_file_reached_through_a_share_is_refused() {
    let dir = scratch::dir("picked-share");
    let path = dir.join("picture.png");
    std::fs::write(&path, b"abc").expect("written");
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        panic!("a local path starts with its drive");
    };
    let Prefix::Disk(drive) = prefix.kind() else {
        panic!("the scratch folder is on a lettered drive");
    };
    let share = format!(r"\\localhost\{}$", char::from(drive));
    let remote: PathBuf = std::iter::once(Path::new(&share))
        .chain(components.map(|part| Path::new(part.as_os_str())))
        .collect();
    let file = match options().open(&remote) {
        Err(error)
            if error
                .raw_os_error()
                .is_some_and(|code| NO_SHARE.contains(&code)) =>
        {
            skipped("the drive's administrative share needs admin and the Server service");
            return;
        }
        opened => opened.expect("the drive's administrative share opens it"),
    };
    refused(check(&file), Unread::NotHere, "a file on a share");
}

#[test]
fn a_link_is_refused_on_its_path_and_its_handle() {
    let dir = scratch::dir("picked-link");
    let target = dir.join("target.png");
    std::fs::write(&target, b"abc").expect("written");
    let link = dir.join("link.png");
    if let Err(error) = std::os::windows::fs::symlink_file(&target, &link) {
        assert_eq!(error.raw_os_error(), Some(NO_LINK_PRIVILEGE), "{error:?}");
        skipped("making a symbolic link needs admin or Developer Mode");
        return;
    }
    refused(open(&link), Unread::NotAFile, "a link's path");
    let handle = options().open(&link).expect("the link itself opens");
    refused(check(&handle), Unread::NotAFile, "a link opened as itself");
}

#[test]
fn a_blocked_read_is_cancelled() {
    let (mut from, writer) = std::io::pipe().expect("a pipe");
    let (sent, got) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        sent.send(()).expect("started");
        from.read(&mut [0; 8])
    });
    got.recv().expect("the reader started");
    // Until the read starts there's nothing to cancel, so cancel again until it ends.
    for _ in 0..500 {
        cancel(&reader);
        if reader.is_finished() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(reader.is_finished(), "the read wasn't cancelled within 5 s");
    let ended = reader.join().expect("the reader returned");
    assert_eq!(
        ended.map_err(|error| error.raw_os_error()),
        Err(Some(ABORTED))
    );
    drop(writer);
}

/// A folder Windows syncs for a provider that never connects, so nothing could fetch a file's
/// content. Dropping it ends the sync and takes the files out of it.
pub(in crate::platform::windows) struct Synced(scratch::Scratch);

impl Synced {
    pub(in crate::platform::windows) fn new(dir: scratch::Scratch) -> Self {
        let registration = CF_SYNC_REGISTRATION {
            StructSize: size(&CF_SYNC_REGISTRATION::default()),
            ProviderName: w!("Kumochi tests"),
            ProviderVersion: w!("1"),
            ..Default::default()
        };
        let policies = CF_SYNC_POLICIES {
            StructSize: size(&CF_SYNC_POLICIES::default()),
            Hydration: CF_HYDRATION_POLICY {
                Primary: CF_HYDRATION_POLICY_FULL,
                Modifier: CF_HYDRATION_POLICY_MODIFIER_NONE,
            },
            Population: CF_POPULATION_POLICY {
                Primary: CF_POPULATION_POLICY_ALWAYS_FULL,
                Modifier: CF_POPULATION_POLICY_MODIFIER_NONE,
            },
            ..Default::default()
        };
        // SAFETY: the path and both structs, with their true sizes, outlive the call.
        unsafe {
            CfRegisterSyncRoot(
                &HSTRING::from(dir.path()),
                &raw const registration,
                &raw const policies,
                CF_REGISTER_FLAG_NONE,
            )
        }
        .expect("the folder syncs");
        Self(dir)
    }

    /// A synced file of `bytes` whose content is on this device.
    pub(in crate::platform::windows) fn here(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).expect("written");
        Self::sync(&path);
        path
    }

    /// A synced folder.
    pub(in crate::platform::windows) fn folder(&self, name: &str) {
        let path = self.0.join(name);
        std::fs::create_dir(&path).expect("made");
        Self::sync(&path);
    }

    fn sync(path: &Path) {
        let file = File::options()
            .read(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)
            .expect("opened alone");
        // SAFETY: the handle is the open file's, borrowed for the call, which waits.
        unsafe {
            CfConvertToPlaceholder(
                HANDLE(file.as_raw_handle()),
                None,
                0,
                CF_CONVERT_FLAG_MARK_IN_SYNC,
                None,
                None,
            )
        }
        .expect("it syncs");
    }

    /// An online-only file of `len` bytes: its name and size are here, its content is not.
    pub(in crate::platform::windows) fn away(&self, name: &str, len: i64) -> PathBuf {
        let relative = HSTRING::from(name);
        let identity = b"away";
        let mut placeholders = [CF_PLACEHOLDER_CREATE_INFO {
            RelativeFileName: PCWSTR(relative.as_ptr()),
            FsMetadata: CF_FS_METADATA {
                BasicInfo: FILE_BASIC_INFO {
                    FileAttributes: FILE_ATTRIBUTE_ARCHIVE.0,
                    ..Default::default()
                },
                FileSize: len,
            },
            FileIdentity: identity.as_ptr().cast(),
            FileIdentityLength: 4,
            Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
            ..Default::default()
        }];
        // SAFETY: the folder's path, the file's name and its identity outlive the call.
        unsafe {
            CfCreatePlaceholders(
                &HSTRING::from(self.0.path()),
                &mut placeholders,
                CF_CREATE_FLAG_NONE,
                None,
            )
        }
        .expect("an online-only file");
        self.0.join(name)
    }
}

impl Drop for Synced {
    fn drop(&mut self) {
        // SAFETY: the path outlives the call.
        unsafe { CfUnregisterSyncRoot(&HSTRING::from(self.0.path())) }.ok();
    }
}

fn size<T>(of: &T) -> u32 {
    u32::try_from(size_of_val(of)).expect("a small struct")
}

/// Windows' own placeholders, as `OneDrive` makes them: one whose content is on the device is read,
/// and an online-only one is refused without being fetched.
#[test]
fn a_synced_file_opens_only_when_its_content_is_here() {
    let synced = Synced::new(scratch::dir("picked-synced"));
    let content = vec![7_u8; 64 * 1024];
    let here = synced.here("here.png", &content);
    let away = synced.away("away.png", 64 * 1024);
    let attributes = |path: &Path| {
        std::fs::symlink_metadata(path)
            .expect("listed")
            .file_attributes()
    };
    let before = attributes(&away);
    writeln!(
        std::io::stderr(),
        "attributes: here {:#010x}, away {before:#010x}",
        attributes(&here)
    )
    .expect("stderr");
    assert_ne!(before & FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0, 0);
    let (mut file, len) = open(&here).expect("a file on the device opens");
    let mut read = Vec::new();
    file.read_to_end(&mut read).expect("read");
    assert!(len == 64 * 1024 && read == content);
    refused(open(&away), Unread::NotHere, "an online-only file");
    assert_eq!(
        attributes(&away),
        before,
        "the online-only file was fetched"
    );
}

#[test]
fn each_failed_open_or_read_says_why() {
    for (code, why) in [
        (2, Unread::Missing),
        (3, Unread::Missing),
        (53, Unread::NotHere),
        (67, Unread::NotHere),
        (5, Unread::Denied),
        (32, Unread::InUse),
        (33, Unread::InUse),
        (1117, Unread::Failed),
    ] {
        let error = std::io::Error::from_raw_os_error(code);
        assert_eq!(unread(&error), SealError::Unreadable(why), "{code}");
    }
}

#[test]
fn a_placeholder_is_not_here_even_with_its_reparse_bit_showing() {
    let exposed = FILE_ATTRIBUTE_REPARSE_POINT.0
        | FILE_ATTRIBUTE_SPARSE_FILE.0
        | FILE_ATTRIBUTE_OFFLINE.0
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
    let disguised = FILE_ATTRIBUTE_ARCHIVE.0 | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
    for attributes in [exposed, disguised] {
        assert_eq!(
            refuse(attributes),
            Err(SealError::Unreadable(Unread::NotHere)),
            "{attributes:#010x}"
        );
    }
    assert_eq!(
        refuse(FILE_ATTRIBUTE_REPARSE_POINT.0),
        Err(SealError::Unreadable(Unread::NotAFile))
    );
    assert_eq!(refuse(FILE_ATTRIBUTE_ARCHIVE.0), Ok(()));
}

//! The parent-bound store, held in custody's product folder (docs/development/architecture.md,
//! "The held store"). Once bound, SQLite's unix call table and the store's own file operations
//! reach a store file only through [`resolve`]: the held product descriptor and the file's last
//! name, following no link. Every other path refuses, apart from the two devices SQLite opens. All
//! of the binding's FFI and `unsafe` live here.

use std::ffi::{CStr, CString, OsStr, OsString, c_char, c_int};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, IntoRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};

use rusqlite::ffi;
use rustix::fs::{Access, AtFlags, FileType, Mode, OFlags, RenameFlags, Stat};
use rustix::io::Errno;

/// The bundled SQLite whose unix call table was reviewed: 3.54.1.
const REVIEWED_VERSION: c_int = 3_054_001;

/// The call table's names on macOS, in the order `xNextSystemCall` walks them; any other table
/// refuses the binding until it's reviewed again.
const REVIEWED_CALLS: [&CStr; 24] = [
    c"open",
    c"close",
    c"access",
    c"getcwd",
    c"stat",
    c"fstat",
    c"ftruncate",
    c"fcntl",
    c"read",
    c"pread",
    c"write",
    c"pwrite",
    c"fchmod",
    c"unlink",
    c"openDirectory",
    c"mkdir",
    c"rmdir",
    c"fchown",
    c"geteuid",
    c"mmap",
    c"munmap",
    c"getpagesize",
    c"readlink",
    c"lstat",
];

/// The devices SQLite opens by name: its randomness, and the filler for low descriptors.
const DEVICES: [&CStr; 2] = [c"/dev/urandom", c"/dev/null"];

/// Why a binding refused; the start refuses as a custody fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindError {
    /// This process already bound its store.
    Bound,
    /// Custody couldn't lend its product folder.
    Lend,
    /// The product path isn't an absolute path a C string can carry.
    Path,
    /// The bundled SQLite isn't the reviewed one: its version, its VFS or its call table.
    Unreviewed,
    /// A call didn't install or read back, or `unix-posix` didn't become the default; the prior
    /// calls and the prior default VFS are back.
    Install,
}

/// A path the binding doesn't hold.
#[derive(Debug)]
pub(in crate::platform) struct Refused;

impl From<Refused> for io::Error {
    fn from(_: Refused) -> Self {
        io::ErrorKind::PermissionDenied.into()
    }
}

/// The one held product folder of this process, for the life of the process.
struct Binding {
    product: OwnedFd,
    /// The product folder's absolute path, as custody walked it.
    path: CString,
    /// The leaf names a store path may end in.
    names: Vec<CString>,
    /// Each name's identity when the `open` hook first served it.
    served: Mutex<Vec<Option<(u64, u64)>>>,
}

static BINDING: OnceLock<Binding> = OnceLock::new();

/// Binds this process's store files to `product`, the folder at `path`, before its first SQLite
/// call, for the life of the process: SQLite's default VFS becomes `unix-posix` and its path calls
/// resolve through the held folder. `names` are the leaf names a store path may end in. A process
/// binds once; only tests, which start twice on one folder, bind it again, and that renews only its
/// first-open observation.
///
/// # Errors
/// A second binding (of another folder, in tests), a path that isn't absolute, an unreviewed
/// SQLite, or an install that didn't take; on the last, the prior calls and the prior default VFS
/// are back and nothing is bound.
pub(in crate::platform) fn bind(
    product: OwnedFd,
    path: &Path,
    names: &[OsString],
) -> Result<(), BindError> {
    bind_with(product, path, names, |_| false)
}

/// A step of the install that a test can fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::platform) enum Step {
    Version,
    Table,
    Set(usize),
    ReadBack(usize),
    Default,
}

/// [`bind`], failing the install at each `step` for which `fault` is true.
pub(in crate::platform) fn bind_with(
    product: OwnedFd,
    path: &Path,
    names: &[OsString],
    fault: impl Fn(Step) -> bool,
) -> Result<(), BindError> {
    if let Some(binding) = BINDING.get() {
        return if cfg!(test) {
            rebind(binding, &product, path, names)
        } else {
            Err(BindError::Bound)
        };
    }
    let c = |name: &OsStr| CString::new(name.as_bytes()).map_err(|_| BindError::Path);
    if !path.is_absolute() {
        return Err(BindError::Path);
    }
    let binding = Binding {
        product,
        path: c(path.as_os_str())?,
        names: names.iter().map(|name| c(name)).collect::<Result<_, _>>()?,
        served: Mutex::new(vec![None; names.len()]),
    };
    install(&fault)?;
    BINDING.set(binding).map_err(|_| BindError::Bound)
}

/// A test's later binding of the folder this process holds, at the same path with the same names:
/// its next open is observed afresh. Any other folder refuses. It doesn't check the hooks again.
fn rebind(
    binding: &Binding,
    product: &OwnedFd,
    path: &Path,
    names: &[OsString],
) -> Result<(), BindError> {
    let same = is_product(product)
        && binding.path.as_bytes() == path.as_os_str().as_bytes()
        && binding.names.len() == names.len()
        && binding
            .names
            .iter()
            .zip(names)
            .all(|(held, name)| held.as_bytes() == name.as_bytes());
    if !same {
        return Err(BindError::Bound);
    }
    binding
        .served
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .fill(None);
    Ok(())
}

/// Whether this process's store is bound.
pub(crate) fn bound() -> bool {
    BINDING.get().is_some()
}

/// The held volume is selected by custody, never by following the folder name again.
pub(in crate::platform) fn folder(dir: &Path) -> io::Result<BorrowedFd<'static>> {
    let binding = BINDING
        .get()
        .filter(|binding| binding.path.as_bytes() == dir.as_os_str().as_bytes())
        .ok_or(Refused)?;
    Ok(binding.product.as_fd())
}

/// The held descriptor and the last name of a store path; any other path refuses.
fn resolve(path: &CStr) -> Result<(BorrowedFd<'static>, &CStr), Refused> {
    locate(path).map(|(_, folder, leaf)| (folder, leaf))
}

/// [`resolve`], with the leaf's place in the name set.
fn locate(path: &CStr) -> Result<(usize, BorrowedFd<'static>, &CStr), Refused> {
    let binding = BINDING.get().ok_or(Refused)?;
    let bytes = path.to_bytes_with_nul();
    let slash = bytes
        .iter()
        .rposition(|&byte| byte == b'/')
        .ok_or(Refused)?;
    let leaf = CStr::from_bytes_with_nul(&bytes[slash + 1..]).map_err(|_| Refused)?;
    let index = binding.names.iter().position(|name| **name == *leaf);
    match index {
        Some(index) if bytes[..slash] == *binding.path.as_bytes() => {
            Ok((index, binding.product.as_fd(), leaf))
        }
        _ => Err(Refused),
    }
}

/// [`resolve`] for a Rust path: the held folder and the leaf name.
pub(in crate::platform) fn resolve_path(path: &Path) -> io::Result<(BorrowedFd<'static>, CString)> {
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| Refused)?;
    let (folder, leaf) = resolve(&path)?;
    Ok((folder, leaf.to_owned()))
}

/// Whether `folder` is the bound product folder, by identity.
pub(in crate::platform) fn is_product(folder: impl AsFd) -> bool {
    let Some(binding) = BINDING.get() else {
        return false;
    };
    match (
        rustix::fs::fstat(folder),
        rustix::fs::fstat(&binding.product),
    ) {
        (Ok(folder), Ok(product)) => identity(&folder) == identity(&product),
        _ => false,
    }
}

/// Whether the `open` hook served the file `main` names, and that file is still the one the held
/// folder has at that name. It shows that open went through the hook, and no other operation.
pub(in crate::platform) fn observed(main: &Path) -> bool {
    let (Some(binding), Ok(main)) = (BINDING.get(), CString::new(main.as_os_str().as_bytes()))
    else {
        return false;
    };
    let Ok((index, folder, leaf)) = locate(&main) else {
        return false;
    };
    let served = binding
        .served
        .lock()
        .unwrap_or_else(PoisonError::into_inner)[index];
    let held = rustix::fs::statat(folder, leaf, AtFlags::SYMLINK_NOFOLLOW);
    held.is_ok_and(|held| served == Some(identity(&held)))
}

fn identity(stat: &Stat) -> (u64, u64) {
    (u64::from(stat.st_dev.cast_unsigned()), stat.st_ino)
}

/// Whether `path` names a regular file in the held folder, not following a link.
pub(in crate::platform) fn entry_is_file(path: &Path) -> io::Result<bool> {
    let (folder, leaf) = resolve_path(path)?;
    let stat = rustix::fs::statat(folder, &leaf, AtFlags::SYMLINK_NOFOLLOW)?;
    Ok(FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile)
}

/// The length of what `path` names in the held folder; a link there isn't followed.
pub(in crate::platform) fn len(path: &Path) -> io::Result<u64> {
    let (folder, leaf) = resolve_path(path)?;
    let stat = rustix::fs::statat(folder, &leaf, AtFlags::SYMLINK_NOFOLLOW)?;
    Ok(stat.st_size.cast_unsigned())
}

/// Creates an empty file at the name `path` in the held folder with SQLite's permissions, never
/// over anything there, a link included.
pub(in crate::platform) fn create_new_file(path: &Path) -> io::Result<()> {
    let (folder, leaf) = resolve_path(path)?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    rustix::fs::openat(folder, &leaf, flags, Mode::from_raw_mode(0o644))?;
    Ok(())
}

/// Removes the name `path` from the held folder.
pub(in crate::platform) fn remove_file(path: &Path) -> io::Result<()> {
    let (folder, leaf) = resolve_path(path)?;
    Ok(rustix::fs::unlinkat(folder, &leaf, AtFlags::empty())?)
}

/// Renames `from` to `to` within the held folder, never over a name already there.
pub(in crate::platform) fn publish_file(from: &Path, to: &Path) -> io::Result<()> {
    let (folder, from) = resolve_path(from)?;
    let (_, to) = resolve_path(to)?;
    Ok(rustix::fs::renameat_with(
        folder,
        &from,
        folder,
        &to,
        RenameFlags::NOREPLACE,
    )?)
}

/// Gives the file `from` names in the held folder the second name `to` there, never over a name
/// already there; a link at `from` is linked, not followed.
pub(in crate::platform) fn link_file(from: &Path, to: &Path) -> io::Result<()> {
    let (folder, from) = resolve_path(from)?;
    let (_, to) = resolve_path(to)?;
    Ok(rustix::fs::linkat(
        folder,
        &from,
        folder,
        &to,
        AtFlags::empty(),
    )?)
}

/// Orders the WAL's removal before the rename. The store confirms the resulting name before
/// reopening, even on a rename error.
pub(in crate::platform) fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    if !entry_is_file(from)? || !entry_is_file(to)? {
        return Err(Refused.into());
    }
    let (folder, from) = resolve_path(from)?;
    let (_, to) = resolve_path(to)?;
    sync_folder(folder)?;
    Ok(rustix::fs::renameat(folder, &from, folder, &to)?)
}

/// Flushes the file `path` names in the held folder, which no connection has open.
pub(in crate::platform) fn flush_file(path: &Path) -> io::Result<()> {
    let (folder, leaf) = resolve_path(path)?;
    let flags = OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file = rustix::fs::openat(folder, &leaf, flags, Mode::empty())?;
    Ok(rustix::fs::fcntl_fullfsync(file)?)
}

/// Makes a published name durable by syncing the held folder itself.
pub(in crate::platform) fn confirm_file(path: &Path) -> io::Result<()> {
    let (folder, _) = resolve_path(path)?;
    sync_folder(folder)
}

/// Fail the nth directory sync once, in an isolated purge test.
#[cfg(test)]
pub(crate) static FAIL_PURGE_SYNC: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(0);

fn sync_folder(folder: BorrowedFd<'_>) -> io::Result<()> {
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::Relaxed;
        if FAIL_PURGE_SYNC.try_update(Relaxed, Relaxed, |n| n.checked_sub(1)) == Ok(1) {
            return Err(io::Error::other("injected directory sync failure"));
        }
    }
    Ok(rustix::fs::fcntl_fullfsync(folder)?)
}

/// A C path SQLite passed, or `None` for a null pointer.
///
/// # Safety
/// `path` is null or a nul-terminated string that outlives the call.
unsafe fn c_path<'a>(path: *const c_char) -> Option<&'a CStr> {
    // SAFETY: the caller passes null or a live nul-terminated string.
    (!path.is_null()).then(|| unsafe { CStr::from_ptr(path) })
}

/// Sets `errno` as the calls SQLite expects do; they then answer -1.
fn set_errno(errno: Errno) {
    // SAFETY: a plain query of this thread's errno slot.
    let slot = unsafe { libc::__error() };
    // SAFETY: `__error` returns this thread's live errno slot.
    unsafe { *slot = errno.raw_os_error() };
}

/// -1 with `errno` set, or 0.
fn answered(result: Result<(), Errno>) -> c_int {
    match result {
        Ok(()) => 0,
        Err(errno) => {
            set_errno(errno);
            -1
        }
    }
}

/// Writes `stat` to SQLite's buffer.
///
/// # Safety
/// `buffer` is a valid, writable `struct stat`.
unsafe fn answer_stat(buffer: *mut libc::stat, stat: Result<Stat, Errno>) -> c_int {
    answered(stat.map(|stat| {
        // SAFETY: the caller passes SQLite's writable stat buffer.
        unsafe { buffer.write(stat) };
    }))
}

unsafe extern "C" fn open_hook(path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    // SAFETY: SQLite passes a nul-terminated path.
    let Some(path) = (unsafe { c_path(path) }) else {
        return answered(Err(Errno::INVAL));
    };
    if DEVICES.contains(&path) {
        // SAFETY: a nul-terminated path with SQLite's own flags and mode.
        return unsafe { libc::open(path.as_ptr(), flags, mode.cast_unsigned()) };
    }
    let (Ok((index, folder, leaf)), Ok(mode)) = (locate(path), u16::try_from(mode)) else {
        return answered(Err(Errno::ACCESS));
    };
    let flags =
        OFlags::from_bits_retain(flags.cast_unsigned()) | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match rustix::fs::openat(folder, leaf, flags, Mode::from_raw_mode(mode)) {
        Ok(file) => {
            if let (Some(binding), Ok(stat)) = (BINDING.get(), rustix::fs::fstat(&file)) {
                binding
                    .served
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)[index]
                    .get_or_insert(identity(&stat));
            }
            file.into_raw_fd()
        }
        Err(errno) => answered(Err(errno)),
    }
}

unsafe extern "C" fn access_hook(path: *const c_char, mode: c_int) -> c_int {
    // SAFETY: SQLite passes a nul-terminated path.
    let Some(Ok((folder, leaf))) = (unsafe { c_path(path) }).map(resolve) else {
        return answered(Err(Errno::ACCESS));
    };
    let access = Access::from_bits_retain(mode);
    answered(rustix::fs::accessat(
        folder,
        leaf,
        access,
        AtFlags::SYMLINK_NOFOLLOW,
    ))
}

unsafe extern "C" fn stat_hook(path: *const c_char, buffer: *mut libc::stat) -> c_int {
    // SAFETY: SQLite passes a nul-terminated path.
    let Some(Ok((folder, leaf))) = (unsafe { c_path(path) }).map(resolve) else {
        return answered(Err(Errno::ACCESS));
    };
    let stat = rustix::fs::statat(folder, leaf, AtFlags::SYMLINK_NOFOLLOW);
    // SAFETY: SQLite passes its writable stat buffer.
    unsafe { answer_stat(buffer, stat) }
}

/// SQLite `lstat`s each folder of a path it canonicalizes: the product folder answers from the
/// held descriptor and the folders above it pass through, read-only; store names answer from the
/// held folder.
unsafe extern "C" fn lstat_hook(path: *const c_char, buffer: *mut libc::stat) -> c_int {
    // SAFETY: SQLite passes a nul-terminated path.
    let (Some(path), Some(binding)) = (unsafe { c_path(path) }, BINDING.get()) else {
        return answered(Err(Errno::ACCESS));
    };
    let stat = if path == binding.path.as_c_str() {
        rustix::fs::fstat(&binding.product)
    } else if let Ok((folder, leaf)) = resolve(path) {
        rustix::fs::statat(folder, leaf, AtFlags::SYMLINK_NOFOLLOW)
    } else if above(path.to_bytes(), binding.path.as_bytes()) {
        rustix::fs::lstat(path)
    } else {
        Err(Errno::ACCESS)
    };
    // SAFETY: SQLite passes its writable stat buffer.
    unsafe { answer_stat(buffer, stat) }
}

/// Whether `folder` is one of the folders above the product folder at `product`.
fn above(folder: &[u8], product: &[u8]) -> bool {
    folder == b"/"
        || product
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with(b"/"))
}

unsafe extern "C" fn unlink_hook(path: *const c_char) -> c_int {
    // SAFETY: SQLite passes a nul-terminated path.
    let Some(Ok((folder, leaf))) = (unsafe { c_path(path) }).map(resolve) else {
        return answered(Err(Errno::ACCESS));
    };
    answered(rustix::fs::unlinkat(folder, leaf, AtFlags::empty()))
}

/// SQLite asks for the folder of the file it names, to sync it after a create or a delete; an
/// admitted file's folder is the held one, as a duplicate SQLite closes.
unsafe extern "C" fn open_directory_hook(path: *const c_char, out: *mut c_int) -> c_int {
    // SAFETY: SQLite passes a nul-terminated path.
    let Some(Ok((folder, _))) = (unsafe { c_path(path) }).map(resolve) else {
        return ffi::SQLITE_CANTOPEN;
    };
    match rustix::io::fcntl_dupfd_cloexec(folder, 3) {
        Ok(folder) => {
            // SAFETY: SQLite passes a writable descriptor slot.
            unsafe { out.write(folder.into_raw_fd()) };
            ffi::SQLITE_OK
        }
        Err(_) => ffi::SQLITE_CANTOPEN,
    }
}

/// `readlink`, `mkdir` and `rmdir` serve no held store path.
unsafe extern "C" fn readlink_hook(_: *const c_char, _: *mut c_char, _: usize) -> isize {
    set_errno(Errno::ACCESS);
    -1
}

unsafe extern "C" fn mkdir_hook(_: *const c_char, _: libc::mode_t) -> c_int {
    answered(Err(Errno::ACCESS))
}

unsafe extern "C" fn rmdir_hook(_: *const c_char) -> c_int {
    answered(Err(Errno::ACCESS))
}

/// Puts back SQLite's own `open`, so a test can open around the hook.
#[cfg(test)]
pub(crate) fn unhook_open() {
    let posix = Table::reviewed(&|_| false)
        .expect("the reviewed SQLite")
        .posix;
    // SAFETY: SQLite's registered VFS lives for the process.
    let set = unsafe { (*posix).xSetSystemCall }.expect("xSetSystemCall");
    // SAFETY: a nul-terminated name; a null call puts back SQLite's own open.
    let reset = unsafe { set(posix, c"open".as_ptr(), None) };
    assert_eq!(reset, ffi::SQLITE_OK, "SQLite's own open is back");
}

type Syscall = unsafe extern "C" fn();
type OpenCall = unsafe extern "C" fn(*const c_char, c_int, c_int) -> c_int;
type AccessCall = unsafe extern "C" fn(*const c_char, c_int) -> c_int;
type StatCall = unsafe extern "C" fn(*const c_char, *mut libc::stat) -> c_int;
type PathCall = unsafe extern "C" fn(*const c_char) -> c_int;
type DirectoryCall = unsafe extern "C" fn(*const c_char, *mut c_int) -> c_int;
type MkdirCall = unsafe extern "C" fn(*const c_char, libc::mode_t) -> c_int;
type ReadlinkCall = unsafe extern "C" fn(*const c_char, *mut c_char, usize) -> isize;

macro_rules! syscall {
    ($hook:expr, $ty:ty) => {{
        let hook: $ty = $hook;
        // SAFETY: SQLite calls this entry with the signature its table declares for it, which is
        // the hook's own; the table stores every call as a bare function pointer.
        unsafe { std::mem::transmute::<$ty, Syscall>(hook) }
    }};
}

/// The calls the binding replaces, by name, as the call table stores them.
fn hooks() -> [(&'static CStr, Syscall); 9] {
    [
        (c"open", syscall!(open_hook, OpenCall)),
        (c"access", syscall!(access_hook, AccessCall)),
        (c"stat", syscall!(stat_hook, StatCall)),
        (c"unlink", syscall!(unlink_hook, PathCall)),
        (
            c"openDirectory",
            syscall!(open_directory_hook, DirectoryCall),
        ),
        (c"mkdir", syscall!(mkdir_hook, MkdirCall)),
        (c"rmdir", syscall!(rmdir_hook, PathCall)),
        (c"readlink", syscall!(readlink_hook, ReadlinkCall)),
        (c"lstat", syscall!(lstat_hook, StatCall)),
    ]
}

type SetCall =
    unsafe extern "C" fn(*mut ffi::sqlite3_vfs, *const c_char, ffi::sqlite3_syscall_ptr) -> c_int;
type GetCall =
    unsafe extern "C" fn(*mut ffi::sqlite3_vfs, *const c_char) -> ffi::sqlite3_syscall_ptr;

/// The prior default VFS and `unix-posix`'s call-table methods, once SQLite is the reviewed one.
struct Table {
    prior: *mut ffi::sqlite3_vfs,
    posix: *mut ffi::sqlite3_vfs,
    set: SetCall,
    get: GetCall,
}

impl Table {
    fn reviewed(fault: &impl Fn(Step) -> bool) -> Option<Self> {
        // SAFETY: a plain query of the linked library.
        let version = unsafe { ffi::sqlite3_libversion_number() };
        if version != REVIEWED_VERSION || fault(Step::Version) {
            return None;
        }
        // SAFETY: a null name asks for the default VFS; SQLite initializes itself first.
        let prior = unsafe { ffi::sqlite3_vfs_find(std::ptr::null()) };
        // SAFETY: a nul-terminated name.
        let posix = unsafe { ffi::sqlite3_vfs_find(c"unix-posix".as_ptr()) };
        if prior.is_null() || posix.is_null() {
            return None;
        }
        // SAFETY: SQLite's registered VFS objects live for the process.
        let methods = unsafe { &*posix };
        let (3.., Some(set), Some(get), Some(next)) = (
            methods.iVersion,
            methods.xSetSystemCall,
            methods.xGetSystemCall,
            methods.xNextSystemCall,
        ) else {
            return None;
        };
        let mut walked = Vec::new();
        let mut name = std::ptr::null();
        loop {
            // SAFETY: null or the name the last step returned, as SQLite's walk takes.
            name = unsafe { next(posix, name) };
            // SAFETY: SQLite's call names are static nul-terminated strings.
            let Some(call) = (unsafe { c_path(name) }) else {
                break;
            };
            walked.push(call);
        }
        (walked == REVIEWED_CALLS && !fault(Step::Table)).then_some(Self {
            prior,
            posix,
            set,
            get,
        })
    }

    /// Puts back every default call and the prior default VFS.
    fn restore(&self) {
        // SAFETY: a null name resets every call to its default.
        unsafe { (self.set)(self.posix, std::ptr::null(), None) };
        // SAFETY: the prior default VFS is registered and lives for the process.
        unsafe { ffi::sqlite3_vfs_register(self.prior, 1) };
    }
}

/// Installs every hook and reads each back, then makes `unix-posix` the default VFS; on any
/// failure puts the prior calls and the prior default VFS back.
fn install(fault: &impl Fn(Step) -> bool) -> Result<(), BindError> {
    let table = Table::reviewed(fault).ok_or(BindError::Unreviewed)?;
    let installed = hooks()
        .into_iter()
        .enumerate()
        .all(|(index, (name, hook))| {
            // SAFETY: a nul-terminated call name and a hook of that call's signature.
            let set = unsafe { (table.set)(table.posix, name.as_ptr(), Some(hook)) };
            // SAFETY: a nul-terminated call name.
            let read = unsafe { (table.get)(table.posix, name.as_ptr()) };
            set == ffi::SQLITE_OK
                && !fault(Step::Set(index))
                && read.is_some_and(|read| std::ptr::fn_addr_eq(read, hook))
                && !fault(Step::ReadBack(index))
        });
    // SAFETY: `unix-posix` is registered and lives for the process.
    let registered =
        installed && unsafe { ffi::sqlite3_vfs_register(table.posix, 1) } == ffi::SQLITE_OK;
    // SAFETY: a null name asks for the default VFS.
    let default = unsafe { ffi::sqlite3_vfs_find(std::ptr::null()) };
    if registered && default == table.posix && !fault(Step::Default) {
        return Ok(());
    }
    table.restore();
    Err(BindError::Install)
}

#[cfg(test)]
mod tests;

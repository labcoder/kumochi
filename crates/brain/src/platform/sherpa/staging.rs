//! The Windows load policy for sherpa-onnx and ONNX Runtime: staging the pinned DLLs into an
//! owner-only folder, refusing a conflicting import closure and loading by full path with imports
//! from the system folder only. The ABI it hands the loaded libraries to is shared.

use std::fs::File;
use std::io;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kumochi_protocol::constants;
use kumochi_protocol::voice::{NATIVE_FILES, NativeFile};
use kumochi_storage::hold_file;

use super::super::library::{Library, PinError, check_pin};
use super::super::windows::{is_held, missing_dependency, modules, open_locked, system_dir};
use super::super::{hold_chain, owner_only_dir};
use super::{NativeError, Sherpa, telemetry, untrusted};

pub(super) const SHERPA: &str = "sherpa-onnx-c-api.dll";
/// Where the pins are staged, under the trusted root.
const STAGE: [&str; 2] = ["natives", "sherpa-onnx-2.0.1"];
/// Held in the first staging folder by the one worker that's staging.
const STAGING_LOCK: &str = "staging.lock";
/// How long a worker waits for another's copy, well under a load's 30 s [guess].
const STAGING_WAIT: Duration = Duration::from_secs(15);
pub(super) const ORT: &str = "onnxruntime.dll";

/// Every module the two pinned DLLs import by name, lower case, from the import tables in
/// `docs/development/voice-natives.md`; `measure_native_imports` keeps it honest.
pub(crate) const NATIVE_CLOSURE: [&str; 10] = [
    SHERPA,
    ORT,
    "msvcp140.dll",
    "msvcp140_1.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
    "ucrtbase.dll",
    "dbghelp.dll",
    "setupapi.dll",
    "dxgi.dll",
];

impl Sherpa {
    /// Loads both pinned DLLs, staged from `source` into `root` (see [`stage`]). In order,
    /// stopping at the first failure: refuses if any module of their import closure is already
    /// loaded from an unexpected folder; stages and holds them; loads ONNX Runtime and turns its
    /// telemetry off, then loads sherpa-onnx, by full path with imports from the system folder
    /// only, while every folder above them and their verified handles stay held; checks that every
    /// new module is a pin or a system module; then resolves the exports and checks the release.
    pub(crate) fn load(source: &Path, root: &Path) -> Result<Self, NativeError> {
        let system = system_dir().map_err(|_| NativeError::Load)?;
        let before = modules().map_err(|_| NativeError::Load)?;
        let natives = STAGE
            .iter()
            .fold(root.to_owned(), |dir, name| dir.join(name));
        check_closure(&before, &system, &natives)?;
        // A library that misses its pin is a damaged install, not a changed voice file.
        let staged = stage(source, root, NATIVE_FILES).map_err(|error| match error {
            NativeError::Pin => NativeError::Load,
            error => error,
        })?;
        let ort = staged.load_ort()?;
        let telemetry_off = telemetry::disable(&ort)?;
        let sherpa = staged.load_sherpa(telemetry_off)?;
        drop(staged);
        let after = modules().map_err(|_| NativeError::Unexpected)?;
        if check_closure(&after, &system, &natives).is_err()
            || !only_expected_added(&before, &after, &system, &natives)
        {
            return Err(NativeError::Unexpected);
        }
        Sherpa::new(sherpa, ort)
    }
}

/// The trusted root natives are staged under: Kumochi's folder in the local application data
/// folder the shell reports, never the environment's `LOCALAPPDATA`, or the admitted override
/// in a Gate or debug build. Its parent's chain is held while it's made.
pub(crate) fn staging_root() -> Result<PathBuf, NativeError> {
    let parent = kumochi_storage::local_app_data(kumochi_storage::Today::KnownFolder)
        .map_err(|_| NativeError::Unsafe)?;
    let _parent = hold_chain(&parent).map_err(|_| NativeError::Unsafe)?;
    let root = parent.join(constants::DATA_DIR);
    super::super::product_folder(&root).map_err(|_| NativeError::Unsafe)?;
    Ok(root)
}

/// The pins staged in an owner-only folder. Every folder from the volume root down to it, and
/// each staged DLL, stays open until this drops, so none of their names can be rebound.
pub(crate) struct Staged {
    dir: PathBuf,
    // Fields drop in order: the files before the folders above them.
    files: Vec<(&'static str, File)>,
    _folders: Vec<File>,
}

/// Only this module loads a staged DLL by name, so sherpa-onnx can't load without
/// [`telemetry::TelemetryOff`].
mod load {
    use super::{Library, NativeError, ORT, SHERPA, Staged, missing_dependency, telemetry};

    impl Staged {
        pub(super) fn load_ort(&self) -> Result<Library, NativeError> {
            self.load(ORT)
        }

        pub(super) fn load_sherpa(
            &self,
            _: telemetry::TelemetryOff,
        ) -> Result<Library, NativeError> {
            self.load(SHERPA)
        }

        #[cfg(test)]
        pub(in crate::platform::sherpa) fn load_named(
            &self,
            name: &str,
        ) -> Result<Library, NativeError> {
            self.load(name)
        }

        /// Loads the staged DLL `name` by full path while its verified handle is held.
        fn load(&self, name: &str) -> Result<Library, NativeError> {
            if !self.files.iter().any(|(staged, _)| *staged == name) {
                return Err(NativeError::Missing);
            }
            Library::load(&self.dir.join(name)).map_err(|error| {
                if missing_dependency(&error) {
                    NativeError::Dependency
                } else {
                    NativeError::Load
                }
            })
        }
    }
}

/// Stages `pins` from `source` into `root\natives\sherpa-onnx-2.0.1`. `root` and every folder
/// above it must be trusted (see `platform::windows::protected`); the two staging folders are
/// made owner-only. A staged file that matches its pin is kept; any other is replaced by a copy
/// read through a source handle that refuses writers and checked while it streams. Each staged
/// file is then opened against writers and deleters, checked and verified through that handle.
/// Speech input's worker and Supertonic's start together, so one stages at a time; the other then
/// finds the copies made.
pub(crate) fn stage(
    source: &Path,
    root: &Path,
    pins: &[NativeFile],
) -> Result<Staged, NativeError> {
    let mut folders = hold_chain(root).map_err(untrusted)?;
    let mut dir = root.to_owned();
    for name in STAGE {
        dir.push(name);
        folders.push(owner_only_dir(&dir).map_err(untrusted)?);
    }
    let _staging = staging_lock(&root.join(STAGE[0]), STAGING_WAIT)?;
    let mut files = Vec::with_capacity(pins.len());
    for pin in pins {
        let path = dir.join(pin.name);
        let held = match hold_verified(&path, pin) {
            Err(NativeError::Missing | NativeError::Pin) => {
                copy_pin(&source.join(pin.name), &path, pin)?;
                hold_verified(&path, pin)?
            }
            held => held?,
        };
        files.push((pin.name, held));
    }
    Ok(Staged {
        dir,
        files,
        _folders: folders,
    })
}

/// The lock file in `natives`, open with no sharing, which Windows lets go of with this process.
pub(crate) fn staging_lock(natives: &Path, wait: Duration) -> Result<File, NativeError> {
    let until = Instant::now() + wait;
    loop {
        match File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(natives.join(STAGING_LOCK))
        {
            Err(error) if is_held(&error) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            lock => return lock.map_err(|_| NativeError::Load),
        }
    }
}

fn hold_verified(path: &Path, pin: &NativeFile) -> Result<File, NativeError> {
    let mut file = hold_file(path).map_err(untrusted)?;
    check_pin(&mut file, pin.bytes, pin.sha256, None).map_err(pin_error)?;
    Ok(file)
}

/// Copies `source` to the new file `path`, checking it against `pin` as it streams; a copy
/// that fails or doesn't match is removed.
fn copy_pin(source: &Path, path: &Path, pin: &NativeFile) -> Result<(), NativeError> {
    let mut from = open_locked(source).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => NativeError::Missing,
        _ => NativeError::Load,
    })?;
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(NativeError::Load),
    }
    let mut to = File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path)
        .map_err(|_| NativeError::Load)?;
    let copied = check_pin(&mut from, pin.bytes, pin.sha256, Some(&mut to))
        .map_err(pin_error)
        .and_then(|()| to.sync_all().map_err(|_| NativeError::Load));
    drop(to);
    if copied.is_err() {
        std::fs::remove_file(path).ok();
    }
    copied
}

fn pin_error(error: PinError) -> NativeError {
    match error {
        PinError::Mismatch => NativeError::Pin,
        PinError::Io => NativeError::Load,
    }
}

/// Refuses when a module named like one in [`NATIVE_CLOSURE`] is loaded from anywhere but its
/// expected place: the pins exactly at `natives`, everything else directly in `system`. Windows
/// binds an import to a loaded module of that name whatever folder it came from.
pub(crate) fn check_closure(
    loaded: &[PathBuf],
    system: &Path,
    natives: &Path,
) -> Result<(), NativeError> {
    for path in loaded {
        let Some(name) = path.file_name() else {
            continue;
        };
        let name = name.to_string_lossy().to_lowercase();
        if !NATIVE_CLOSURE.contains(&name.as_str()) {
            continue;
        }
        let expected = if name == SHERPA || name == ORT {
            same_path(path, &natives.join(&name))
        } else {
            path.parent().is_some_and(|dir| same_path(dir, system))
        };
        if !expected {
            return Err(NativeError::Conflict);
        }
    }
    Ok(())
}

/// Whether every module in `after` but not `before` is a pin at `natives` or a system module.
pub(crate) fn only_expected_added(
    before: &[PathBuf],
    after: &[PathBuf],
    system: &Path,
    natives: &Path,
) -> bool {
    let pins = [natives.join(SHERPA), natives.join(ORT)];
    after
        .iter()
        .filter(|path| !before.iter().any(|old| same_path(old, path)))
        .all(|path| {
            pins.iter().any(|pin| same_path(pin, path))
                || path.parent().is_some_and(|dir| same_path(dir, system))
        })
}

/// Windows paths compare without case.
fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

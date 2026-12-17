use std::ffi::CStr;
use std::fs::{self, File};
use std::io;
use std::mem::{ManuallyDrop, MaybeUninit};
use std::os::unix::{
    ffi::OsStrExt as _,
    fs::{OpenOptionsExt as _, PermissionsExt as _},
};
use std::path::{Path, PathBuf};

use kumochi_protocol::voice::NativeFile;
use kumochi_storage::{
    Seal, create_private_dir, create_private_file, hold_private_chain, keep_sealed, open_sealed,
    remove_private_tree, seal_and_publish,
};

use super::super::library::{Library, PinError, check_pin};
use super::{Fns, NativeError, telemetry, untrusted};

const ORT: NativeFile = NativeFile {
    name: "libonnxruntime.dylib",
    bytes: 28_775_120,
    sha256: "3567d114f7299d559993e536d605a6f46d7bc9d2542004accc80ee9bf5457f0b",
};
const SHERPA: NativeFile = NativeFile {
    name: "libsherpa-onnx-c-api.dylib",
    bytes: 4_133_440,
    sha256: "c22f53f3c16c077e0ce0f31eca4a6637c86bf842bed67769d6d5a99ebafab340",
};
const TEST: &str =
    "platform::sherpa::arm64_fixture::pinned_arm64_speech_abi_loads_from_a_private_stage";

struct Stage<'a> {
    anchor: &'a Path,
    dir: PathBuf,
    folders: Vec<File>,
}

impl<'a> Stage<'a> {
    fn new(parent: &'a Path) -> Result<Self, NativeError> {
        let anchor = parent.parent().ok_or(NativeError::Unsafe)?;
        hold_private_chain(anchor, parent).map_err(untrusted)?;
        let nonce = getrandom::u64().map_err(|_| NativeError::Load)?;
        let dir = parent.join(format!("speech-{nonce:016x}"));
        if !dir
            .symlink_metadata()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        {
            return Err(NativeError::Unsafe);
        }
        let folders = create_private_dir(anchor, &dir).map_err(untrusted)?;
        Ok(Self {
            anchor,
            dir,
            folders,
        })
    }

    fn copy(&self, source: &Path, pin: &NativeFile) -> Result<(PathBuf, File), NativeError> {
        let source = source.join(pin.name);
        if !source
            .symlink_metadata()
            .map_err(|_| NativeError::Missing)?
            .is_file()
        {
            return Err(NativeError::Pin);
        }
        let mut source = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(source)
            .map_err(|_| NativeError::Load)?;
        if !source.metadata().map_err(|_| NativeError::Load)?.is_file() {
            return Err(NativeError::Pin);
        }
        let path = self.dir.join(pin.name);
        let partial = self.dir.join(format!("{}.part", pin.name));
        let mut copy = create_private_file(self.anchor, &partial).map_err(untrusted)?;
        check_pin(&mut source, pin.bytes, pin.sha256, Some(&mut copy)).map_err(pin_error)?;
        seal_and_publish(
            self.anchor,
            copy,
            self.folders.last().expect("the stage folder is held"),
            &partial,
            &path,
            Seal::ReadExecute,
        )
        .map_err(|refusal| untrusted(refusal.why))?;
        let mut sealed = open_sealed(self.anchor, &path, Seal::ReadExecute).map_err(untrusted)?;
        check_pin(&mut sealed, pin.bytes, pin.sha256, None).map_err(pin_error)?;
        Ok((path, sealed))
    }
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        if let Err(error) = remove_private_tree(self.anchor, &self.dir) {
            assert!(
                std::thread::panicking(),
                "could not remove the private speech stage: {error:?}"
            );
            eprintln!("could not remove the private speech stage during unwinding: {error:?}");
        }
    }
}

fn pin_error(error: PinError) -> NativeError {
    match error {
        PinError::Mismatch => NativeError::Pin,
        PinError::Io => NativeError::Load,
    }
}

#[expect(
    clippy::as_conversions,
    reason = "dladdr takes the address of a function as a C pointer"
)]
fn assert_image(lib: &Library, symbol: &CStr, path: &Path) {
    let export = lib.export(symbol).expect("pinned export");
    let mut info = MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: the export belongs to a live dlopen handle and info is valid for one write.
    let found = unsafe { libc::dladdr((export as *const ()).cast(), info.as_mut_ptr()) };
    assert_ne!(found, 0, "the export must resolve to a mapped image");
    // SAFETY: successful dladdr initialized info.
    let info = unsafe { info.assume_init() };
    assert!(!info.dli_fname.is_null(), "the mapped image has a name");
    // SAFETY: dladdr returned a NUL-terminated path and the image stays loaded.
    let image = unsafe { CStr::from_ptr(info.dli_fname) };
    assert_eq!(
        image.to_bytes(),
        path.as_os_str().as_bytes(),
        "the export's mapped pathname matches the staged pathname"
    );
}

#[test]
fn a_nonprivate_stage_parent_refuses_without_creating_anything() {
    let scratch = crate::scratch::dir("speech-shared");
    let parent = scratch
        .canonicalize()
        .expect("physical temporary directory");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(Stage::new(&parent).map(drop), Err(NativeError::Unsafe));
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
}

#[test]
fn a_same_size_wrong_hash_is_not_published() {
    let scratch = crate::scratch::dir("speech-pin");
    let parent = scratch
        .canonicalize()
        .expect("physical temporary directory");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    let pin = NativeFile {
        name: "fixture.dylib",
        bytes: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    };
    fs::write(parent.join(pin.name), b"abd").unwrap();

    let stage = Stage::new(&parent).expect("fresh private stage");
    assert_eq!(stage.copy(&parent, &pin).map(drop), Err(NativeError::Pin));
    assert_eq!(
        stage
            .dir
            .join(pin.name)
            .symlink_metadata()
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    let path = stage.dir.clone();
    drop(stage);
    assert_eq!(
        path.symlink_metadata().unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
#[ignore = "needs the two pinned arm64 libs in $LIBS and a private APFS $PARENT; build with \
            cargo test --locked --offline -p kumochi-brain --lib --no-run, then run \
            env -i KUMOCHI_ARM64_SPEECH_LIBS=\"$LIBS\" STORAGE_ADMISSION_FIXTURE_PARENT=\"$PARENT\" \
            \"$TEST_BIN\" --exact platform::sherpa::arm64_fixture::pinned_arm64_speech_abi_loads_from_a_private_stage \
            --ignored --test-threads=1"]
fn pinned_arm64_speech_abi_loads_from_a_private_stage() {
    assert!(
        std::env::args_os()
            .skip(1)
            .eq(["--exact", TEST, "--ignored", "--test-threads=1"]),
        "run alone in a fresh test process"
    );
    assert!(
        !std::env::vars_os().any(|(key, _)| key.as_bytes().starts_with(b"DYLD_")),
        "run without dyld overrides"
    );
    let source = PathBuf::from(
        std::env::var_os("KUMOCHI_ARM64_SPEECH_LIBS").expect("extracted pinned libraries"),
    );
    let parent = PathBuf::from(
        std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT").expect("private APFS fixture parent"),
    );
    let stage = Stage::new(&parent).expect("fresh private stage");
    let (ort_path, ort_file) = stage.copy(&source, &ORT).expect("pinned ORT");
    let (sherpa_path, sherpa_file) = stage.copy(&source, &SHERPA).expect("pinned sherpa");
    keep_sealed(stage.anchor, &ort_file, &ort_path, Seal::ReadExecute)
        .expect("still the sealed ORT file");
    keep_sealed(stage.anchor, &sherpa_file, &sherpa_path, Seal::ReadExecute)
        .expect("still the sealed sherpa file");

    let ort = ManuallyDrop::new(Library::load(&ort_path).expect("load the private ORT copy"));
    assert_image(&ort, c"OrtGetApiBase", &ort_path);
    telemetry::disable(&ort).expect("pinned ORT C API 28 with telemetry disabled");
    let sherpa =
        ManuallyDrop::new(Library::load(&sherpa_path).expect("load the private sherpa copy"));
    assert_image(&sherpa, c"SherpaOnnxGetVersionStr", &sherpa_path);
    Fns::resolve(&sherpa)
        .and_then(|fns| fns.check_release())
        .expect("the shared pinned speech ABI");
}

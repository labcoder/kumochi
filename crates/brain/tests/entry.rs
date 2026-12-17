//! The unsupported executable modes must refuse before reaching app data.
#![cfg(not(windows))]

#[path = "../../../tests/support/scratch.rs"]
#[expect(
    clippy::print_stderr,
    reason = "the shared fixture reports cleanup failures during unwind"
)]
mod scratch;

use std::process::Command;

use kumochi_brain::{MCP_BRIDGE, PARENT_BOUND, SCREEN_WORKER, SPEECH_WORKER, VOICE_WORKER};
use kumochi_protocol::constants::{
    CATALOG_PROVENANCE_ARG, DRAW_CHECK_ARG, IMAGE_CHECK_ARG, IMAGE_DIAGNOSTIC_ARG, MARKS_CHECK_ARG,
    VOICE_FETCH_CHECK_ARG,
};

const DIRECT_LOGGING_CHILD: &str = "KUMOCHI_TEST_DIRECT_LOGGING_CHILD";
const DIRECT_LOGGING_CHECKS_RAN: i32 = 77;

#[test]
#[ignore = "subprocess fixture with a private HOME"]
fn direct_logging_child_fixture() {
    use kumochi_brain::logging::{LoggingError, init};

    if std::env::var_os(DIRECT_LOGGING_CHILD).as_deref() != Some(std::ffi::OsStr::new("1")) {
        return;
    }
    let home = std::env::current_dir().unwrap().join("home");
    assert_eq!(std::env::var_os("HOME").as_deref(), Some(home.as_os_str()));
    assert!(!home.exists());
    let error = init("refused-entry").expect_err("native logging should refuse");
    assert!(matches!(
        &error,
        LoggingError::NativeRuntime(source) if source.kind() == std::io::ErrorKind::Unsupported
    ));
    assert_eq!(
        error.to_string(),
        "native file logging is unavailable on this platform"
    );
    std::process::exit(DIRECT_LOGGING_CHECKS_RAN);
}

#[test]
fn direct_logging_refuses_before_creating_an_appender() {
    let scratch = scratch::dir("direct-logging");
    let root = scratch.canonicalize().unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "this non-Windows test execs itself with a private HOME"
    )]
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "direct_logging_child_fixture"])
        .env_clear()
        .env(DIRECT_LOGGING_CHILD, "1")
        .env("HOME", root.join("home"))
        .current_dir(&root)
        .spawn()
        .expect("start the direct logging fixture");
    let status = wait_for_fixture(&mut child, std::time::Duration::from_secs(10));
    assert_eq!(
        root.read_dir().unwrap().count(),
        0,
        "child wrote to its scratch"
    );
    assert_eq!(
        status.code(),
        Some(DIRECT_LOGGING_CHECKS_RAN),
        "child did not prove refusal"
    );
}

fn wait_for_fixture(
    child: &mut std::process::Child,
    budget: std::time::Duration,
) -> std::process::ExitStatus {
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + budget;
    loop {
        if let Some(status) = child.try_wait().expect("check the fixture child") {
            return status;
        }
        if Instant::now() >= deadline {
            let stopped = child.kill().is_ok()
                || child.try_wait().expect("check the fixture child").is_some();
            assert!(stopped, "could not stop the fixture");
            let reap_by = Instant::now() + Duration::from_secs(2);
            while child.try_wait().expect("reap the fixture child").is_none() {
                assert!(Instant::now() < reap_by, "fixture did not exit");
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("fixture exceeded its deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn native_executable_modes_refuse_without_touching_app_data() {
    use kumochi_protocol::constants::ProductIdentity;

    // Only the macOS Dev build is admitted, and it gets as far as its missing descriptors 3 and
    // 4, and no further; Gate, Release and every other build are unsupported.
    let bare = if std::env::consts::OS == "macos" && ProductIdentity::ACTIVE == ProductIdentity::DEV
    {
        76
    } else {
        69
    };
    let dir = scratch::dir("unsupported-entry");
    let (speech, extra) =
        if cfg!(speech_leaf_fixture) && ProductIdentity::ACTIVE == ProductIdentity::DEV {
            (76, 64)
        } else {
            (69, 69)
        };
    for (args, code) in [
        (&[][..], 69),
        (&[MCP_BRIDGE, "0123456789abcdef0123456789abcdef"], 69),
        (&[SCREEN_WORKER], 69),
        (&[SPEECH_WORKER], speech),
        (&[SPEECH_WORKER, "extra"], extra),
        (&[VOICE_WORKER], 69),
        #[cfg(speech_leaf_fixture)]
        (&[kumochi_brain::platform::speech_fixture::CHECK_ARG], 64),
        #[cfg(speech_leaf_fixture)]
        (
            &[
                kumochi_brain::platform::speech_fixture::CHECK_ARG,
                "relative",
            ],
            bare,
        ),
        (&[IMAGE_DIAGNOSTIC_ARG], 69),
        (&[IMAGE_CHECK_ARG], 69),
        (&[MARKS_CHECK_ARG], 69),
        (&[DRAW_CHECK_ARG], 69),
        (&[CATALOG_PROVENANCE_ARG], 69),
        (&[VOICE_FETCH_CHECK_ARG], 69),
        (&[PARENT_BOUND], bare),
        (&[PARENT_BOUND, ""], 64),
        (&[PARENT_BOUND, SCREEN_WORKER], 64),
    ] {
        #[expect(
            clippy::disallowed_methods,
            reason = "this non-Windows test checks the real executable without inheritable Windows handles"
        )]
        let child = Command::new(env!("CARGO_BIN_EXE_kumochid"))
            .args(args)
            .env_clear()
            .env("HOME", dir.join("home"))
            .env("LOCALAPPDATA", dir.join("local"))
            .env("APPDATA", dir.join("roaming"))
            .current_dir(dir.path())
            .output()
            .expect("run the test build of the brain");
        assert_eq!(child.status.code(), Some(code), "{args:?}");
        assert!(child.stdout.is_empty(), "{args:?}");
        assert!(child.stderr.is_empty(), "{args:?}");
        assert_eq!(
            dir.read_dir().expect("scratch directory").count(),
            0,
            "{args:?}"
        );
    }
}

#[cfg(all(speech_leaf_fixture, feature = "test-support"))]
#[test]
fn speech_fixture_refuses_the_real_leaf_under_a_foreign_parent() {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    let scratch = scratch::dir("speech-fixture-refusal");
    std::fs::set_permissions(scratch.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    kumochi_brain::platform::speech_fixture::check_foreign_parent(
        Path::new(env!("CARGO_BIN_EXE_kumochid")),
        &scratch.canonicalize().unwrap(),
    )
    .expect("the leaf challenged, received its grant, refused with no ACK or framing, and reaped with 76");
}

#[cfg(speech_leaf_fixture)]
#[test]
#[ignore = "requires a separately authorized signed Dev fixture and private APFS scratch: see docs/development/mac-dev-bundle.md"]
fn speech_fixture_signed_nested_brain_round_trip() {
    use std::path::{Path, PathBuf};
    use std::process::Stdio;

    use kumochi_brain::platform::speech_fixture::CHECK_ARG;
    use kumochi_protocol::constants::BRAIN_EXE;

    let brain =
        PathBuf::from(std::env::var_os("SIGNED_SPEECH_FIXTURE_BRAIN").expect("nested brain"));
    let scratch =
        PathBuf::from(std::env::var_os("SIGNED_SPEECH_FIXTURE_SCRATCH").expect("private scratch"));
    assert!(brain.is_absolute());
    assert_eq!(
        brain.file_name().and_then(|name| name.to_str()),
        Some(BRAIN_EXE)
    );
    let contents = brain
        .parent()
        .and_then(Path::parent)
        .expect("brain Contents");
    assert!(brain.parent().unwrap().ends_with("Contents/MacOS"));
    assert_eq!(
        contents
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|name| name.to_str()),
        Some("Helpers")
    );
    #[expect(
        clippy::disallowed_methods,
        reason = "runs only the commissioned headless signed fixture"
    )]
    let mut child = Command::new(brain)
        .arg(CHECK_ARG)
        .arg(&scratch)
        .current_dir(&scratch)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the signed fixture");
    assert_eq!(
        wait_for_fixture(&mut child, std::time::Duration::from_secs(15)).code(),
        Some(0)
    );
    let output = child
        .wait_with_output()
        .expect("read the fixture's receipt");
    assert_eq!(output.stderr.len(), 0, "fixture wrote to stderr");
    let receipt = std::str::from_utf8(&output.stdout).expect("fixture receipt");
    let micros: u128 = receipt
        .strip_prefix("Unloaded; reaped; start-to-admitted-us=")
        .and_then(|receipt| receipt.strip_suffix('\n'))
        .expect("typed unload and confirmed reap")
        .parse()
        .expect("admission interval in microseconds");
    assert!(micros > 0);
    print!("{receipt}");
}

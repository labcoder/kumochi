//! The unsupported executable modes must refuse before reaching app data.
#![cfg(not(windows))]

#[cfg(speech_leaf_fixture)]
#[path = "../../../tests/support/mac_group.rs"]
mod mac_group;
#[cfg(target_os = "macos")]
#[path = "entry/platform.rs"]
mod platform;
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
    UPDATE_INSTALL_ARG, UPDATE_INSTALL_NOW, VOICE_FETCH_CHECK_ARG,
};

const DIRECT_LOGGING_CHILD: &str = "KUMOCHI_TEST_DIRECT_LOGGING_CHILD";
const DIRECT_LOGGING_CHECKS_RAN: i32 = 77;

#[cfg(target_os = "macos")]
#[test]
fn the_shipping_purge_requires_a_held_store_not_a_scratch_path() {
    use kumochi_brain::platform::{STORE_SWAP, free_space, replace_file};
    use std::io::ErrorKind;

    let root = scratch::dir("unbound-purge");
    let db = root.join("history.db");
    let clean = root.join("history.db.purge-clean");
    std::fs::write(&db, b"original").unwrap();
    std::fs::write(&clean, b"candidate").unwrap();
    let space = free_space(&root).unwrap_err().kind();
    let publication = replace_file(&clean, &db).unwrap_err().kind();
    assert_eq!(
        (STORE_SWAP, space, publication),
        (
            true,
            ErrorKind::PermissionDenied,
            ErrorKind::PermissionDenied
        )
    );
    assert_eq!(std::fs::read(db).unwrap(), b"original");
}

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

#[cfg(target_os = "macos")]
#[test]
fn the_real_guard_refuses_a_foreign_parent_before_readiness() {
    use std::io::Read as _;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::process::Stdio;
    use std::time::Duration;

    let dir = scratch::dir("foreign-guard");
    let (mut control, socket) = UnixStream::pair().unwrap();
    control.set_nonblocking(true).unwrap();
    socket.set_nonblocking(true).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_kumochid"));
    command
        .arg("--claude-guard")
        .env_clear()
        .current_dir(dir.path())
        .stdin(OwnedFd::from(socket))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    platform::guard_handles(&mut command);
    #[expect(clippy::disallowed_methods, reason = "starts only this build's guard")]
    let mut child = command.spawn().unwrap();
    drop(command);
    let limit = Duration::from_secs(10);
    assert_eq!(wait_for_fixture(&mut child, limit).code(), Some(69));
    let output = child.wait_with_output().unwrap();
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    assert_eq!(control.read(&mut [0]).unwrap(), 0);
    assert_eq!(dir.read_dir().unwrap().count(), 0);
}

#[test]
fn native_executable_modes_refuse_without_touching_app_data() {
    use kumochi_brain::platform::{SpeechMode, speech_mode};
    use kumochi_protocol::constants::ProductIdentity;

    // Only a macOS Dev or Release build is admitted, and it gets as far as its missing descriptors
    // 3 and 4, or a screen leaf's missing 3, and no further; Gate and every other build are
    // unsupported.
    let bare =
        if std::env::consts::OS == "macos" && ProductIdentity::ACTIVE != ProductIdentity::GATE {
            76
        } else {
            69
        };
    let dir = scratch::dir("unsupported-entry");
    let leaf = cfg!(speech_leaf_fixture) || speech_mode() != SpeechMode::Off;
    let speech = if leaf { bare } else { 69 };
    let extra = if leaf { 64 } else { 69 };
    for (args, code) in [
        (&[][..], 69),
        (&[MCP_BRIDGE, "0123456789abcdef0123456789abcdef"], 69),
        (&["--claude-guard"], 69),
        (&["--claude-guard", "extra"], 64),
        (&[SCREEN_WORKER], bare),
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
                "--decode",
            ],
            if cfg!(feature = "speech-leaf-libraries") {
                bare
            } else {
                64
            },
        ),
        #[cfg(speech_leaf_fixture)]
        (
            &[
                kumochi_brain::platform::speech_fixture::CHECK_ARG,
                "relative",
                "--decode",
                "another",
            ],
            64,
        ),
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
        // The install's one-shot serves no shell, so it runs where no brain runs detached too:
        // the Mac's shell asks it. A copy without an update source installs nothing.
        (&[UPDATE_INSTALL_ARG], 0),
        (&[UPDATE_INSTALL_ARG, UPDATE_INSTALL_NOW], 0),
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

    use kumochi_protocol::constants::ProductIdentity;

    // macOS checks a new executable the first time it runs, and that can outlast the leaf's
    // admission deadline. A shipped leaf runs its brain's own image, which has passed.
    let brain = Path::new(env!("CARGO_BIN_EXE_kumochid"));
    #[expect(
        clippy::disallowed_methods,
        reason = "this Mac test starts one child and waits for it"
    )]
    let first = Command::new(brain).env_clear().output().expect("run it");
    assert_eq!(first.status.code(), Some(69));

    let scratch = scratch::dir("speech-fixture-refusal");
    std::fs::set_permissions(scratch.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let checked = kumochi_brain::platform::speech_fixture::check_foreign_parent(
        brain,
        &scratch.canonicalize().unwrap(),
    );
    if ProductIdentity::ACTIVE == ProductIdentity::DEV {
        checked.expect("the leaf challenged, received its grant, refused with no ACK or framing, and reaped with 76");
    } else {
        assert_eq!(
            checked.expect_err("the fixture requires Dev").kind(),
            std::io::ErrorKind::Unsupported,
        );
    }
}

#[cfg(speech_leaf_fixture)]
use kumochi_brain::platform::speech_fixture::Check;

#[cfg(speech_leaf_fixture)]
#[test]
#[ignore = "requires authorization, a pinned signed nested Dev helper and fresh private APFS scratch; use the matching speech-leaf-fixture or speech-leaf-libraries command with the hash check in docs/development/mac-dev-bundle.md (Speech libraries and the speech leaf check)"]
fn speech_fixture_signed_nested_brain_round_trip() {
    println!("{}", signed_round_trip(Check::Unload));
}

#[cfg(all(speech_leaf_fixture, feature = "speech-leaf-libraries"))]
#[test]
#[ignore = "requires authorization, pinned signed Dev pair and sealed Parakeet in private scratch; run the signed model loop in docs/development/mac-dev-bundle.md"]
fn speech_fixture_signed_model_round_trip() {
    println!("{}", signed_round_trip(Check::Decode));
}

#[cfg(speech_leaf_fixture)]
fn signed_round_trip(check: Check) -> String {
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use kumochi_brain::platform::speech_fixture::{CHECK_ARG, DECODE_ARG};
    use kumochi_protocol::constants::BRAIN_HELPER;

    let brain =
        PathBuf::from(std::env::var_os("SIGNED_SPEECH_FIXTURE_BRAIN").expect("nested brain"));
    let scratch =
        PathBuf::from(std::env::var_os("SIGNED_SPEECH_FIXTURE_SCRATCH").expect("private scratch"));
    assert!(
        brain.is_absolute(),
        "absolute path to the approved executable"
    );
    assert!(
        brain.ends_with(PathBuf::from("Contents").join(BRAIN_HELPER)),
        "expected nested helper"
    );
    let mut command = Command::new(brain);
    command
        .arg(CHECK_ARG)
        .arg(&scratch)
        .current_dir(&scratch)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let receipt = check.receipt();
    let seconds = if check == Check::Decode {
        command.arg(DECODE_ARG);
        90
    } else {
        15
    };
    let by = Instant::now() + Duration::from_secs(seconds);
    let (mut group, stdout, stderr) =
        mac_group::Group::spawn(&mut command).expect("start the signed fixture");
    let micros = group
        .finish(by, || {
            signed_receipt(
                stdout.expect("stdout"),
                stderr.expect("stderr"),
                receipt,
                by,
            )
        })
        .expect("timely fixture receipt and owned-group cleanup");
    format!("{receipt}{micros}")
}

#[cfg(speech_leaf_fixture)]
#[test]
fn speech_fixture_deadline_stops_and_reaps_the_live_driver() {
    use std::time::Instant;

    use rustix::io::Errno;
    use rustix::process::{WaitId, WaitIdOptions, waitid};

    let (mut group, _, _) = mac_group::Group::spawn(Command::new("/bin/sleep").arg("30"))
        .expect("unsigned driver stand-in");
    let id = group.id();
    let deadline = group
        .finish(Instant::now(), || Ok(()))
        .expect_err("the deadline has already passed");
    assert_eq!(deadline.kind(), std::io::ErrorKind::TimedOut);
    assert!(
        matches!(
            waitid(
                WaitId::Pid(id),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG
            ),
            Err(Errno::CHILD)
        ),
        "the test's own leader has been reaped"
    );
}

#[cfg(speech_leaf_fixture)]
#[test]
fn speech_fixture_accepts_a_timely_zero_only_with_its_receipt() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let empty = "printf 'Unloaded; reaped; start-to-admitted-us=42\\n'";
    let sealed = "printf 'Loaded; Unloaded; reaped; start-to-admitted-us=42\\n'";
    let (right, wrong) = if cfg!(feature = "speech-leaf-libraries") {
        (sealed, empty)
    } else {
        (empty, sealed)
    };
    let decoded = "printf 'Decoded; Unloaded; reloaded; reaped; start-to-admitted-us=42\\n'";
    let refused = Err(std::io::ErrorKind::InvalidData);
    for (check, script, expected) in [
        (Check::Unload, right, Ok(42)),
        (Check::Unload, wrong, refused),
        (Check::Decode, decoded, Ok(42)),
        (Check::Decode, right, refused),
        (Check::Unload, decoded, refused),
        (
            Check::Unload,
            "printf 'Authenticated; Unloaded; reaped; start-to-admitted-us=42\\n'",
            refused,
        ),
        (Check::Unload, "exit 0", refused),
    ] {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut group, stdout, stderr) = mac_group::Group::spawn(&mut command).unwrap();
        let by = Instant::now() + Duration::from_secs(5);
        let micros = group.finish(by, || {
            signed_receipt(stdout.unwrap(), stderr.unwrap(), check.receipt(), by)
        });
        assert_eq!(micros.map_err(|error| error.kind()), expected);
    }
}

#[cfg(speech_leaf_fixture)]
fn signed_receipt(
    stdout: std::process::ChildStdout,
    stderr: std::process::ChildStderr,
    prefix: &str,
    by: std::time::Instant,
) -> std::io::Result<u128> {
    use std::io::ErrorKind::InvalidData;

    if !receipt_bytes(stderr, by)?.is_empty() {
        return Err(InvalidData.into());
    }
    let output = receipt_bytes(stdout, by)?;
    std::str::from_utf8(&output)
        .ok()
        .and_then(|receipt| receipt.strip_prefix(prefix))
        .and_then(|receipt| receipt.strip_suffix('\n'))
        .and_then(|number| number.parse().ok())
        .filter(|number| *number > 0)
        .ok_or_else(|| InvalidData.into())
}

#[cfg(speech_leaf_fixture)]
#[test]
fn speech_fixture_a_receipt_without_eof_expires_instead_of_accepting_partial_output() {
    use std::io::Write as _;
    let (read, mut write) = std::io::pipe().unwrap();
    write.write_all(b"partial").unwrap();
    let by = std::time::Instant::now() + std::time::Duration::from_millis(50);
    let result = receipt_bytes(read, by);
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
}

#[cfg(speech_leaf_fixture)]
fn receipt_bytes(
    pipe: impl std::io::Read + std::os::fd::AsFd,
    by: std::time::Instant,
) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;

    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

    const CAP: u64 = 128;
    let flags = fcntl_getfl(&pipe)?;
    fcntl_setfl(&pipe, flags | OFlags::NONBLOCK)?;
    let mut bytes = Vec::new();
    let mut pipe = pipe.take(CAP);
    mac_group::before(by, || match pipe.read_to_end(&mut bytes) {
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
        result => result.map(Some),
    })?;
    if pipe.limit() == 0 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

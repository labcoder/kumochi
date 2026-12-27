use std::{fs, io};

use super::{BUILD_ID, ControlToShell, LinkError, Pipe, frame, welcome};

#[cfg(target_os = "macos")]
#[test]
fn only_reaped_recovery_codes_name_a_remedy_and_first_touch_wins() {
    use super::Refusal;
    use crate::instance::FirstTouchError;
    use crate::platform::child::{Exit, Settled};

    for (code, expected) in [(79, Refusal::StoreRetired), (80, Refusal::EraseOwed)] {
        let settled = Settled::Reaped(Exit::Code(code));
        assert_eq!(
            LinkError::Tuning.after_settlement(settled).refusal(),
            expected
        );
        let first = LinkError::FirstTouch(FirstTouchError::Busy);
        assert_eq!(
            first.after_settlement(settled).refusal(),
            Refusal::FirstTouch(FirstTouchError::Busy)
        );
    }
    for settled in [
        Settled::Reaped(Exit::Code(70)),
        Settled::Reaped(Exit::Code(76)),
        Settled::Reaped(Exit::Signal(79)),
        Settled::Unsettled,
        Settled::Lost,
    ] {
        assert_eq!(
            LinkError::Tuning.after_settlement(settled).refusal(),
            Refusal::Connect
        );
    }
}

#[test]
fn every_route_reads_a_brain_exit_code_the_same_way() {
    use super::{LinkState, Refusal};

    for (code, kind, refusal, state) in [
        (75, "profile_busy", Refusal::BrainBusy, LinkState::Busy),
        (77, "store_full", Refusal::Connect, LinkState::StoreFull),
        (
            78,
            "folder_untrusted",
            Refusal::FolderUntrusted,
            LinkState::Failed,
        ),
        (
            79,
            "store_retired",
            Refusal::StoreRetired,
            LinkState::Failed,
        ),
        (80, "erase_owed", Refusal::EraseOwed, LinkState::Failed),
    ] {
        let error = LinkError::exited(code).unwrap();
        assert_eq!(error.diagnostic(), (kind, None), "{code}");
        assert_eq!(error.refusal(), refusal, "{code}");
        assert_eq!(error.state(), state, "{code}");
    }
    for code in [-1, 0, 1, 69, 70, 76, 81, 101, 75 + 256] {
        assert!(LinkError::exited(code).is_none(), "{code}");
    }
}

#[test]
fn build_mismatch_log_does_not_include_the_peer_build() {
    const SENTINEL: &str = "d0-peer-build-sentinel";
    let dir = crate::scratch::dir("build-mismatch-log");
    let frame = frame::encode(
        &ControlToShell::BuildMismatch {
            brain_build: SENTINEL.to_owned(),
        },
        Pipe::Control,
    )
    .unwrap();
    let subscriber =
        crate::logging::file_subscriber(&dir, kumochi_protocol::constants::SHELL_LOG).unwrap();
    let result = tracing::subscriber::with_default(subscriber, || welcome(&mut frame.as_slice()));
    assert!(matches!(result, Err(LinkError::BuildMismatch)));

    let log: String = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(!log.contains(SENTINEL), "the peer's build reached the log");
    assert!(!log.contains(&format!("{:?}", SENTINEL.as_bytes())));
    assert!(log.lines().any(|line| {
        line.contains("WARN")
            && line.contains(concat!(env!("CARGO_CRATE_NAME"), "::link:"))
            && line.ends_with(&format!(
                "brain from another build shell_build={BUILD_ID:?}"
            ))
    }));
}

#[cfg(all(not(target_os = "macos"), debug_assertions))]
#[test]
fn a_startup_exit_is_logged_once_even_if_the_handshake_retries() {
    use std::time::{Duration, Instant};

    let dir = crate::scratch::dir("startup-exit");
    let subscriber =
        crate::logging::file_subscriber(&dir, kumochi_protocol::constants::SHELL_LOG).unwrap();
    let mut outcomes = [
        LinkError::NoBrain,
        LinkError::NoBrain,
        LinkError::NoBrain,
        LinkError::BuildMismatch,
        LinkError::NoBrain,
        LinkError::NoBrain,
        LinkError::NotOurBrain,
    ]
    .into_iter();
    let mut exits = [0xc000_0005_u32.cast_signed(), 75].into_iter();
    let result = tracing::subscriber::with_default(subscriber, || {
        super::detached::connect_with(
            Instant::now() + Duration::from_secs(5),
            || false,
            |_| panic!("not quitting"),
            |_| Err(outcomes.next().unwrap()),
            || {
                let code = exits.next().unwrap();
                Ok(move || Some(code))
            },
        )
    });
    assert!(matches!(result, Err(LinkError::Busy)));
    let log: String = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(
        log.matches("brain exited during startup code=0xc0000005")
            .count(),
        1
    );
    assert!(log.contains("brain exited during startup code=0x0000004b"));
}

#[cfg(all(not(target_os = "macos"), debug_assertions))]
#[test]
fn retry_log_keeps_frame_io_kind_without_error_text() {
    use std::time::{Duration, Instant};

    use super::FrameError;
    use super::detached::connect_with;

    check_connect_log("retrying", "frame_io", "DEBUG", |foreign, native| {
        let mut outcomes = [
            LinkError::Frame(FrameError::Io(foreign)),
            LinkError::Frame(FrameError::Io(native)),
            LinkError::NotOurBrain,
        ]
        .into_iter();
        let result = connect_with(
            Instant::now() + Duration::from_secs(5),
            || false,
            |_| panic!("not quitting"),
            |_| Err(outcomes.next().expect("retry should stop at refusal")),
            || -> io::Result<fn() -> Option<i32>> { panic!("no launch needed") },
        );
        assert!(matches!(result, Err(LinkError::NotOurBrain)));
    });
}

#[test]
fn final_connect_log_keeps_io_kind_without_error_text() {
    check_connect_log("can't reach the brain", "io", "ERROR", |foreign, native| {
        LinkError::Io(foreign).log_unreachable();
        LinkError::Io(native).log_unreachable();
    });
}

fn check_connect_log(
    message: &str,
    kind: &str,
    level: &str,
    emit: impl FnOnce(io::Error, io::Error),
) {
    const SENTINEL: &str = "private-connection-error";
    let bytes = format!("{:?}", SENTINEL.as_bytes());
    let dir = crate::scratch::dir("connect-error-log");
    let subscriber =
        crate::logging::file_subscriber(&dir, kumochi_protocol::constants::SHELL_LOG).unwrap();
    tracing::subscriber::with_default(subscriber, || {
        emit(
            io::Error::other(format!("{SENTINEL} {bytes}")),
            io::Error::from_raw_os_error(5),
        );
    });

    let log: String = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(
        !log.contains(SENTINEL),
        "{message} logged private error text"
    );
    assert!(
        !log.contains(&bytes),
        "{message} logged private error bytes"
    );
    let diagnostic = format!("{message} kind={kind:?}");
    for suffix in [&diagnostic, &format!("{diagnostic} os_code=5")] {
        assert!(
            log.lines().any(|line| {
                line.contains(level)
                    && line.contains(concat!(env!("CARGO_CRATE_NAME"), "::link:"))
                    && line.ends_with(suffix)
            }),
            "missing {level} diagnostic: {suffix}"
        );
    }
}

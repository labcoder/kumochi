use std::thread;

use super::detached::{connect_with, handshake_or_probe, open};
use super::gate::gate_server;
use super::*;

#[test]
fn only_the_checked_control_connector_admits_a_same_logon_key() {
    use super::detached::{Server, open_for};
    use crate::platform::key_sealer::KeySealer;
    let pid = std::process::id();
    let name = format!(
        r"\\.\pipe\{}-test-key-control-{pid}",
        kumochi_protocol::constants::OBJECT_PREFIX
    );
    let brain = std::env::current_exe().unwrap();
    for (server, expected) in [
        (Server::Ordinary, false),
        (Server::Gate(pid), false),
        (
            Server::Control,
            kumochi_protocol::constants::VERIFIED_KEY_ENTRY,
        ),
    ] {
        let _server = crate::platform::windows::pipe::test_server(&name).unwrap();
        let client = open_for(&name, &brain, None, server).unwrap();
        assert_eq!(
            KeySealer::admitted(&std::sync::Arc::new(client)).is_some(),
            expected
        );
    }
}

#[test]
fn scoped_gate_rejects_a_different_server_even_with_the_right_image() {
    let pid = std::process::id();
    for (_server, client) in probe_legs("scoped-gate") {
        assert_eq!(
            client.server_image().unwrap(),
            std::env::current_exe().unwrap()
        );
        assert!(matches!(gate_server(&client, pid), Ok(())));
        assert!(matches!(
            gate_server(&client, pid.wrapping_add(1)),
            Err(LinkError::NotOurBrain)
        ));
    }
}

#[test]
fn a_missing_pipe_only_launches_again_after_a_build_mismatch() {
    let name = format!(
        r"\\.\pipe\{}-test-connect-{}",
        kumochi_protocol::constants::OBJECT_PREFIX,
        std::process::id()
    );
    let brain = std::env::current_exe().unwrap();

    let server = crate::platform::windows::pipe::test_server(&name).unwrap();
    assert!(!PipeClient::missing(&name));
    let client = PipeClient::open(&name).expect("checking for a cold start didn't take the pipe");
    assert!(!PipeClient::missing(&name), "a busy pipe still exists");
    assert!(matches!(
        open(&name, &brain, None),
        Err(LinkError::PipeBusy)
    ));
    drop((client, server));
    assert!(PipeClient::missing(&name));
    assert!(matches!(open(&name, &brain, None), Err(LinkError::NoBrain)));

    let launches = std::cell::Cell::new(0);
    let mut outcomes = [
        (0, LinkError::PipeBusy),
        (0, LinkError::NoBrain),
        (1, LinkError::NoBrain),
        (1, LinkError::BuildMismatch),
        (1, LinkError::NoBrain),
        (2, LinkError::NotOurBrain),
    ]
    .into_iter();
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = connect_with(
        deadline,
        || false,
        |_| panic!("not quitting"),
        |attempt| {
            assert_eq!(attempt, Some(deadline));
            let (expected_count, error) = outcomes.next().expect("unexpected retry after refusal");
            assert_eq!(launches.get(), expected_count);
            Err(error)
        },
        || {
            launches.set(launches.get() + 1);
            Ok(|| None)
        },
    );
    assert!(matches!(result, Err(LinkError::NotOurBrain)));
    assert_eq!(launches.get(), 2);
    assert!(outcomes.next().is_none());
}

#[test]
fn dropping_the_window_during_a_cold_launch_stops_before_another_open() {
    let mut outcomes = [LinkError::NoBrain, LinkError::Quitting].into_iter();
    let result = connect_with(
        Instant::now() + Duration::from_secs(5),
        || false,
        |_| panic!("not quitting"),
        |_| Err(outcomes.next().expect("no retry after window loss")),
        || Ok(|| panic!("no exit poll after window loss")),
    );
    assert!(matches!(result, Err(LinkError::Quitting)));
}

/// A power cut between an install's two renames leaves a new shell beside an old brain. Two
/// brains this shell started itself, one after the other, each say they are another build:
/// the attempt ends there with its own reason, not at the deadline as a failure Retry could
/// mend. One such answer alone is an older brain still leaving, and the next start connects.
#[test]
fn a_second_started_brain_of_another_build_ends_the_attempt_as_a_mixed_pair() {
    let launches = std::cell::Cell::new(0);
    let mut outcomes = [
        (0, LinkError::BuildMismatch),
        (0, LinkError::NoBrain),
        (1, LinkError::BuildMismatch),
        (1, LinkError::NoBrain),
        (2, LinkError::BuildMismatch),
    ]
    .into_iter();
    let started = Instant::now();
    let result = connect_with(
        started + Duration::from_secs(30),
        || false,
        |_| panic!("not quitting"),
        |_| {
            let (count, error) = outcomes.next().expect("no attempt after the second");
            assert_eq!(launches.get(), count);
            Err(error)
        },
        || {
            launches.set(launches.get() + 1);
            Ok(|| None)
        },
    );
    assert!(matches!(result, Err(LinkError::MixedPair)));
    assert_eq!(
        result.err().map(|error| error.refusal()),
        Some(Refusal::MixedPair)
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "not the deadline"
    );
}

fn probe_legs(name: &str) -> [(PipeClient, PipeClient); 2] {
    ["first", "probe"].map(|leg| {
        let name = format!(
            r"\\.\pipe\{}-test-probe-{name}-{}-{leg}",
            kumochi_protocol::constants::OBJECT_PREFIX,
            std::process::id()
        );
        let (server, client) = super::super::test_pair(&name).expect("a fresh test pipe pair");
        server.set_timeout(Some(HANDSHAKE_TIMEOUT));
        client.set_timeout(Some(HANDSHAKE_TIMEOUT));
        (server, client)
    })
}

fn hello() -> Hello {
    Hello {
        build_id: BUILD_ID.to_owned(),
        capability: kumochi_protocol::message::Capability::new(
            [0xa7; kumochi_protocol::message::CAPABILITY_LEN],
        ),
    }
}

fn probed(
    first: PipeClient,
    audio: AudioSession,
    reopen: impl FnOnce() -> Result<PipeClient, LinkError>,
) -> LinkError {
    handshake_or_probe(
        first,
        hello(),
        audio,
        None,
        Some(Instant::now() + HANDSHAKE_TIMEOUT),
        DrawingText::default(),
        || panic!("the probe never opens a data leg"),
        reopen,
    )
    .expect_err("no brain here completes a handshake")
}

#[test]
fn a_brain_that_cannot_read_the_queued_hello_is_asked_for_its_build() {
    let [(first_server, first), (probe_server, probe)] = probe_legs("older");
    let older = thread::spawn(move || {
        let greeting = frame::read::<ControlToBrain>(&mut &first_server, Pipe::Control).unwrap();
        assert_eq!(greeting, Some(ControlToBrain::QueuedHello(hello())));
        drop(first_server);
        let probe = frame::read::<ControlToBrain>(&mut &probe_server, Pipe::Control).unwrap();
        assert_eq!(probe, Some(ControlToBrain::Hello(hello())));
        let reply = ControlToShell::BuildMismatch {
            brain_build: "older".to_owned(),
        };
        frame::write(&mut &probe_server, &reply, Pipe::Control).unwrap();
        probe_server
    });
    let result = probed(first, AudioSession::QueuedRequired, move || Ok(probe));
    assert!(matches!(result, LinkError::BuildMismatch));
    drop(older.join().unwrap());
}

#[test]
fn a_probe_welcomed_by_a_matching_brain_stays_a_refusal() {
    let [(first_server, first), (probe_server, probe)] = probe_legs("matching");
    let brain = thread::spawn(move || {
        let greeting = frame::read::<ControlToBrain>(&mut &first_server, Pipe::Control).unwrap();
        assert_eq!(greeting, Some(ControlToBrain::QueuedHello(hello())));
        drop(first_server);
        let probe = frame::read::<ControlToBrain>(&mut &probe_server, Pipe::Control).unwrap();
        assert_eq!(probe, Some(ControlToBrain::Hello(hello())));
        let welcome = ControlToShell::Welcome {
            incarnation: kumochi_protocol::message::Incarnation(1),
            issue_epoch: 1,
        };
        frame::write(&mut &probe_server, &welcome, Pipe::Control).unwrap();
        probe_server
    });
    let result = probed(first, AudioSession::QueuedRequired, move || Ok(probe));
    assert!(matches!(result, LinkError::Rejected));
    drop(brain.join().unwrap());
}

#[test]
fn an_unanswered_legacy_hello_is_not_probed() {
    let [(first_server, first), _] = probe_legs("legacy");
    let brain = thread::spawn(move || {
        let greeting = frame::read::<ControlToBrain>(&mut &first_server, Pipe::Control).unwrap();
        assert_eq!(greeting, Some(ControlToBrain::Hello(hello())));
    });
    let result = probed(first, AudioSession::Legacy, || {
        panic!("only a queued greeting is probed")
    });
    assert!(matches!(result, LinkError::Rejected));
    brain.join().unwrap();
}

#[test]
fn a_launched_brain_that_exits_busy_ends_the_attempt() {
    use kumochi_protocol::constants::BRAIN_EXIT_BUSY;

    let polls = &std::cell::Cell::new(0);
    let mut outcomes = std::iter::repeat_with(|| LinkError::NoBrain).take(3);
    let result = connect_with(
        Instant::now() + Duration::from_secs(5),
        || false,
        |_| panic!("not quitting"),
        |_| Err(outcomes.next().expect("no retry after a busy profile")),
        || {
            Ok(move || {
                polls.set(polls.get() + 1);
                (polls.get() == 2).then_some(i32::from(BRAIN_EXIT_BUSY))
            })
        },
    );
    assert!(matches!(result, Err(LinkError::Busy)));
    assert_eq!(polls.get(), 2, "ended at the poll that saw the exit");
    assert!(outcomes.next().is_none());
}

#[test]
fn a_launched_brain_that_exits_store_full_ends_the_attempt() {
    use kumochi_protocol::constants::BRAIN_EXIT_STORE_FULL;

    let polls = &std::cell::Cell::new(0);
    let mut outcomes = std::iter::repeat_with(|| LinkError::NoBrain).take(3);
    let result = connect_with(
        Instant::now() + Duration::from_secs(5),
        || false,
        |_| panic!("not quitting"),
        |_| Err(outcomes.next().expect("no retry after a full store")),
        || {
            Ok(move || {
                polls.set(polls.get() + 1);
                (polls.get() == 2).then_some(i32::from(BRAIN_EXIT_STORE_FULL))
            })
        },
    );
    assert!(matches!(result, Err(LinkError::StoreFull)));
    assert_eq!(
        polls.get(),
        2,
        "polled after each failed handshake since the launch"
    );
    assert!(outcomes.next().is_none());
}

#[test]
fn a_launched_brain_that_exits_otherwise_is_retried_until_the_deadline() {
    let launches = std::cell::Cell::new(0);
    let tries = std::cell::Cell::new(0);
    let deadline = Instant::now() + Duration::from_millis(300);
    let result = connect_with(
        deadline,
        || false,
        |_| panic!("not quitting"),
        |_| {
            tries.set(tries.get() + 1);
            Err(LinkError::NoBrain)
        },
        || {
            launches.set(launches.get() + 1);
            Ok(|| Some(1))
        },
    );
    assert!(matches!(
        result,
        Err(LinkError::NoBrain | LinkError::ConnectExpired)
    ));
    assert!(Instant::now() >= deadline);
    assert_eq!(launches.get(), 1);
    assert!(tries.get() > 2, "retried after the exit");
}

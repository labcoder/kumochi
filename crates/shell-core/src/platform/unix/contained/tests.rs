#![expect(
    unsafe_code,
    reason = "require ECHILD on the refused child before returning"
)]

use std::io::{Read as _, Write as _};

use super::*;
use crate::worker::{Cancel, Cut, End as _, Stop, converse};

const BY: Duration = Duration::from_secs(5);

fn reaped(pid: libc::pid_t) {
    assert!(pid > 1, "the fixture actually started");
    // SAFETY: the test checks just the observed pid and requests no status or blocking.
    let waited = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
    let error = io::Error::last_os_error();
    assert_eq!(waited, -1, "the owner must already have reaped its child");
    assert_eq!(error.raw_os_error(), Some(libc::ECHILD), "no child remains");
}

#[test]
fn a_live_refusal_reaps_the_exact_child_before_returning_no_pipes() {
    let mut pid = 0;
    let refused = start_with(
        Path::new("/bin/cat"),
        &[],
        usize::MAX,
        &|| Some(BY),
        |child| {
            pid = child;
            let ids = AppleIds::DEV;
            SigningInfo::development_child(child, ids.shell, ids.picture).is_some()
        },
    );
    assert_eq!(
        refused.expect_err("not a signed picture helper").kind(),
        io::ErrorKind::PermissionDenied
    );
    reaped(pid);
}

#[test]
fn a_failed_start_or_first_footprint_never_reaches_admission() {
    for (exe, limit) in [("/nonexistent/worker", usize::MAX), ("/bin/cat", 0)] {
        let result = start_with(Path::new(exe), &[], limit, &|| Some(BY), |_| {
            panic!("must not reach the live check")
        });
        assert!(result.is_err());
    }
}

#[test]
fn an_expired_start_does_not_hand_out_pipes() {
    let mut pid = 0;
    let cancelled = Cancel::new();
    let result = start_with(
        Path::new("/bin/cat"),
        &[],
        usize::MAX,
        &|| (!cancelled.cancelled()).then_some(BY),
        |child| {
            pid = child;
            cancelled.cancel();
            true
        },
    );
    assert_eq!(
        result.expect_err("late admission").kind(),
        io::ErrorKind::Interrupted
    );
    reaped(pid);
}

#[test]
fn a_real_exchange_needs_a_clean_exit_and_reaps_once() {
    let mut pid = 0;
    let command = "test ! -e /dev/fd/3 && read -r line && printf '%s' \"$line\"";
    let ContainedChild {
        mut stdin,
        mut stdout,
        end,
    } = start_with(
        Path::new("/bin/sh"),
        &[OsStr::new("-c"), OsStr::new(command)],
        usize::MAX,
        &|| Some(BY),
        |child| {
            pid = child;
            true
        },
    )
    .expect("bounded stand-in");
    stdin.write_all(b"hello\n").expect("send request");
    assert!(end.ended_within(BY));
    assert!(end.succeeded());
    let stop = Stop {
        deadline: Instant::now() + BY,
        cancel: Cancel::new(),
    };
    assert!(end.accept_seal(&stop, BY));
    stop.cancel.cancel();
    assert!(
        !end.accept_seal(&stop, BY),
        "even a clean exit cannot win over cancellation"
    );
    let mut reply = Vec::new();
    stdout.read_to_end(&mut reply).expect("exact EOF");
    assert_eq!(reply, b"hello");
    end.end();
    end.end();
    assert!(end.succeeded(), "an already-settled exit is immutable");
    reaped(pid);
}

#[test]
fn a_lingering_or_unsuccessful_worker_cannot_confirm_a_seal() {
    for command in ["read -r line; exit 1", "read -r line; read -r line"] {
        let mut pid = 0;
        let ContainedChild { mut stdin, end, .. } = start_with(
            Path::new("/bin/sh"),
            &[OsStr::new("-c"), OsStr::new(command)],
            usize::MAX,
            &|| Some(BY),
            |child| {
                pid = child;
                true
            },
        )
        .expect("stand-in");
        let stop = Stop {
            deadline: Instant::now() + BY,
            cancel: Cancel::new(),
        };
        stdin.write_all(b"start\n").expect("release first read");
        assert!(!end.accept_seal(&stop, Duration::from_millis(50)));
        end.end();
        assert!(end.ended_within(BY));
        reaped(pid);
    }
}

#[test]
fn cancellation_during_exit_grace_and_concurrent_ends_do_not_publish() {
    let mut pid = 0;
    let ContainedChild { end, .. } = start_with(
        Path::new("/bin/sleep"),
        &[OsStr::new("30")],
        usize::MAX,
        &|| Some(BY),
        |child| {
            pid = child;
            true
        },
    )
    .expect("stand-in");
    let stop = Stop {
        deadline: Instant::now() + BY,
        cancel: Cancel::new(),
    };
    thread::scope(|scope| {
        let start = Instant::now();
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(20));
            stop.cancel.cancel();
        });
        assert!(!end.accept_seal(&stop, BY));
        assert!(stop.cancel.cancelled() && start.elapsed() < BY);
        scope.spawn(|| end.end());
        end.end();
    });
    assert!(end.ended_within(BY));
    assert!(!end.succeeded());
    reaped(pid);
}

#[test]
fn dropping_the_end_handle_retires_the_child_even_with_both_pipes_open() {
    let mut pid = 0;
    let ContainedChild { stdin, stdout, end } = start_with(
        Path::new("/bin/cat"),
        &[],
        usize::MAX,
        &|| Some(BY),
        |child| {
            pid = child;
            true
        },
    )
    .expect("stand-in");
    let status = Arc::clone(&end.reaped);
    drop(end);
    let by = Instant::now() + BY;
    while status.get().is_none() && Instant::now() < by {
        thread::sleep(SAMPLE);
    }
    assert_eq!(status.get(), Some(&false));
    reaped(pid);
    drop((stdin, stdout));
}

#[test]
fn a_live_process_over_budget_is_ended_without_a_pipe_deadline() {
    let spawn = kumochi_process::spawn_lock();
    let (_pipes, ends) = pair::pairs().expect("socket pairs");
    let mut child = Darwin::new(Path::new("/bin/cat"), &[], ends).expect("stand-in");
    let pid = child.spawn_picture().expect("child");
    drop(spawn);
    let reaped_status = Arc::new(OnceLock::new());
    let mut owner = Owner {
        child,
        pid,
        memory: 0,
        reaped: Arc::clone(&reaped_status),
        detached: false,
    };
    let (stop, receiver) = mpsc::sync_channel(1);
    let (done, exited) = mpsc::channel();
    thread::spawn(move || {
        owner.watch(&receiver);
        drop(owner);
        done.send(()).expect("test waiting");
    });
    exited
        .recv_timeout(BY)
        .expect("memory watch alone must end the worker");
    drop(stop);
    assert_eq!(reaped_status.get(), Some(&false));
    reaped(pid);
}

#[test]
fn both_blocked_directions_wake_on_cancel_or_timeout() {
    for cancel in [true, false] {
        let mut pid = 0;
        let ContainedChild { stdin, stdout, end } = start_with(
            Path::new("/bin/sleep"),
            &[OsStr::new("30")],
            usize::MAX,
            &|| Some(BY),
            |child| {
                pid = child;
                true
            },
        )
        .expect("non-reading child");
        let stop = Stop {
            deadline: Instant::now()
                + if cancel {
                    BY
                } else {
                    Duration::from_millis(30)
                },
            cancel: Cancel::new(),
        };
        let started = Instant::now();
        let result = converse(
            stdin,
            stdout,
            &end,
            &stop,
            |stdin| {
                if cancel {
                    stop.cancel.cancel();
                }
                stdin.write_all(&vec![0; 2 * 1024 * 1024])
            },
            |stdout| stdout.read_exact(&mut [0; 1]),
        );
        assert_eq!(result, Err(Cut::Stopped));
        assert!(started.elapsed() < BY);
        assert!(end.ended_within(BY));
        assert!(!end.succeeded());
        reaped(pid);
    }
}

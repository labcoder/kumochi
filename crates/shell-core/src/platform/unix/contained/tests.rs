#![expect(
    unsafe_code,
    reason = "observe child retirement and check signal inheritance in an isolated stand-in"
)]

use std::io::{Read as _, Write as _};

use super::*;
use crate::worker::{Cancel, Cut, End as _, Stop, converse};

const BY: Duration = Duration::from_secs(5);

fn unused_lock() -> File {
    File::open("/dev/null").unwrap()
}

#[test]
fn both_mac_editions_can_start_picture_workers_but_gate_cannot() {
    for (edition, ids, signer) in [
        (
            ProductIdentity::DEV,
            AppleIds::DEV,
            AppleSigner::Development,
        ),
        (
            ProductIdentity::RELEASE,
            AppleIds::RELEASE,
            AppleSigner::DeveloperIdApplication,
        ),
    ] {
        assert_eq!(
            supported(edition),
            objc2::available!(macos = 14.0).then_some((ids, signer))
        );
    }
    assert_eq!(supported(ProductIdentity::GATE), None);
}

#[test]
fn without_picture_workers_the_picker_and_both_starts_refuse() {
    assert!(!crate::attach::Attachments::default().offered());
    for arg in [
        kumochi_protocol::constants::SEAL_WORKER_ARG,
        kumochi_protocol::constants::SVG_WORKER_ARG,
    ] {
        let worker = ContainedWorker {
            exe: Path::new("not a helper"),
            arg,
            profile: "",
            memory: 0,
        };
        assert_eq!(
            start(&worker, &|| Some(BY))
                .expect_err("before path lookup")
                .kind(),
            io::ErrorKind::Unsupported
        );
    }
}

impl Ender {
    pub(crate) fn pending() -> (Self, Arc<OnceLock<bool>>) {
        let (stop, _) = mpsc::sync_channel(1);
        let (pipes, _) = pair::pairs().expect("stand-in sockets");
        let reaped = Arc::new(OnceLock::new());
        (
            Self {
                stop,
                pipes,
                reaped: Arc::clone(&reaped),
            },
            reaped,
        )
    }
}

#[test]
fn ending_disconnected_picture_pipes_is_not_an_error() {
    let (end, _) = Ender::pending();
    let logs = crate::scratch::dir("picture-end");
    let subscriber = crate::logging::file_subscriber(&logs, "picture").expect("a test log");
    tracing::subscriber::with_default(subscriber, || {
        end.end();
        end.end();
    });
    for entry in std::fs::read_dir(&logs).expect("test logs") {
        let log = std::fs::read_to_string(entry.expect("a log").path()).expect("log text");
        assert!(!log.contains("ERROR"), "{log}");
    }
}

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
        unused_lock(),
        |child| {
            pid = child;
            Err("certificate")
        },
    );
    assert_eq!(
        refused.expect_err("not a signed picture helper").kind(),
        io::ErrorKind::PermissionDenied
    );
    reaped(pid);
}

#[test]
fn picture_admission_logs_the_refusing_rule_without_the_program_or_arguments() {
    let logs = crate::scratch::dir("picture-refused");
    let subscriber = crate::logging::file_subscriber(&logs, "picture").expect("a test log");
    tracing::subscriber::with_default(subscriber, || {
        for memory in [0, usize::MAX] {
            let refused = start_with(
                Path::new("/bin/sh"),
                &[OsStr::new("-c"), OsStr::new("read private_marker")],
                memory,
                &|| Some(BY),
                unused_lock(),
                |_| Err("grants"),
            );
            assert_eq!(
                refused.expect_err("refused worker").kind(),
                io::ErrorKind::PermissionDenied
            );
        }
    });
    let log: String = std::fs::read_dir(&logs)
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(log.matches("footprint").count(), 1);
    assert_eq!(log.matches("grants").count(), 1);
    assert!(!log.contains("/bin/sh") && !log.contains("private_marker"));
}

#[test]
fn a_failed_start_or_first_footprint_never_reaches_admission() {
    for (exe, limit) in [("/nonexistent/worker", usize::MAX), ("/bin/cat", 0)] {
        let result = start_with(
            Path::new(exe),
            &[],
            limit,
            &|| Some(BY),
            unused_lock(),
            |_| panic!("must not reach the live check"),
        );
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
        unused_lock(),
        |child| {
            pid = child;
            cancelled.cancel();
            Ok(())
        },
    );
    assert_eq!(
        result.expect_err("late admission").kind(),
        io::ErrorKind::Interrupted
    );
    reaped(pid);
}

#[test]
fn picture_spawn_resets_an_ignored_and_blocked_cpu_signal() {
    isolated(b'P');
}

const SIGNAL_ARGS: [&str; 4] = [
    "--exact",
    "platform::unix::contained::tests::picture_signal_entry",
    "--ignored",
    "--nocapture",
];

fn isolated(role: u8) {
    let exe = std::env::current_exe().unwrap();
    let mut args = Vec::new();
    let program = if role == b'L' {
        args.extend([
            OsStr::new("-c"),
            OsStr::new("exec \"$0\" \"$@\" 4<&- 2>&1"),
            exe.as_os_str(),
        ]);
        Path::new("/bin/sh")
    } else {
        &exe
    };
    args.extend(SIGNAL_ARGS.map(OsStr::new));
    let ContainedChild {
        mut stdin,
        mut stdout,
        end,
    } = start_with(
        program,
        &args,
        usize::MAX,
        &|| Some(BY),
        unused_lock(),
        |_| Ok(()),
    )
    .unwrap();
    stdin.write_all(&[role]).unwrap();
    assert!(end.ended_within(BY));
    let mut output = String::new();
    stdout.read_to_string(&mut output).unwrap();
    assert!(end.succeeded() && output.contains("1 passed"), "{output}");
}

#[test]
#[ignore = "isolated entries for cargo test -p kumochi-shell-core platform::unix::contained::tests"]
fn picture_signal_entry() {
    if !std::env::args_os().skip(1).eq(SIGNAL_ARGS) {
        return;
    }
    let mut role = [0];
    std::io::stdin().read_exact(&mut role).unwrap();
    if role == *b"L" {
        return exchange_from_four();
    }
    let mut mask = 0;
    if role == *b"P" {
        for signal in [libc::SIGXCPU, libc::SIGUSR1] {
            // SAFETY: only this isolated parent changes dispositions, to a standard constant.
            let previous = unsafe { libc::signal(signal, libc::SIG_IGN) };
            assert_ne!(previous, libc::SIG_ERR);
            // SAFETY: the initialized Darwin signal set is writable and the signal is valid.
            assert_eq!(unsafe { libc::sigaddset(&raw mut mask, signal) }, 0);
        }
        // SAFETY: mask is initialized; no previous mask requested.
        let result = unsafe {
            libc::pthread_sigmask(libc::SIG_BLOCK, &raw const mask, std::ptr::null_mut())
        };
        assert_eq!(result, 0);
        isolated(b'C');
    } else {
        assert_eq!(role, *b"C");
        // SAFETY: a null input reads this thread's mask into a writable set.
        let result =
            unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &raw mut mask) };
        assert_eq!(result, 0);
        for (signal, expected) in [
            (libc::SIGXCPU, libc::SIG_DFL),
            (libc::SIGUSR1, libc::SIG_IGN),
        ] {
            // SAFETY: the disposable child inspects each previous disposition by installing ignore.
            assert_eq!(unsafe { libc::signal(signal, libc::SIG_IGN) }, expected);
            // SAFETY: mask is initialized and the signal is valid.
            let blocked = unsafe { libc::sigismember(&raw const mask, signal) };
            assert_eq!(blocked != 0, signal == libc::SIGUSR1);
        }
    }
}

#[test]
fn a_real_exchange_needs_a_clean_exit_and_reaps_once() {
    isolated(b'L');
}

fn exchange_from_four() {
    use std::os::fd::AsRawFd as _;

    let mut pid = 0;
    let scratch = crate::scratch::dir("picture-child");
    let path = scratch.join("lock");
    let witness = File::create(&path).unwrap();
    let lock = File::open(path).unwrap();
    lock.try_lock_shared().unwrap();
    assert_eq!(lock.as_raw_fd(), 4);
    let command = "read -r line && test ! -e /dev/fd/3 && test -f /dev/fd/4 && test ! -e /dev/fd/5 && printf '%s' \"$line\"";
    let ContainedChild {
        mut stdin,
        mut stdout,
        end,
    } = start_with(
        Path::new("/bin/sh"),
        &[OsStr::new("-c"), OsStr::new(command)],
        usize::MAX,
        &|| Some(BY),
        lock,
        |child| {
            pid = child;
            Ok(())
        },
    )
    .expect("bounded stand-in");
    assert!(
        matches!(witness.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
        "the worker must hold the lock inherited from fd 4"
    );
    stdin.write_all(b"hello\n").expect("send request");
    assert!(end.ended_within(BY));
    assert!(end.succeeded());
    let by = Instant::now() + BY;
    while let Err(error) = witness.try_lock() {
        assert!(
            matches!(error, std::fs::TryLockError::WouldBlock),
            "{error}"
        );
        thread::sleep(SAMPLE);
        assert!(Instant::now() < by, "child's lock still held after exit");
    }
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
            unused_lock(),
            |child| {
                pid = child;
                Ok(())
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
        unused_lock(),
        |child| {
            pid = child;
            Ok(())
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
        unused_lock(),
        |child| {
            pid = child;
            Ok(())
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
    let pid = child.spawn_picture(&unused_lock()).expect("child");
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
        owner.watch(&receiver, Owner::within_budget);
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
fn zero_footprint_waits_for_a_late_clean_exit_without_sampling_again() {
    let spawn = kumochi_process::spawn_lock();
    let (pipes, ends) = pair::pairs().expect("socket pairs");
    let mut child = Darwin::new(Path::new("/bin/cat"), &[], ends).expect("stand-in");
    let pid = child.spawn_picture(&unused_lock()).expect("child");
    drop(spawn);
    let status = Arc::new(OnceLock::new());
    let mut owner = Owner {
        child,
        pid,
        memory: usize::MAX,
        reaped: Arc::clone(&status),
        detached: false,
    };
    let (stop, requested) = mpsc::sync_channel(1);
    let (sampled, zero) = mpsc::channel();
    let (done, exited) = mpsc::channel();
    let watcher = thread::spawn(move || {
        owner.watch(&requested, |_| {
            sampled.send(()).expect("waiting for a sample");
            Some(0)
        });
        drop(owner);
        done.send(()).expect("test waiting");
    });
    zero.recv_timeout(BY).expect("footprint reached zero");
    let early = exited.recv_timeout(Duration::from_millis(50));
    assert_eq!(early, Err(RecvTimeoutError::Timeout), "child still running");
    drop(pipes.control);
    exited.recv_timeout(BY).expect("cat exits on EOF");
    watcher.join().expect("owner");
    assert_eq!(zero.try_iter().count(), 0, "don't sample a dying process");
    assert_eq!(status.get(), Some(&true));
    reaped(pid);
    drop(stop);
}

#[test]
fn ending_wakes_the_exchange_even_when_the_child_holds_both_sockets_open() {
    let (pipes, ends) = pair::pairs().expect("socket pairs");
    pipes.control.shutdown(Shutdown::Read).unwrap();
    pipes.data.shutdown(Shutdown::Write).unwrap();
    let stdin = std::fs::File::from(OwnedFd::from(pipes.control.try_clone().unwrap()));
    let stdout = std::fs::File::from(OwnedFd::from(pipes.data.try_clone().unwrap()));
    let (stop, _no_kill) = mpsc::sync_channel(1);
    let end = Ender {
        stop,
        pipes,
        reaped: Arc::default(),
    };
    let (done, result) = mpsc::channel();
    let exchange = thread::spawn(move || {
        let stop = Stop {
            deadline: Instant::now() + Duration::from_millis(100),
            cancel: Cancel::new(),
        };
        let reply = converse(
            stdin,
            stdout,
            &end,
            &stop,
            |stdin| stdin.write_all(&vec![0; 2 * 1024 * 1024]),
            |stdout| stdout.read_exact(&mut [0; 1]),
        );
        done.send(reply).expect("test waiting");
    });
    let before_exit = result.recv_timeout(BY);
    drop(ends);
    exchange.join().expect("exchange");
    assert_eq!(before_exit, Ok(Err(Cut::Stopped)));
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
            unused_lock(),
            |child| {
                pid = child;
                Ok(())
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

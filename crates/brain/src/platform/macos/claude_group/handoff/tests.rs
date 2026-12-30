use std::ffi::OsString;
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use kumochi_protocol::frame::Pipe;

use super::{Image, Invocation, READY};
use crate::platform::{Launch, Stdio};

#[test]
fn the_private_record_round_trips_native_words_and_debug_prints_only_counts() {
    let exe = std::env::current_exe().unwrap();
    let image = Image::verify(&exe, "always").unwrap();
    let args = [OsString::from("arg-marker"), OsString::from_vec(vec![255])];
    let env = [("key-marker".into(), "env-marker".into())];
    let launch = Launch {
        exe: &image,
        args: &args,
        cwd: exe.parent().unwrap(),
        env: &env,
        stdio: Stdio::Piped,
        jobs: &[],
    };
    let bytes = Invocation::encode(&launch).unwrap();
    let (mut parent, child) = UnixStream::pair().unwrap();
    child.set_nonblocking(true).unwrap();
    parent.write_all(&bytes).unwrap();
    let by = Instant::now() + Duration::from_secs(2);
    let record =
        Invocation::receive(&child, &|| by.checked_duration_since(Instant::now())).unwrap();
    assert_eq!(record.image.path(), exe);
    assert_eq!(record.data.args, args);
    assert_eq!(record.data.env, env);
    assert_eq!(
        format!("{record:?}"),
        "Invocation { data: LaunchData { args: 2, env: 1 }, .. }"
    );
    let huge = [OsString::from("x".repeat(Pipe::Control.max_payload()))];
    assert!(
        Invocation::encode(&Launch {
            args: &huge,
            ..launch
        })
        .is_err()
    );
}

#[test]
fn an_oversized_record_is_refused_before_its_body_is_read() {
    let (mut parent, mut child) = UnixStream::pair().unwrap();
    child.set_nonblocking(true).unwrap();
    let size = u32::try_from(Pipe::Control.max_payload() + 1).unwrap();
    parent.write_all(&size.to_le_bytes()).unwrap();
    parent.write_all(&[7]).unwrap();
    let by = Instant::now() + Duration::from_secs(2);
    assert_eq!(
        Invocation::receive(&child, &|| by.checked_duration_since(Instant::now()))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    let mut untouched = [0];
    child.read_exact(&mut untouched).unwrap();
    assert_eq!(untouched, [7]);
}

#[test]
fn partial_records_end_on_close_cancel_and_deadline() {
    for prefix in [&[][..], &[5, 0], &[5, 0, 0, 0, 1]] {
        for stop in ["eof", "cancel", "deadline"] {
            let (mut parent, child) = UnixStream::pair().unwrap();
            child.set_nonblocking(true).unwrap();
            parent.write_all(prefix).unwrap();
            if stop == "eof" {
                parent.shutdown(std::net::Shutdown::Write).unwrap();
            }
            let by = Instant::now()
                + if stop == "deadline" {
                    Duration::from_millis(100)
                } else {
                    Duration::from_secs(2)
                };
            let left = || {
                let mut byte = [0];
                if stop == "cancel"
                    && rustix::io::ioctl_fionread(&child).unwrap() == 0
                    && rustix::net::recv(&parent, &mut byte[..], rustix::net::RecvFlags::DONTWAIT)
                        .is_ok()
                    && byte == [READY]
                {
                    return None;
                }
                by.checked_duration_since(Instant::now())
            };
            let error = Invocation::receive(&child, &left).unwrap_err();
            assert_eq!(
                error.kind(),
                if stop == "eof" {
                    io::ErrorKind::UnexpectedEof
                } else {
                    io::ErrorKind::TimedOut
                }
            );
            if stop == "cancel" {
                assert!(Instant::now() < by);
            }
        }
    }
}

#[test]
fn the_parent_sends_nothing_without_a_live_authenticated_guard() {
    for stop in ["eof", "cancel", "deadline", "wrong-process", "bad-reply"] {
        let (parent, mut child) = UnixStream::pair().unwrap();
        parent.set_nonblocking(true).unwrap();
        child.set_nonblocking(true).unwrap();
        let expected = match stop {
            "eof" => {
                child.shutdown(std::net::Shutdown::Write).unwrap();
                io::ErrorKind::UnexpectedEof
            }
            "wrong-process" => {
                child.write_all(&[READY]).unwrap();
                io::ErrorKind::PermissionDenied
            }
            "bad-reply" => {
                child.write_all(&[0]).unwrap();
                io::ErrorKind::InvalidData
            }
            _ => io::ErrorKind::TimedOut,
        };
        let by = Instant::now() + Duration::from_millis(100);
        let left = || {
            by.checked_duration_since(Instant::now())
                .filter(|_| stop != "cancel")
        };
        let error = super::send(&parent, 0, b"marker", &left).unwrap_err();
        assert_eq!(error.kind(), expected);
        assert_eq!(
            child.read(&mut [0]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn back_pressure_does_not_hold_the_parent_past_stop_close_or_deadline() {
    for stop in ["close", "cancel", "deadline"] {
        let (parent, mut child) = UnixStream::pair().unwrap();
        parent.set_nonblocking(true).unwrap();
        rustix::net::sockopt::set_socket_nosigpipe(&parent, true).unwrap();
        rustix::net::sockopt::set_socket_send_buffer_size(&parent, 1024).unwrap();
        child.write_all(&[READY]).unwrap();
        let by = Instant::now()
            + if stop == "deadline" {
                Duration::from_secs(1)
            } else {
                Duration::from_secs(4)
            };
        let left = || {
            if rustix::io::ioctl_fionread(&child).unwrap() != 0 {
                if stop == "cancel" {
                    return None;
                }
                if stop == "close" {
                    child.shutdown(std::net::Shutdown::Write).unwrap();
                }
            }
            by.checked_duration_since(Instant::now())
        };
        let bytes = vec![0; Pipe::Control.max_payload()];
        let error = super::send(&parent, std::process::id(), &bytes, &left).unwrap_err();
        if stop == "close" {
            assert_ne!(error.kind(), io::ErrorKind::TimedOut);
        } else {
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            assert!(rustix::io::ioctl_fionread(&child).unwrap() > 0);
        }
        if stop != "deadline" {
            assert!(Instant::now() < by);
        }
    }
}

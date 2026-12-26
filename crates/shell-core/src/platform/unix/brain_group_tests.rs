use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;

use super::*;
use crate::platform::child::Settled;
use crate::platform::unix::pair::set_socket_int;

#[path = "../../../../../tests/support/platform/mac_exit.rs"]
mod mac_exit;
use mac_exit::ExitWitness;

const BOUND: Duration = Duration::from_secs(12);

#[cfg(debug_assertions)]
#[path = "brain_parent_fixture.rs"]
mod parent;

fn timed(socket: &UnixStream) {
    set_socket_int(socket.as_raw_fd(), libc::SO_NOSIGPIPE, 1).expect("suppress fixture SIGPIPE");
    socket.set_read_timeout(Some(BOUND)).expect("read deadline");
    socket
        .set_write_timeout(Some(BOUND))
        .expect("write deadline");
}

pub(super) fn clean_stopped_fixture(pid: libc::pid_t) {
    // SAFETY: the failed fixture test still owns and exclusively reaps this stopped direct child.
    let _ = unsafe { libc::kill(pid, libc::SIGKILL) };
}

fn read_before(socket: &mut UnixStream, mut buf: &mut [u8], by: Instant) {
    socket
        .set_nonblocking(true)
        .expect("nonblocking fixture read");
    while !buf.is_empty() {
        let left = by.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "fixture's read deadline");
        match socket.read(buf) {
            Ok(0) => panic!("fixture closed before reporting"),
            Ok(read) => buf = &mut buf[read..],
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                poll(socket, libc::POLLIN, Some(left)).expect("bounded fixture wait");
            }
            Err(error) => panic!("could not read fixture: {error}"),
        }
    }
    socket
        .set_nonblocking(false)
        .expect("restore fixture writes");
}

#[test]
fn forced_retirement_reaches_the_owned_group_but_not_another_session() {
    let by = Instant::now() + BOUND;
    let launch = |script| {
        let (shell, ends) = pair::pairs().expect("fixture sockets");
        let os = Darwin::new(
            Path::new("/bin/sh"),
            &[OsStr::new("-c"), OsStr::new(script)],
            ends,
        )
        .expect("fixed fixture command");
        let owner = reported(os, Arc::new(SpawnWord::default()), by).expect("fixture owner");
        timed(&shell.control);
        (owner, shell.control, shell.data)
    };
    let (sentinel, mut other, _other_data) =
        launch("printf R >&3; IFS= read -r token <&3 && [ \"$token\" = S ]");
    let mut ready = [0_u8; 1];
    read_before(&mut other, &mut ready, by);
    assert_eq!(ready, *b"R", "the other session is ready");
    let (owner, mut control, _member_data) = launch(
        "(IFS= read -r token <&4) & member=$!; printf '%010d%010d' \"$$\" \"$member\" >&3; wait \"$member\"",
    );
    let mut ids = [0_u8; 20];
    read_before(&mut control, &mut ids, by);
    let read_id = |bytes: &[u8]| std::str::from_utf8(bytes).unwrap().parse::<u32>().unwrap();
    let leader = read_id(&ids[..10]);
    let member = read_id(&ids[10..]);
    let member_pid = libc::pid_t::try_from(member).expect("fixture member pid");
    // SAFETY: just reads the group of the owned fixture's reported member; not signal authority.
    let group = unsafe { libc::getpgid(member_pid) };
    assert_eq!(
        u32::try_from(group).expect("fixture member is alive"),
        leader
    );
    let exited = ExitWitness::arm(member);
    owner.retire();
    assert!(matches!(
        owner.next(by),
        Some(Report::Settled(Settled::Reaped(Exit::Signal(9))))
    ));
    assert_eq!(
        exited.status(by),
        Some(libc::intptr_t::try_from(libc::SIGKILL).expect("signal fits an event status")),
        "the same-group member was also killed"
    );
    other
        .write_all(b"S\n")
        .expect("the other session still answers");
    assert!(matches!(
        sentinel.next(by),
        Some(Report::Settled(Settled::Reaped(Exit::Code(0))))
    ));
}

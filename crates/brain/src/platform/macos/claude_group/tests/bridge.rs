use std::fs;
use std::future::poll_fn;
use std::io::{self, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::pin::{Pin, pin};
use std::process::Command;
use std::sync::Arc;
use std::task::Poll;
use std::time::Instant;

use kumochi_protocol::frame::Pipe;
use tokio::io::AsyncReadExt as _;
use tokio::time::{advance, timeout};

use super::super::{OFFER, RunWatch, bridge, qpc_at};
use super::{LIMIT, REPLACEMENT, ROOT, fixture, pending, wait_for};
use crate::bridge::listener::{Binding, LaunchContext, Listener, SessionEnd};
use crate::bridge::{LaunchId, ToBridge};
use crate::engines::claude_code::audit::AuditGate;
use crate::platform::{self, BridgeConnectError, ClientRefused, Job, claude};

pub(super) const CLIENT: [&str; 4] = [
    "--exact",
    "platform::macos::claude_group::tests::bridge::client_entry",
    "--ignored",
    "--test-threads=1",
];

#[tokio::test]
#[ignore = "subprocess entry: the stand-in CLI's bridge"]
async fn client_entry() {
    if !std::env::args_os().skip(1).eq(CLIENT) {
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let name = bridge::name(&fs::read_to_string("bridge").unwrap()).unwrap();
    let regroup = Path::new("regroup").exists();
    if regroup {
        rustix::process::setpgid(None, None).unwrap();
    }
    let refused =
        regroup || Path::new("lost-guard").exists() || Path::new("replace-leader").exists();
    let mut stream = if refused {
        timeout(LIMIT, tokio::net::UnixStream::connect(name))
            .await
            .unwrap()
            .unwrap()
    } else {
        platform::open_bridge(&name, &exe).expect("checked brain")
    };
    if Path::new("exec").exists() {
        wait_for(|| Path::new("checked").exists());
        let socket = stream.as_fd().try_clone_to_owned().unwrap();
        let _held = platform::spawn_lock();
        let error = Command::new(&exe)
            .args(REPLACEMENT)
            .env_clear()
            .stdin(socket)
            .exec();
        panic!("replacement failed: {error}");
    }
    let reply = timeout(LIMIT, crate::ipc::read::<ToBridge>(&mut stream, Pipe::Data))
        .await
        .unwrap()
        .unwrap();
    if refused {
        assert!(reply.is_none());
    } else {
        assert!(matches!(reply, Some(ToBridge::Hello { remaining_ms }) if remaining_ms > 0));
    }
}

fn launch() -> LaunchId {
    let mut id = [0; 16];
    getrandom::fill(&mut id).unwrap();
    LaunchId(u128::from_ne_bytes(id))
}

fn context() -> LaunchContext<'static> {
    LaunchContext {
        deadline: tokio::time::Instant::now() + LIMIT,
        tools: &[],
        gate: AuditGate::new(),
        binding: Binding::default(),
        calls: None,
    }
}

fn begin(cwd: &Path) -> (claude::Run, claude::StandardPipes) {
    let cli = platform::Launch {
        exe: &claude::Executable::fixture(),
        cwd,
        args: &ROOT.map(Into::into),
        env: &[("FIXTURE".into(), "one=two".into())],
        stdio: platform::Stdio::Piped,
        jobs: &[],
    };
    let mut run = claude::Run::new(Arc::new(claude::lock(&cwd.join("lock")).unwrap())).unwrap();
    let by = Instant::now() + LIMIT * 2;
    let pipes = run
        .start(
            &claude::Parent::Fixture(Arc::new(true.into())),
            &cli,
            &|| by.checked_duration_since(Instant::now()),
        )
        .unwrap();
    (run, pipes)
}

#[test]
fn long_or_malformed_socket_addresses_fail_before_bind() {
    let dir = "/x".repeat(33);
    assert!(bridge::address(Path::new(&dir), &launch().hex()).is_err());
    assert!(bridge::name(&"../x".repeat(8)).is_err());
}

#[test]
fn a_nonprivate_parent_cannot_host_the_bridge() {
    let dir = fixture();
    let parent = dir.dir().join("public");
    fs::create_dir(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    let name = parent.join("socket");
    assert!(
        matches!(bridge::bind(name.to_str().unwrap()), Err(e) if e.kind() == io::ErrorKind::PermissionDenied)
    );
    assert!(!name.exists());
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_launch_releases_its_exclusive_bridge_address() {
    let id = launch();
    let listener = Listener::create(id).expect("a private local bridge");
    assert!(Listener::create(id).is_err());
    let exe = std::env::current_exe().unwrap();
    let member = claude::Membership::new();
    let mut serving = Box::pin(listener.serve(&member, &exe, context()));
    assert!(
        poll_fn(|cx| Poll::Ready(serving.as_mut().poll(cx)))
            .await
            .is_pending()
    );
    drop(serving);
    let listener = Listener::create(id).expect("cancelled accept released the address");
    assert_eq!(
        listener.serve(&member, &exe, context()).await,
        SessionEnd::NoClient
    );
    drop(Listener::create(id).expect("the accept deadline released the address"));
}

#[tokio::test]
async fn a_failed_identity_lookup_after_bind_releases_the_address() {
    let id = launch();
    let name = bridge::name(&id.hex()).unwrap();
    let result = bridge::bind_with(&name, |_, _| {
        assert!(Path::new(&name).exists());
        Err(rustix::io::Errno::IO)
    });
    assert!(matches!(result, Err(e) if e.raw_os_error() == Some(libc::EIO)));
    let left = Path::new(&name).exists();
    if left {
        fs::remove_file(&name).unwrap();
    }
    assert!(!left);
    drop(Listener::create(id).expect("the address was removed"));
}

#[tokio::test]
async fn a_crash_leftover_cannot_block_the_next_launch_or_be_unlinked_by_it() {
    let id = launch();
    let name = bridge::name(&id.hex()).unwrap();
    drop(std::os::unix::net::UnixListener::bind(&name).unwrap());
    assert!(Listener::create(id).is_err());
    drop(Listener::create(launch()).unwrap());
    fs::remove_file(name).expect("the stale entry was left alone");
}

#[tokio::test]
async fn cleanup_leaves_a_replacement_alone() {
    let id = launch();
    let name = bridge::name(&id.hex()).unwrap();
    let listener = Listener::create(id).unwrap();
    fs::remove_file(&name).unwrap();
    let _replacement = std::os::unix::net::UnixListener::bind(&name).unwrap();
    drop(listener);
    fs::remove_file(name).expect("the replacement socket belongs to another listener");
}

async fn accepted(mut serving: Pin<&mut impl Future<Output = SessionEnd>>, name: &str) {
    timeout(
        LIMIT,
        poll_fn(|cx| {
            assert!(serving.as_mut().poll(cx).is_pending());
            if Path::new(name).exists() {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        }),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn an_early_connector_waits_for_resume_but_not_past_eof_end_or_deadline() {
    for ending in ["eof", "end", "deadline"] {
        let dir = fixture();
        let id = launch();
        let name = bridge::name(&id.hex()).unwrap();
        let listener = Listener::create(id).unwrap();
        let exe = std::env::current_exe().unwrap();
        let run =
            claude::Run::new(Arc::new(claude::lock(&dir.dir().join("lock")).unwrap())).unwrap();
        let member = Arc::clone(&run.membership);
        let client = platform::open_bridge(&name, &exe).unwrap();
        let mut serving = pin!(listener.serve(&member, &exe, context()));
        accepted(serving.as_mut(), &name).await;
        match ending {
            "eof" => drop(client),
            "end" => drop(run),
            _ => {
                tokio::time::pause();
                advance(LIMIT).await;
            }
        }
        assert_eq!(
            timeout(LIMIT / 2, serving).await.unwrap(),
            SessionEnd::NoClient
        );
    }
}

#[tokio::test]
async fn admitting_the_resumed_group_wakes_an_already_accepted_bridge_for_hello() {
    let dir = fixture();
    let id = launch();
    let name = bridge::name(&id.hex()).unwrap();
    let listener = Listener::create(id).unwrap();
    fs::write(dir.dir().join("bridge"), id.hex()).unwrap();
    let exe = std::env::current_exe().unwrap();
    let member = claude::Membership::new();
    let (mut guard, root) = pending(dir.dir());
    let by = Instant::now() + LIMIT * 2;
    let left = || by.checked_duration_since(Instant::now());
    let watch = RunWatch::arm([guard.pid, root], &left).unwrap();
    let until = qpc_at(left().unwrap()).unwrap();
    guard.control.write_all(&until.to_ne_bytes()).unwrap();
    let mut serving = pin!(listener.serve(&member, &exe, context()));
    accepted(serving.as_mut(), &name).await;
    guard.read_through(OFFER + 1, &left).unwrap();
    assert_eq!(guard.reply.borrow()[OFFER], 1);
    member.admit(root, watch);
    assert_eq!(serving.await, SessionEnd::Closed);
    wait_for(|| dir.dir().join("client-ended").exists());
    guard.end().unwrap();
}

#[tokio::test]
async fn only_a_bridge_in_the_live_launch_group_gets_hello() {
    let exe = std::env::current_exe().unwrap();
    for regroup in [false, true] {
        let dir = fixture();
        let id = launch();
        let name = bridge::name(&id.hex()).unwrap();
        let listener = Listener::create(id).unwrap();
        fs::write(dir.dir().join("bridge"), id.hex()).unwrap();
        if regroup {
            fs::write(dir.dir().join("regroup"), []).unwrap();
        }
        let (run, _pipes) = begin(dir.dir());
        let end = listener.serve(&run.membership, &exe, context()).await;
        assert_eq!(
            end,
            if regroup {
                SessionEnd::Refused(ClientRefused::OutsideRun)
            } else {
                SessionEnd::Closed
            }
        );
        assert!(!Path::new(&name).exists());
        wait_for(|| dir.dir().join("client-ended").exists());
        run.end(Job::terminate, LIMIT).unwrap();
    }
}

#[tokio::test]
async fn an_unrelated_copy_of_the_brain_uses_up_the_only_attempt_without_hello() {
    let dir = fixture();
    let id = launch();
    let name = bridge::name(&id.hex()).unwrap();
    let listener = Listener::create(id).unwrap();
    let exe = std::env::current_exe().unwrap();
    let (run, _pipes) = begin(dir.dir());
    let mut client = platform::open_bridge(&name, &exe).unwrap();
    let end = listener.serve(&run.membership, &exe, context()).await;
    assert_eq!(end, SessionEnd::Refused(ClientRefused::OutsideRun));
    assert!(!Path::new(&name).exists());
    assert_eq!(
        timeout(LIMIT, client.read(&mut [0]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    assert!(platform::open_bridge(&name, &exe).is_err());
    run.end(Job::terminate, LIMIT).unwrap();
}

#[tokio::test]
async fn the_bridge_rejects_an_expected_path_other_than_its_own_executable() {
    let id = launch();
    let name = bridge::name(&id.hex()).unwrap();
    let _listener = Listener::create(id).unwrap();
    assert!(matches!(
        platform::open_bridge(&name, Path::new("other-edition")),
        Err(BridgeConnectError::NotOurBrain)
    ));
}

#[tokio::test]
async fn a_live_member_cannot_connect_after_the_guard_is_lost() {
    let dir = fixture();
    let id = launch();
    let mut server = bridge::bind(&bridge::name(&id.hex()).unwrap()).unwrap();
    fs::write(dir.dir().join("bridge"), id.hex()).unwrap();
    fs::write(dir.dir().join("lost-guard"), []).unwrap();
    let (run, _pipes) = begin(dir.dir());
    let stream = timeout(LIMIT, bridge::accept(&mut server, &run.membership))
        .await
        .unwrap()
        .unwrap();
    let guard = run.guard.as_ref().unwrap();
    assert!(!super::super::exited(guard.pid).unwrap());
    rustix::process::kill_process(guard.pid, rustix::process::Signal::KILL).unwrap();
    assert_eq!(
        guard.wait(Instant::now() + LIMIT).unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    let result = platform::bridge_peer(stream, &run.membership, &std::env::current_exe().unwrap());
    drop(server);
    fs::write(dir.dir().join("release"), []).unwrap();
    drop(run);
    wait_for(|| dir.dir().join("client-ended").exists());
    wait_for(|| claude::lock(&dir.dir().join("lock")).is_some());
    assert_eq!(result, Err(ClientRefused::Exited));
}

#[tokio::test]
async fn a_leader_exec_after_accept_refuses_the_still_connected_bridge() {
    let dir = fixture();
    let id = launch();
    let mut server = bridge::bind(&bridge::name(&id.hex()).unwrap()).unwrap();
    fs::write(dir.dir().join("bridge"), id.hex()).unwrap();
    fs::write(dir.dir().join("replace-leader"), []).unwrap();
    let (run, _pipes) = begin(dir.dir());
    let stream = timeout(LIMIT, bridge::accept(&mut server, &run.membership))
        .await
        .unwrap()
        .unwrap();
    fs::write(dir.dir().join("accepted"), []).unwrap();
    wait_for(|| dir.dir().join("replaced").exists());
    let result = platform::bridge_peer(stream, &run.membership, &std::env::current_exe().unwrap());
    run.end(Job::terminate, LIMIT).unwrap();
    assert_eq!(result, Err(ClientRefused::Exited));
}

#[tokio::test]
async fn replacing_the_connector_after_both_group_queries_invalidates_its_identity() {
    let dir = fixture();
    let id = launch();
    let mut server = bridge::bind(&bridge::name(&id.hex()).unwrap()).unwrap();
    fs::write(dir.dir().join("bridge"), id.hex()).unwrap();
    fs::write(dir.dir().join("exec"), []).unwrap();
    let (run, _pipes) = begin(dir.dir());
    let stream = timeout(LIMIT, bridge::accept(&mut server, &run.membership))
        .await
        .unwrap()
        .unwrap();
    let result = bridge::authenticate(stream, &std::env::current_exe().unwrap(), |pid| {
        run.membership.check(pid)?;
        fs::write(dir.dir().join("checked"), []).unwrap();
        wait_for(|| dir.dir().join("replaced").exists());
        assert!(rustix::process::getpgid(Some(pid)).is_ok());
        Ok(())
    });
    run.end(Job::terminate, LIMIT).unwrap();
    assert_eq!(result, Err(ClientRefused::Exited));
}

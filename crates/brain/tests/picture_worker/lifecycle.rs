use std::fs::{self, File, TryLockError};
use std::io::{self, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use kumochi_protocol::constants::SEAL_WORKER_ARG;
use kumochi_svg_draw::{Fit, exchange};
use rustix::process::{Pid, Signal, kill_process};

use super::mac_exit::ExitWitness;
use super::mac_group::{Group, before};
use super::{DEADLINE, bytes, disposable_host, platform::BUSY, queued, worker};

#[path = "platform/footprint.rs"]
#[expect(unsafe_code, reason = "sample the live helper's physical footprint")]
mod footprint;

pub(super) fn parent_loss(staging: &Path, helper: &Path, request: &[u8]) {
    let by = Instant::now() + DEADLINE;
    let contender = File::create_new(staging.join("lock")).expect("empty lock file");
    let (reader, mut writer) = io::pipe().expect("request pipe");
    writer
        .write_all(&request[..request.len() - 1])
        .expect("queue all but the last byte");
    let (parent, _, _) = Group::spawn(
        Command::new(std::env::current_exe().expect("test binary"))
            .args(["--ignored", "--exact", "--nocapture", "lifecycle::parent"])
            .env_clear()
            .envs(
                ["GITHUB_ACTIONS", "PICTURE_TEST_HOST"]
                    .map(|name| (name, std::env::var_os(name).expect("host check"))),
            )
            .env("PICTURE_TEST_CHILD", helper)
            .current_dir(staging)
            .stdin(reader),
    )
    .expect("disposable parent");
    let pid = before(by, || match fs::read(staging.join("started")) {
        Ok(bytes) => Ok(Some(u32::from_ne_bytes(
            bytes.try_into().map_err(|_| io::ErrorKind::InvalidData)?,
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    })
    .expect("parent observed partial input and live footprint");
    let exit = ExitWitness::arm(pid);
    assert!(
        matches!(contender.try_lock(), Err(TryLockError::WouldBlock)),
        "only the sandboxed helper can still hold the inherited lock"
    );
    kill_process(parent.id(), Signal::KILL).expect("kill only the parent");
    assert_eq!(
        parent
            .observe_exit(by)
            .expect("parent exit")
            .terminating_signal(),
        Some(libc::SIGKILL),
        "the parent did not die by the fixture's signal"
    );
    assert_eq!(
        exit.status(by),
        Some(81 << 8),
        "helper must exit through its parent watch, not EOF"
    );
    before(by, || match contender.try_lock() {
        Ok(()) => Ok(Some(())),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    })
    .expect("exclusive lock available after helper exit");
    drop(writer);
}

#[test]
#[ignore = "disposable parent started only by the hosted picture_worker command in macos.yml"]
#[expect(
    clippy::disallowed_methods,
    reason = "the outer fixture owns this private group; this parent starts just one child in it"
)]
fn parent() {
    let Some(helper) = std::env::var_os("PICTURE_TEST_CHILD").filter(|_| disposable_host()) else {
        return;
    };
    let lock = File::open("lock").expect("read-only descriptor");
    lock.try_lock_shared().expect("shared picture lock");
    let mut child = worker(Path::new(&helper), SEAL_WORKER_ARG)
        .stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .stderr(lock)
        .spawn()
        .expect("start helper with lock");
    let by = Instant::now() + DEADLINE;
    before(by, || {
        if let Some(status) = child.try_wait()? {
            return Err(io::Error::other(format!(
                "helper refused before input: {status}"
            )));
        }
        Ok((rustix::io::ioctl_fionread(io::stdin())? == 0).then_some(()))
    })
    .expect("helper read a partial request");
    let bytes = footprint::read(Pid::from_child(&child).as_raw_pid()).expect("proc_pid_rusage");
    assert_ne!(bytes, 0, "no physical footprint");
    println!("picture sandboxed child footprint: {bytes} bytes");
    fs::write("pid", child.id().to_ne_bytes()).expect("write child id");
    fs::rename("pid", "started").expect("publish child id");
    let status = before(by, || child.try_wait()).expect("parent was not killed");
    panic!("helper exited before its parent: {status}");
}

pub(super) fn cpu_limit(helper: &Path, request: &[u8], fit: Fit) {
    let (group, out, _) = Group::spawn(worker(helper, BUSY).stdin(queued(request)))
        .expect("launch busy drawing helper");
    let status = group
        .observe_exit(Instant::now() + DEADLINE)
        .expect("CPU limit did not end drawing");
    assert_eq!(
        status.terminating_signal(),
        Some(libc::SIGXCPU),
        "busy drawing: {status:?}"
    );
    let reply = bytes(out.expect("stdout")).expect("read first drawing");
    exchange::read_reply(&mut &reply[..], fit)
        .expect("complete reply")
        .expect("completed at least one draw");
}

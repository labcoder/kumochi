//! Container tests. The loopback test's child is this test binary re-entered at
//! [`contained_probe`] inside a per-test profile, deleted however the test ends.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream, ToSocketAddrs as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_NOT_SUPPORTED, HANDLE};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TokenCapabilities,
    TokenIsAppContainer,
};
use windows_sys::Win32::System::Diagnostics::Debug::GetErrorMode;
use windows_sys::Win32::System::ErrorReporting::WerGetFlags;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::Container;
use crate::platform::Job;
use crate::platform::hold_chain;
use crate::platform::windows::dacl_entries;
use crate::test_support::Scratch;

const PROBE: &str = "platform::windows::container::tests::contained_probe";
/// Marks where the probe's own arguments start among the test harness's filters.
const MARK: &str = "container-probe";
const OPENER: &str = "platform::windows::container::tests::open_probe";
/// Marks the profile name [`open_probe`] opens.
const OPEN_MARK: &str = "open-probe";
/// The five variables a contained child gets, and nothing else.
const ENVIRONMENT: [&str; 5] = ["LOCALAPPDATA", "SystemRoot", "TEMP", "TMP", "windir"];

/// `ERROR_SHARING_VIOLATION`: someone else has the file.
const SHARED: i32 = 32;

/// Enough for the probe in a capped job.
const CAP: usize = 256 * 1024 * 1024;

static NEXT: AtomicU32 = AtomicU32::new(0);

mod clipboard;

/// A profile of this test's own, deleted when it drops, so a failed test leaves none behind. The
/// container goes first: the profile can't be deleted while it's in use.
struct Profile {
    container: Container,
    name: Name,
}

/// A test profile's name, which deletes the profile when it drops.
struct Name(String);

impl Profile {
    fn new() -> Self {
        let name = format!(
            "KumochiTest.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let container = Container::open(&name).expect("the profile opens");
        Self {
            container,
            name: Name(name),
        }
    }
}

impl Drop for Name {
    fn drop(&mut self) {
        let deleted = Container::delete(&self.0);
        assert!(
            deleted.is_ok() || std::thread::panicking(),
            "profile {} wasn't deleted",
            self.0
        );
    }
}

fn exe() -> PathBuf {
    std::env::current_exe().expect("test executable")
}

/// Runs the probe in `container` with `mode` and returns its report lines.
fn probe(container: &Container, mode: &str) -> Vec<String> {
    probe_in(&[&Job::new().expect("job")], Some(container), mode)
}

/// [`probe`] in `jobs`, outermost first, and uncontained without a `container`.
fn probe_in(jobs: &[&Job], container: Option<&Container>, mode: &str) -> Vec<String> {
    let arg = format!("--exact {PROBE} --ignored --nocapture -q --test-threads=1 {MARK} {mode}");
    let (process, pipes) = match container {
        Some(container) => Job::spawn_contained(&exe(), &arg, jobs, container),
        None => Job::spawn_piped(&exe(), &arg, jobs),
    }
    .expect("the probe starts");
    drop(pipes.stdin);
    let mut stdout = pipes.stdout;
    let (done, ended) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        if stdout.read_to_string(&mut text).is_ok() {
            done.send(text).unwrap_or_default();
        }
    });
    let text = ended
        .recv_timeout(Duration::from_secs(30))
        .expect("the probe reports and ends");
    jobs[0].terminate().expect("the job ends");
    drop(process);
    text.lines()
        .filter(|line| {
            [
                "ENV ",
                "FOLDER ",
                "TOKEN ",
                "CONNECT ",
                "RESOLVE ",
                "CLIPBOARD ",
                "FAILURES ",
                "SHUTDOWN ",
            ]
            .iter()
            .any(|p| line.starts_with(p))
        })
        .map(str::to_owned)
        .collect()
}

/// The probe's line starting with `prefix`.
fn line<'a>(lines: &'a [String], prefix: &str) -> &'a str {
    lines
        .iter()
        .find(|line| line.starts_with(prefix))
        .unwrap_or_else(|| panic!("no {prefix} line in {lines:?}"))
}

#[test]
#[ignore = "only runs as the container tests' child"]
fn contained_probe() {
    let args: Vec<String> = std::env::args().collect();
    let Some(at) = args.iter().position(|arg| arg == MARK) else {
        return;
    };
    let mut out = String::new();
    for (name, value) in std::env::vars_os() {
        writeln!(out, "ENV {}={}", name.display(), value.display()).expect("a String takes writes");
    }
    let folder = std::env::current_dir().expect("a working folder");
    writeln!(out, "FOLDER {}", folder.display()).expect("a String takes writes");
    writeln!(
        out,
        "TOKEN appcontainer={} capabilities={}",
        token(TokenIsAppContainer),
        token(TokenCapabilities)
    )
    .expect("a String takes writes");
    let outcome = |result: io::Result<()>| match result {
        Ok(()) => "ok".to_owned(),
        Err(error) => format!("{:?} {:?}", error.kind(), error.raw_os_error()),
    };
    match (args[at + 1].as_str(), args[at + 2].as_str()) {
        ("voice", _) => {
            use windows_sys::Win32::System::Threading::GetProcessShutdownParameters;

            crate::voice_gpu::serve().expect("the voice worker serves until EOF");
            let (mut level, mut flags) = (0, 0);
            // SAFETY: both outputs point to writable words in this process.
            let read = unsafe { GetProcessShutdownParameters(&raw mut level, &raw mut flags) };
            assert_ne!(read, 0);
            writeln!(out, "SHUTDOWN {level}")
        }
        ("failures", _) => {
            crate::platform::quiet_failures();
            // SAFETY: reads this process's error mode.
            let mode = unsafe { GetErrorMode() };
            // SAFETY: the pseudo handle needs no closing.
            let process = unsafe { GetCurrentProcess() };
            let mut flags = 0;
            // SAFETY: `process` is this process's pseudo handle and `flags` is writable.
            let read = unsafe { WerGetFlags(process, &raw mut flags) };
            writeln!(out, "FAILURES mode={mode:#x} read={read} flags={flags:#x}")
        }
        ("connect", address) => {
            let address = address.parse().expect("an address");
            let connected = TcpStream::connect_timeout(&address, Duration::from_secs(2));
            writeln!(out, "CONNECT {}", outcome(connected.map(drop)))
        }
        ("resolve", host) => {
            let resolved = (host, 443).to_socket_addrs();
            writeln!(out, "RESOLVE {}", outcome(resolved.map(drop)))
        }
        ("clipboard", expected) => {
            let [windowless, in_front] = clipboard::attempts(expected);
            writeln!(out, "CLIPBOARD {windowless}\nCLIPBOARD {in_front}")
        }
        ("token", _) => Ok(()),
        ("wait", _) => {
            io::stdin().read_to_end(&mut Vec::new()).expect("stdin");
            Ok(())
        }
        _ => panic!("an unknown probe mode"),
    }
    .expect("a String takes writes");
    let mut stdout = io::stdout();
    stdout.write_all(out.as_bytes()).expect("stdout");
    stdout.flush().expect("flush");
}

/// The first 32 bits of this process's token information `class`: a flag, or a group count.
fn token(class: TOKEN_INFORMATION_CLASS) -> u32 {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle needs no closing.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: `process` is this process's pseudo handle and `token` is writable.
    let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) };
    assert_ne!(opened, 0, "the token opens");
    let mut buffer = [0_u64; 64];
    let mut len = 0;
    // SAFETY: `buffer` is writable for its whole size, which is passed.
    let read = unsafe {
        GetTokenInformation(
            token,
            class,
            buffer.as_mut_ptr().cast(),
            u32::try_from(size_of_val(&buffer)).expect("small"),
            &raw mut len,
        )
    };
    // SAFETY: `token` was opened above and is closed once.
    unsafe { CloseHandle(token) };
    assert_ne!(read, 0, "the token information reads");
    u32::try_from(buffer[0] & u64::from(u32::MAX)).expect("masked to 32 bits")
}

/// A contained child has no capabilities and only its five variables, and a loopback listener
/// sees nothing from it while the brain's own connection gets through.
#[test]
fn a_contained_child_has_no_capabilities_its_own_environment_and_no_loopback() {
    let profile = Profile::new();
    profile
        .container
        .grant_file(&exe())
        .expect("the test binary granted");
    let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let address = listener.local_addr().expect("its address");
    let lines = probe(&profile.container, &format!("connect {address}"));
    let names: BTreeSet<_> = lines
        .iter()
        .filter_map(|line| {
            line.strip_prefix("ENV ")?
                .split_once('=')
                .map(|(name, _)| name)
        })
        .collect();
    assert_eq!(names, BTreeSet::from(ENVIRONMENT));
    let own = profile.container.folder().display().to_string();
    assert_eq!(
        ["LOCALAPPDATA", "TEMP", "TMP"].map(|name| line(&lines, &format!("ENV {name}="))),
        [
            format!("ENV LOCALAPPDATA={own}"),
            format!("ENV TEMP={own}\\Temp"),
            format!("ENV TMP={own}\\Temp"),
        ]
    );
    let system = PathBuf::from(std::env::var_os("SystemRoot").expect("Windows")).join("System32");
    let folder = line(&lines, "FOLDER ").trim_start_matches("FOLDER ");
    assert!(
        folder.eq_ignore_ascii_case(&system.display().to_string()),
        "started in {folder}"
    );
    assert_eq!(
        line(&lines, "TOKEN "),
        "TOKEN appcontainer=1 capabilities=0"
    );
    assert_eq!(line(&lines, "CONNECT "), "CONNECT TimedOut None");
    assert_eq!(
        listener.accept().map(drop).map_err(|error| error.kind()),
        Err(io::ErrorKind::WouldBlock)
    );
    TcpStream::connect(address).expect("the brain's own connection");
}

#[test]
fn a_contained_voice_worker_outlives_an_ordinary_app_that_refuses_sign_out() {
    let profile = Profile::new();
    profile.container.grant_file(&exe()).expect("granted");
    let outer = Job::new().expect("helpers");
    let voice = Job::limited(1).expect("voice");
    let lines = probe_in(&[&outer, &voice], Some(&profile.container), "voice only");
    let level: u32 = line(&lines, "SHUTDOWN ")["SHUTDOWN ".len()..]
        .parse()
        .expect("shutdown level");
    assert!(level < 0x280, "worker still at {level:#x}");
}

/// Contained in a capped job, as the sealing and drawing workers are, a process can still ask not to
/// be reported (`SEM_FAILCRITICALERRORS`, `SEM_NOGPFAULTERRORBOX`) and to have its heap left out
/// (`WER_FAULT_REPORTING_FLAG_NOHEAP`). It reads the settings back; it shows nothing of what a
/// report holds. Mutations: either call left out of `quiet_failures`.
#[test]
fn a_contained_child_keeps_its_crash_report_settings() {
    let profile = Profile::new();
    profile
        .container
        .grant_file(&exe())
        .expect("the test binary granted");
    let capped = Job::capped(4, CAP).expect("the capped job");
    let lines = probe_in(&[&capped], Some(&profile.container), "failures only");
    assert_eq!(
        line(&lines, "FAILURES "),
        "FAILURES mode=0x3 read=0 flags=0x1"
    );
}

/// The shell can itself be in a job, such as a terminal's, so the job that denies the desktop has
/// to work inside another. Windows refuses that only when the outer job restricts the desktop too,
/// and then no process is left.
#[test]
fn a_capped_job_starts_a_contained_child_inside_another_job() {
    let profile = Profile::new();
    profile
        .container
        .grant_file(&exe())
        .expect("the test binary granted");
    let outer = Job::new().expect("the outer job");
    let capped = Job::capped(4, CAP).expect("the capped job");
    assert!(capped.denies_desktop().expect("the query"));
    let lines = probe_in(&[&outer, &capped], Some(&profile.container), "token only");
    assert_eq!(
        line(&lines, "TOKEN "),
        "TOKEN appcontainer=1 capabilities=0"
    );
    let outer = Job::capped(4, CAP).expect("an outer job with its own restrictions");
    let capped = Job::capped(4, CAP).expect("the capped job");
    let arg = format!("--exact {PROBE} --ignored");
    let refused = Job::spawn_contained(&exe(), &arg, &[&outer, &capped], &profile.container);
    assert_eq!(
        refused.map(drop).map_err(|error| error.raw_os_error()),
        Err(Some(ERROR_NOT_SUPPORTED.cast_signed()))
    );
    // The refused start can count in the outer job for a moment while Windows takes it down.
    let until = Instant::now() + Duration::from_secs(5);
    while outer.active_processes().expect("the query") > 0 {
        assert!(Instant::now() < until, "a process stayed in the outer job");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A child reads a value off the clipboard, and Windows denies it to the same child in a capped
/// job: contained or not, with the job alone or inside another, windowless or in front. What the
/// container allows by itself is printed. Windows Server denies some children the opening, which
/// can't be told from another app keeping the clipboard open, so the last line counts only the
/// capped children denied the read itself, and in front only those whose window was there then.
/// CI's Windows 11 job requires all four of each.
/// Mutation: the capped job sets no restrictions.
#[test]
#[ignore = "replaces this session's clipboard and takes its front: cargo test -p kumochi-brain --lib -- --ignored a_capped_job_keeps_the_clipboard"]
fn a_capped_job_keeps_the_clipboard_from_its_child() {
    let profile = Profile::new();
    profile
        .container
        .grant_file(&exe())
        .expect("the test binary granted");
    let contained = Some(&profile.container);
    let value = format!("synthetic-{}", std::process::id());
    let _held = clipboard::Held::new(&value);
    let front = clipboard::Front::new().expect("a window");
    let read = |jobs: &[&Job], container| {
        let own = front.take();
        let mut lines = probe_in(jobs, container, &format!("clipboard {value}"));
        lines.retain(|line| line.starts_with("CLIPBOARD "));
        println!("this test in front: {own}; its child: {lines:?}");
        assert_eq!(lines.len(), 2);
        lines
    };
    let limited = || Job::limited(4).expect("a job");
    let capped = || Job::capped(4, CAP).expect("a capped job");
    println!("no container, no restrictions");
    let open = read(&[&limited()], None);
    assert_eq!(open[0], "CLIPBOARD windowless read");
    println!("contained, no restrictions");
    read(&[&limited()], contained);
    let denied =
        |line: &str, how: &str, step: &str| line == format!("CLIPBOARD {how} denied at {step}");
    let (mut windowless, mut in_front) = (0, 0);
    for container in [None, contained] {
        println!("capped, contained: {}", container.is_some());
        let alone = read(&[&capped()], container);
        let nested = read(&[&limited(), &capped()], container);
        for lines in [alone, nested] {
            let either = |line, how| denied(line, how, "open") || denied(line, how, "read");
            assert!(either(&lines[0], "windowless"), "{lines:?}");
            assert!(
                either(&lines[1], "front=true") || either(&lines[1], "front=false"),
                "{lines:?}"
            );
            windowless += u32::from(denied(&lines[0], "windowless", "read"));
            in_front += u32::from(denied(&lines[1], "front=true", "read"));
        }
    }
    println!(
        "capped children denied the read: {windowless} of 4 windowless, {in_front} of 4 in front"
    );
}

/// A grant is read and run, inherited by what the folder holds, and the chain check still holds
/// the folder.
#[test]
fn a_grant_is_read_and_run_inherited_and_passes_the_chain_check() {
    let profile = Profile::new();
    let scratch = Scratch::trusted("container-grant");
    std::fs::create_dir_all(scratch.dir()).expect("a folder");
    let file = scratch.dir().join("weights");
    std::fs::write(&file, b"w").expect("a file");
    profile
        .container
        .grant_folder(scratch.dir())
        .expect("granted");
    let ours = |path: &std::path::Path| {
        dacl_entries(path)
            .into_iter()
            .filter(|entry| entry.sid.starts_with("S-1-15-2-"))
            .map(|entry| (entry.allow, entry.flags, entry.inherited, entry.rights))
            .collect::<Vec<_>>()
    };
    assert_eq!(ours(scratch.dir()), [(true, 0x3, false, 0x0012_00A9)]);
    assert_eq!(ours(&file), [(true, 0, true, 0x0012_00A9)]);
    hold_chain(&file).expect("the chain check holds a granted folder");
    profile
        .container
        .grant_folder(scratch.dir())
        .expect("granted again");
    profile
        .container
        .grant_file(&file)
        .expect("the file granted");
    assert_eq!(ours(scratch.dir()), [(true, 0x3, false, 0x0012_00A9)]);
    assert_eq!(
        ours(&file),
        [(true, 0, false, 0x0012_00A9), (true, 0, true, 0x0012_00A9)]
    );
}

#[expect(
    clippy::disallowed_methods,
    reason = "this test runs mklink as an owned child under the shared spawn lock"
)]
fn junction(link: &std::path::Path, target: &std::path::Path) {
    let _spawning = crate::platform::spawn_lock();
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("mklink runs");
    assert!(status.success(), "the junction is made");
}

/// A junction the container left in its folder is deleted as itself: what it points at survives
/// the profile's delete. `DeleteAppContainerProfile` alone didn't follow it either, so this can't
/// tell the emptying from that delete: the emptying is a second guard.
#[test]
fn a_profiles_delete_never_follows_a_junction_in_its_folder() {
    let profile = Profile::new();
    let scratch = Scratch::trusted("container-junction");
    let canary = scratch.dir().join("canary");
    std::fs::create_dir_all(&canary).expect("a canary folder");
    std::fs::write(canary.join("keep"), b"keep").expect("a canary file");
    let folder = profile.container.folder().to_owned();
    let link = folder.join("link");
    junction(&link, &canary);
    assert!(
        link.join("keep").is_file(),
        "the junction reaches the canary"
    );
    let Profile { container, name } = profile;
    drop(container);
    Container::delete(&name.0).expect("deleted");
    assert!(!folder.exists());
    assert_eq!(
        std::fs::read(canary.join("keep")).expect("the canary"),
        b"keep"
    );
}

/// Opening an existing profile gives its SID and folder again; deleting it removes the folder,
/// and a second delete finds nothing to do.
#[test]
fn a_profile_reopens_and_its_delete_removes_its_folder() {
    let Profile { container, name } = Profile::new();
    let again = Container::open(&name.0).expect("reopened");
    assert_eq!(again, container, "the same SID and folder");
    let folder = container.folder().to_owned();
    assert!(folder.is_dir());
    drop((container, again));
    Container::delete(&name.0).expect("deleted");
    assert!(!folder.exists());
    Container::delete(&name.0).expect("deleted twice");
}

/// The file that says who uses the profile `name`.
fn use_file(name: &str) -> PathBuf {
    crate::platform::windows::local_app_data()
        .expect("local app data")
        .join(format!("{name}.in-use"))
}

/// A profile stays whole while anything uses it: a start that has only opened it, then a worker
/// whose starter has let go of everything but its job, as a lost shell's does until Windows ends
/// it. Once that worker has ended the delete goes through, and leaves no use file behind.
/// Mutations: the worker doesn't inherit the use; the claim shares its file.
#[test]
fn a_profile_isnt_deleted_while_a_worker_or_a_start_uses_it() {
    let Profile { container, name } = Profile::new();
    let folder = container.folder().to_owned();
    let kept = folder.join("kept");
    std::fs::write(&kept, b"kept").expect("a file in the profile's folder");
    let refused = |by: &str| {
        let error = Container::delete(&name.0).expect_err(by);
        assert_eq!(error.raw_os_error(), Some(SHARED), "{by}");
        assert!(kept.is_file(), "{by} keeps the profile whole");
    };
    refused("an open container");
    container
        .grant_file(&exe())
        .expect("the test binary granted");
    let job = Job::new().expect("job");
    let arg = format!("--exact {PROBE} --ignored --nocapture -q --test-threads=1 {MARK} wait only");
    let (worker, pipes) =
        Job::spawn_contained(&exe(), &arg, &[&job], &container).expect("the worker starts");
    drop(container);
    refused("a running worker");
    assert!(
        !worker.exits_within(Duration::ZERO).expect("the query"),
        "the worker ran throughout"
    );
    job.terminate().expect("the job ends");
    drop(pipes);
    Container::delete(&name.0).expect("deleted once the worker has ended");
    assert!(!folder.exists());
    assert!(!use_file(&name.0).exists());
}

/// A start waits for a delete under way, whichever process or session it's in, then makes the
/// profile again. Mutation: a start doesn't take the use.
#[test]
fn a_start_waits_out_a_delete_under_way() {
    let Profile { container, name } = Profile::new();
    drop(container);
    let claimed = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(use_file(&name.0))
        .expect("the file alone, as a delete has it");
    let error = Container::open(&name.0)
        .map(drop)
        .expect_err("a delete is under way");
    assert_eq!(error.raw_os_error(), Some(SHARED));
    drop(claimed);
    drop(Container::open(&name.0).expect("opened after it"));
}

#[test]
fn a_profile_opened_from_several_threads_at_once_opens_in_each() {
    let name = format!(
        "KumochiTest.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let opened: Vec<io::Result<Container>> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| Container::open(&name)))
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("the open returns"))
            .collect()
    });
    let codes: Vec<_> = opened
        .iter()
        .map(|open| open.as_ref().map(drop).map_err(io::Error::raw_os_error))
        .collect();
    let same = opened
        .windows(2)
        .all(|pair| pair[0].as_ref().ok() == pair[1].as_ref().ok());
    drop(opened);
    let deleted = Container::delete(&name);
    assert_eq!(codes, vec![Ok(()); 8]);
    assert!(same);
    deleted.expect("deleted");
}

#[test]
#[ignore = "only runs as the profile test's child"]
fn open_probe() {
    let args: Vec<String> = std::env::args().collect();
    let Some(at) = args.iter().position(|arg| arg == OPEN_MARK) else {
        return;
    };
    let mut stdout = io::stdout();
    stdout.write_all(b"READY\n").expect("stdout");
    stdout.flush().expect("flush");
    io::stdin().read_exact(&mut [0]).expect("the start signal");
    let opened = Container::open_noting(&args[at + 1], &mut |step, code| {
        println!("RETRIED {step} {code:#010x}");
    });
    // A program every container may run already, so nothing is granted. Windows refuses the start
    // with "file not found" when the profile is only partly made.
    let started = opened.and_then(|container| {
        let root = std::env::var_os("SystemRoot").expect("the Windows folder");
        let program = PathBuf::from(root).join(r"System32\cmd.exe");
        let job = Job::new()?;
        Job::spawn_contained(&program, "/c exit", &[&job], &container)
    });
    println!(
        "STARTED {:?}",
        started.map(drop).map_err(|error| error.raw_os_error())
    );
}

/// Six processes, each ready and then started together by one signal, open one fresh profile at
/// once, in each of four rounds. Each must open it and start a worker in it. The half-made answers
/// they tried again after go straight to stderr, past the harness's capture, so a passing run
/// shows which ones the OS gives; a wait for another process's turn isn't one.
/// Mutation: an open doesn't take the lock.
#[test]
fn a_profile_opened_by_several_processes_at_once_starts_a_worker_in_each() {
    for _ in 0..4 {
        let name = format!(
            "KumochiTest.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let job = Job::new().expect("job");
        let arg = format!(
            "--exact {OPENER} --ignored --nocapture -q --test-threads=1 {OPEN_MARK} {name}"
        );
        let mut children: Vec<_> = (0..6)
            .map(|_| {
                let (process, pipes) = Job::spawn_piped(&exe(), &arg, &[&job]).expect("a start");
                (process, pipes.stdin, BufReader::new(pipes.stdout))
            })
            .collect();
        for (_, _, stdout) in &mut children {
            let mut line = String::new();
            while line.trim_end() != "READY" {
                line.clear();
                let read = stdout.read_line(&mut line).expect("the child's ready line");
                assert_ne!(read, 0, "the child ended before it was ready");
            }
        }
        for (_, stdin, _) in &mut children {
            stdin.write_all(&[1]).expect("the start signal");
        }
        let reports: Vec<String> = children
            .into_iter()
            .map(|(_process, stdin, mut stdout)| {
                drop(stdin);
                let mut text = String::new();
                stdout
                    .read_to_string(&mut text)
                    .expect("the child's report");
                text
            })
            .collect();
        let deleted = Container::delete(&name);
        let mut stderr = io::stderr();
        for retried in reports.iter().flat_map(|text| text.lines()) {
            if retried.starts_with("RETRIED ") && !retried.starts_with("RETRIED use ") {
                writeln!(stderr, "{retried}").expect("stderr");
            }
        }
        let started: Vec<&str> = reports
            .iter()
            .map(|text| {
                let line = text.lines().find(|line| line.starts_with("STARTED "));
                line.unwrap_or("no report")
            })
            .collect();
        assert_eq!(started, vec!["STARTED Ok(())"; 6]);
        deleted.expect("deleted");
    }
}

/// Run by hand on a quiet machine: it touches the network.
#[test]
#[ignore = "touches the network; run by hand on a quiet machine"]
fn a_contained_child_cant_connect_out() {
    let profile = Profile::new();
    profile
        .container
        .grant_file(&exe())
        .expect("the test binary granted");
    let outside = "1.1.1.1:443".parse().expect("an address");
    TcpStream::connect_timeout(&outside, Duration::from_secs(3))
        .expect("the brain's own connection");
    let lines = probe(&profile.container, "connect 1.1.1.1:443");
    assert_eq!(
        line(&lines, "CONNECT "),
        "CONNECT PermissionDenied Some(10013)"
    );
}

/// Run by hand on a quiet machine: it touches the network.
#[test]
#[ignore = "touches the network; run by hand on a quiet machine"]
fn a_contained_child_cant_resolve_names() {
    let profile = Profile::new();
    profile
        .container
        .grant_file(&exe())
        .expect("the test binary granted");
    ("example.com", 443)
        .to_socket_addrs()
        .expect("the brain's own lookup");
    let lines = probe(&profile.container, "resolve example.com");
    assert_eq!(
        line(&lines, "RESOLVE "),
        "RESOLVE Uncategorized Some(11001)"
    );
}

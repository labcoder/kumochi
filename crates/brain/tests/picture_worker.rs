//! The hosted Mac checks App Sandbox on a fresh account, never a developer's Library.
#![cfg(all(target_os = "macos", debug_assertions))]

#[path = "picture_worker/lifecycle.rs"]
mod lifecycle;
#[path = "../../../tests/support/platform/mac_exit.rs"]
#[expect(unsafe_code, reason = "register and observe the exact helper's exit")]
mod mac_exit;
#[path = "../../../tests/support/mac_group.rs"]
mod mac_group;
#[path = "picture_worker/platform.rs"]
mod platform;
#[path = "../../../tests/support/scratch.rs"]
#[expect(
    clippy::print_stderr,
    reason = "the shared fixture reports cleanup failures during unwind"
)]
mod scratch;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use kumochi_attach_seal::worker as seal;
use kumochi_protocol::constants::{
    AppleIds, PICTURE_EXE, ProductIdentity, SEAL_WORKER_ARG, SVG_WORKER_ARG,
};
use kumochi_svg_draw::{Fit, exchange};
use mac_group::Group;
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

const DEADLINE: Duration = Duration::from_secs(15);
const ID: &str = AppleIds::DEV.picture;

fn disposable_host() -> bool {
    std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
        && std::env::var("PICTURE_TEST_HOST").as_deref() == Ok("github-hosted")
}

#[test]
#[ignore = "creates an App Sandbox container; only GitHub's disposable macOS runner may run the picture_worker command in macos.yml"]
fn only_the_restricted_picture_helper_can_read_a_request() {
    if !disposable_host() {
        eprintln!("skipped: the picture helper needs a disposable GitHub-hosted Mac");
        return;
    }
    assert_eq!(ProductIdentity::ACTIVE, ProductIdentity::DEV);
    let home = PathBuf::from(std::env::var_os("HOME").expect("runner home"));
    assert!(home.is_absolute());
    let container = home.join("Library/Containers").join(ID);
    assert!(
        !container.try_exists().expect("new runner"),
        "need a fresh container"
    );
    let staging = scratch::dir("picture-helper");
    let bare = sign(&staging.join("bare"), ID, None);
    let entitlement =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/picture/picture.entitlements");
    let helper = sign(&staging.join("restricted"), ID, Some(&entitlement));
    let other = sign(
        &staging.join("other"),
        &format!("{ID}.other"),
        Some(&entitlement),
    );
    let extra = staging.join("extra.entitlements");
    fs::write(
        &extra,
        r#"<plist version="1.0"><dict>
        <key>com.apple.security.app-sandbox</key><true/>
        <key>com.apple.security.files.user-selected.read-only</key><true/>
    </dict></plist>"#,
    )
    .unwrap();
    let extra = sign(&staging.join("extra"), ID, Some(&extra));
    let fit = Fit::new([48, 20], 1.0).unwrap();
    let mut svg = Vec::new();
    exchange::write_request(&mut svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="20"><rect width="10" height="10"/><text x="16" y="16" font-size="12">Hi</text></svg>"#, fit).unwrap();
    let image = png_request();
    let requests = [(SVG_WORKER_ARG, &svg), (SEAL_WORKER_ARG, &image)];
    for (role, request) in requests {
        refuses_unread(&bare, role, request, 76);
    }
    assert!(!container.try_exists().expect("unentitled helper"));
    for (role, request) in requests {
        refuses_unread(&other, role, request, 75);
        refuses_unread(&extra, role, request, 76);
    }
    lifecycle::parent_loss(&staging, &helper, &image);
    println!("picture parent exit verified with writer open; inherited lock blocked then released");
    lifecycle::cpu_limit(&helper, &svg, fit);
    println!("picture busy drawing ended by SIGXCPU");
    let reply = serve(&helper, SVG_WORKER_ARG, &svg);
    let picture = exchange::read_reply(&mut &reply[..], fit).unwrap().unwrap();
    assert_eq!(picture.size(), [48, 20]);
    assert_eq!(picture.rgba()[3], 255);
    assert!(
        picture
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .any(|(i, p)| i % 48 >= 16 && p[3] != 0),
        "missing text"
    );
    let reply = serve(&helper, SEAL_WORKER_ARG, &image);
    let sealed = seal::read_reply(&mut &reply[..], seal::Fit::Default)
        .unwrap()
        .unwrap();
    assert_eq!(sealed.size(), [8, 6]);
    assert_eq!(
        image::guess_format(sealed.jpeg()).unwrap(),
        image::ImageFormat::Jpeg
    );
    check_restrictions(&helper, &home);
    println!("picture containment verified");
}

fn check_restrictions(helper: &Path, home: &Path) {
    let outside = scratch::Scratch::under(home, "picture-private");
    fs::set_permissions(outside.path(), fs::Permissions::from_mode(0o700))
        .expect("private test folder");
    fs::write(outside.join("private"), b"private").expect("private test file");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("ordinary bind");
    let port = listener.local_addr().expect("loopback address").port();
    let control = platform::access(&outside, port).expect("ordinary controls");
    listener.set_nonblocking(true).expect("nonblocking accept");
    drop(listener.accept().expect("control connection"));
    fs::remove_file(outside.join("new")).expect("control created outside file");
    let mut command = worker(helper, platform::CHECK);
    command
        .arg(outside.path())
        .arg(port.to_string())
        .stdin(Stdio::null());
    let (mut group, out, _) = Group::spawn(&mut command).expect("launch restricted helper");
    let checked = response(&mut group, out.expect("stdout"), Instant::now() + DEADLINE);
    let mut restricted: BTreeMap<String, i32> =
        serde_json::from_slice(&checked).expect("restriction results");
    assert_eq!(
        restricted.remove("raise"),
        Some(libc::EPERM),
        "raising RLIMIT_NPROC"
    );
    let reported = restricted.keys().map(String::as_str);
    assert!(control.keys().copied().eq(reported), "missing operation");
    for name in ["read", "write", "create", "connect", "fork", "spawn"] {
        assert_eq!(control[name], 0, "{name}: outside control failed");
        let expected = match name {
            "fork" | "spawn" => libc::EAGAIN,
            _ => libc::EPERM,
        };
        assert_eq!(restricted[name], expected, "{name}: wrong denial");
    }
    assert!(
        !outside.join("new").try_exists().expect("check creation"),
        "helper created a file"
    );
    assert_eq!(
        listener.accept().expect_err("helper connected").kind(),
        io::ErrorKind::WouldBlock,
        "listener must still be usable"
    );
}

fn png_request() -> Vec<u8> {
    let mut png = io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(8, 6, image::Rgb([13, 80, 130]))
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("synthetic PNG");
    let mut request = Vec::new();
    seal::write_request(&mut request, seal::Fit::Default, png.get_ref()).expect("seal request");
    request
}

fn sign(root: &Path, id: &str, entitlements: Option<&Path>) -> PathBuf {
    let app = root.join(format!("{PICTURE_EXE}.app"));
    let contents = app.join("Contents");
    let executable = contents.join("MacOS").join(PICTURE_EXE);
    fs::create_dir_all(contents.join("MacOS")).expect("fresh bundle");
    let built = Path::new(env!("CARGO_BIN_EXE_kumochi-picture"));
    assert!(built.ends_with(PICTURE_EXE), "wrong Cargo helper name");
    fs::copy(built, &executable).expect("copy the same Cargo binary");
    fs::write(
        contents.join("Info.plist"),
        format!(
            r#"<plist version="1.0"><dict>
        <key>CFBundleIdentifier</key><string>{id}</string>
        <key>CFBundleExecutable</key><string>{PICTURE_EXE}</string>
        <key>CFBundlePackageType</key><string>APPL</string>
        <key>LSBackgroundOnly</key><true/>
    </dict></plist>"#
        ),
    )
    .expect("bundle metadata");
    let mut command = Command::new("/usr/bin/codesign");
    command.args([
        "--force",
        "--timestamp=none",
        "--options",
        "runtime",
        "--sign",
        "-",
        "--identifier",
        id,
    ]);
    if let Some(path) = entitlements {
        command.arg("--entitlements").arg(path);
    }
    let (mut group, _, _) =
        Group::spawn(command.arg(&app).stdin(Stdio::null()).stderr(Stdio::null()))
            .expect("start codesign");
    group
        .finish(Instant::now() + DEADLINE, || Ok(()))
        .expect("ad-hoc signature");
    executable
}

fn worker(exe: &Path, role: &str) -> Command {
    let mut command = Command::new(exe);
    command
        .arg(role)
        .env_clear()
        .current_dir("/")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

fn queued(request: &[u8]) -> io::PipeReader {
    let (reader, mut writer) = io::pipe().expect("input pipe");
    writer
        .write_all(request)
        .expect("queue a whole valid request");
    reader
}

fn refuses_unread(exe: &Path, role: &str, request: &[u8], expected: i32) {
    let mut reader = queued(request);
    let (group, out, _) =
        Group::spawn(worker(exe, role).stdin(reader.try_clone().expect("keep a reader")))
            .expect("launch copy that must refuse");
    let status = group
        .observe_exit(Instant::now() + DEADLINE)
        .expect("timely exit");
    assert_eq!(
        status.exit_status(),
        Some(expected),
        "helper did not explicitly refuse"
    );
    let id = group.id();
    drop(group);
    assert!(
        matches!(
            rustix::process::waitpid(Some(id), rustix::process::WaitOptions::NOHANG),
            Err(rustix::io::Errno::CHILD)
        ),
        "the refused helper must be reaped"
    );
    assert!(
        bytes(out.expect("stdout"))
            .expect("read until EOF")
            .is_empty(),
        "unrestricted helper replied"
    );
    let mut untouched = Vec::new();
    reader
        .read_to_end(&mut untouched)
        .expect("check the original pipe");
    assert!(
        untouched == request,
        "helper consumed input outside its sandbox"
    );
}

fn serve(exe: &Path, role: &str, request: &[u8]) -> Vec<u8> {
    let by = Instant::now() + DEADLINE;
    let (mut group, out, _) =
        Group::spawn(worker(exe, role).stdin(queued(request))).expect("launch sandboxed copy");
    response(&mut group, out.expect("stdout"), by)
}

fn response(group: &mut Group, out: ChildStdout, by: Instant) -> Vec<u8> {
    group
        .finish(by, || bytes(out))
        .expect("one timely reply and a clean exit")
}

fn bytes(out: ChildStdout) -> io::Result<Vec<u8>> {
    fcntl_setfl(&out, fcntl_getfl(&out)? | OFlags::NONBLOCK)?;
    let mut reply = Vec::new();
    let mut bounded = out.take(4096);
    bounded.read_to_end(&mut reply)?;
    if bounded.limit() == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(reply)
}

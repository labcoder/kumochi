//! The hosted Mac checks App Sandbox on a fresh account, never a developer's Library.
#![cfg(all(target_os = "macos", debug_assertions))]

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
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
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

#[test]
#[ignore = "creates an App Sandbox container; only GitHub's disposable macOS runner may run the picture_worker command in macos.yml"]
fn only_the_restricted_picture_helper_can_read_a_request() {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        || std::env::var("PICTURE_TEST_HOST").as_deref() != Ok("github-hosted")
    {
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
    let bare = sign(&staging.join("bare"), None);
    let entitlement =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/picture/picture.entitlements");
    let helper = sign(&staging.join("restricted"), Some(&entitlement));
    let fit = Fit::new([48, 20], 1.0).unwrap();
    let mut svg = Vec::new();
    exchange::write_request(&mut svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="20"><rect width="10" height="10"/><text x="16" y="16" font-size="12">Hi</text></svg>"#, fit).unwrap();
    let image = png_request();
    for (role, request) in [(SVG_WORKER_ARG, &svg), (SEAL_WORKER_ARG, &image)] {
        refuses_unread(&bare, role, request);
    }
    assert!(!container.try_exists().expect("unentitled helper"));
    for start in 1..=2 {
        let (reply, elapsed) = serve(&helper, SVG_WORKER_ARG, &svg);
        println!(
            "picture start {start}: {} us from spawn to ready",
            elapsed.as_micros()
        );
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
    }
    let (reply, _) = serve(&helper, SEAL_WORKER_ARG, &image);
    let sealed = seal::read_reply(&mut &reply[..], seal::Fit::Default)
        .unwrap()
        .unwrap();
    assert_eq!(sealed.size(), [8, 6]);
    assert_eq!(
        image::guess_format(sealed.jpeg()).unwrap(),
        image::ImageFormat::Jpeg
    );
    let outside = scratch::Scratch::under(&home, "picture-private");
    fs::set_permissions(outside.path(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(outside.join("private"), b"private").unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let control = platform::access(&outside, port).unwrap();
    println!("outside sandbox: {control:?}");
    listener.set_nonblocking(true).unwrap();
    drop(listener.accept().expect("control connection"));
    fs::remove_file(outside.join("new")).expect("control created outside file");
    let mut command = worker(&helper, platform::CHECK);
    command
        .arg(outside.path())
        .arg(port.to_string())
        .stdin(Stdio::null());
    let (mut group, out, _) = Group::spawn(&mut command).unwrap();
    let checked = response(&mut group, out.unwrap(), Instant::now() + DEADLINE);
    let restricted: BTreeMap<String, i32> = serde_json::from_slice(&checked).unwrap();
    println!("inside sandbox: {restricted:?}");
    let mut inventory = Inventory::default();
    inventory
        .visit(&container, &container)
        .expect("inspect the new container without following links");
    println!("picture container: {inventory:?}");
    let reported = restricted.keys().map(String::as_str);
    assert!(control.keys().copied().eq(reported), "missing operation");
    for name in ["read", "write", "create", "connect", "fork", "spawn"] {
        assert_eq!(control[name], 0, "{name}: outside control failed");
        let code = restricted[name];
        assert!(
            matches!(code, libc::EPERM | libc::EACCES)
                || (matches!(name, "fork" | "spawn") && code == libc::EAGAIN),
            "{name}: expected denial, got {code}"
        );
    }
    assert!(!outside.join("new").try_exists().unwrap());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    println!("picture containment verified");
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

fn sign(root: &Path, entitlements: Option<&Path>) -> PathBuf {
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
        <key>CFBundleIdentifier</key><string>{ID}</string>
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
        "--sign",
        "-",
        "--identifier",
        ID,
    ]);
    if let Some(path) = entitlements {
        command.arg("--entitlements").arg(path);
    }
    let (mut group, _, _) =
        Group::spawn(command.arg(&app).stdin(Stdio::null())).expect("start codesign");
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

fn refuses_unread(exe: &Path, role: &str, request: &[u8]) {
    let (mut reader, mut writer) = io::pipe().expect("input pipe");
    writer
        .write_all(request)
        .expect("queue a whole valid request");
    drop(writer);
    let (group, out, _) =
        Group::spawn(worker(exe, role).stdin(reader.try_clone().expect("keep a reader")))
            .expect("launch unentitled copy");
    let status = group
        .observe_exit(Instant::now() + DEADLINE)
        .expect("timely exit");
    assert_eq!(
        status.exit_status(),
        Some(76),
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

fn serve(exe: &Path, role: &str, request: &[u8]) -> (Vec<u8>, Duration) {
    let (reader, mut writer) = io::pipe().expect("input pipe");
    let mut command = worker(exe, role);
    command.stdin(reader);
    let start = Instant::now();
    let (mut group, out, _) = Group::spawn(&mut command).expect("launch sandboxed copy");
    let mut out = out.expect("stdout");
    fcntl_setfl(
        &out,
        fcntl_getfl(&out).expect("pipe flags") | OFlags::NONBLOCK,
    )
    .expect("bound readiness wait");
    let by = start + DEADLINE;
    let mut ready = [1];
    loop {
        assert!(Instant::now() < by, "helper missed its readiness deadline");
        match out.read(&mut ready) {
            Ok(1) if ready == [0] => break,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_micros(100));
            }
            _ => panic!(
                "signed helper did not announce readiness: {:?}",
                group.observe_exit(by)
            ),
        }
    }
    let elapsed = start.elapsed();
    writer.write_all(request).expect("send after readiness");
    drop(writer);
    (response(&mut group, out, by), elapsed)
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

#[derive(Debug, Default)]
struct Inventory {
    directories: u64,
    links: u64,
    files: BTreeMap<PathBuf, u64>,
    allocated_bytes: u64,
}

impl Inventory {
    fn visit(&mut self, root: &Path, path: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        self.allocated_bytes += metadata.blocks() * 512;
        if metadata.is_symlink() {
            self.links += 1;
        } else if metadata.is_dir() {
            self.directories += 1;
            for entry in fs::read_dir(path)? {
                self.visit(root, &entry?.path())?;
            }
        } else {
            self.files.insert(
                path.strip_prefix(root)
                    .expect("container-relative entry")
                    .to_owned(),
                metadata.len(),
            );
        }
        Ok(())
    }
}

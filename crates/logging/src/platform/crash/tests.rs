use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

use super::*;
use crate::platform::scratch;

#[test]
fn locations_strip_checkout_and_dependency_paths_on_either_system() {
    use crate::platform::source;

    for (path, expected) in [
        ("src/crates/brain/src/main.rs", "brain/src/main.rs"),
        (
            "vendor/nsh-core/src/core/mod.rs",
            "nsh-core/src/core/mod.rs",
        ),
        (
            ".cargo/registry/src/index/windows-0.61.2/src/x.rs",
            "windows-0.61.2/src/x.rs",
        ),
        (
            ".cargo/git/checkouts/repo-abc/123/lib/src/a.rs",
            "lib/src/a.rs",
        ),
        (
            ".rustup/toolchains/rust/library/core/src/option.rs",
            "core/src/option.rs",
        ),
        ("crates/brain/build.rs", "brain/build.rs"),
        ("crates/brain/tests/fixture.rs", "brain/tests/fixture.rs"),
        ("src/lib.rs", "lib.rs"),
        ("unrelated/mod.rs", "mod.rs"),
    ] {
        let home = format!("/Users/private/{path}");
        assert_eq!(source(&home), expected);
        let windows = format!("C:{}", home.replace('/', "\\"));
        assert_eq!(source(&windows), expected.replace('/', "\\"));
    }
    for (path, expected) in [
        ("src/main.rs", "main.rs"),
        ("../src/lib.rs", "lib.rs"),
        ("home dir/src/lib.rs", "lib.rs"),
        ("crates/brain/src/crates.rs", "brain/src/crates.rs"),
        ("crates/brain/src/../../private/file.rs", "file.rs"),
        ("private\ntext.rs", "unknown"),
    ] {
        assert_eq!(source(path), expected, "{path}");
    }
    assert_eq!(
        source(&format!("{}/src/main.rs", "a".repeat(192))),
        "main.rs"
    );
    assert_eq!(source(&"a".repeat(193)), "unknown");
}

#[test]
fn only_the_first_panic_of_a_main_process_writes() {
    for prefix in [
        constants::SCREEN_LOG,
        constants::SPEECH_LOG,
        constants::VOICE_LOG,
        constants::BRIDGE_LOG,
        "other",
    ] {
        assert!(Recorder::new(prefix).is_none(), "{prefix}");
    }
    let recorder = Recorder::new(constants::BRAIN_LOG).unwrap();
    assert!(recorder.write(None, |role, bytes| {
        assert_eq!(role, PanicFile::Brain);
        assert!(!bytes.is_empty() && bytes.len() < 1024);
        true
    }));
    assert!(!recorder.write(None, |_, _| panic!("second publication")));
}

const CHILD: &str = "platform::crash::tests::panic_child";

fn scratch() -> scratch::Scratch {
    #[cfg(windows)]
    let parent = kumochi_storage::local_app_data(kumochi_storage::Today::KnownFolder).unwrap();
    #[cfg(target_os = "macos")]
    let parent = std::env::var_os("STORAGE_ADMISSION_FIXTURE_PARENT")
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from)
        .canonicalize()
        .unwrap();
    scratch::Scratch::under(&parent, "panic-test")
}

#[test]
fn each_main_hook_leaves_one_private_stack_and_never_the_payload() {
    for (prefix, name) in [
        (constants::SHELL_LOG, "shell"),
        (constants::BRAIN_LOG, "brain"),
    ] {
        let root = scratch();
        let cwd = scratch::dir("panic-cwd");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", CHILD])
            .current_dir(cwd.path())
            .env("PANIC_TEST_ROOT", root.path())
            .env("PANIC_TEST_ROLE", prefix)
            .spawn()
            .unwrap();
        let by = Instant::now() + Duration::from_secs(15);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= by {
                child.kill().expect("stop the stalled child");
                child.wait().unwrap();
                panic!("panic hook stalled");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            child.try_wait().unwrap().unwrap().code(),
            Some(86),
            "fixture panicked"
        );
        assert_eq!(fs::read_dir(cwd.path()).unwrap().count(), 0);
        let logs = root.join("profile/logs");
        let mut records = 0;
        for entry in fs::read_dir(logs).unwrap() {
            let path = entry.unwrap().path();
            let text = fs::read_to_string(&path).unwrap();
            assert!(!text.contains("private-panic-marker") && !text.contains("panic-test"));
            if path.extension().unwrap() == "log" {
                continue;
            }
            records += 1;
            assert_eq!(
                path.file_name().unwrap().to_str().unwrap(),
                format!("{name}-panic.txt")
            );
            assert!(text.len() < 1024);
            assert!(text.starts_with(&format!("panic-v1 {name} unix-ms=")));
            assert!(text.contains(BUILD_ID) && text.contains(std::env::consts::ARCH));
            let id = native::Image::current().symbols().expect("test image ID");
            assert!(text.contains(&format!("\nimage={id}\n")));
            assert!(text.contains("tests.rs:"));
            let stack = text.lines().last().unwrap().strip_prefix("stack ").unwrap();
            assert!((1..=32).contains(&stack.split_whitespace().count()));
            for frame in stack.split_whitespace() {
                assert!(u32::from_str_radix(frame, 16).unwrap() > 0);
            }
        }
        assert_eq!(records, 1);
        let product = root.join("profile");
        assert!(claim_panics(&product));
        assert!(!claim_panics(&product));
    }
}

fn writer(root: &scratch::Scratch) -> impl Fn(PanicFile, &[u8]) -> Result<(), ()> + use<> {
    #[cfg(target_os = "macos")]
    {
        let storage = kumochi_storage::open_shell_storage(root.path(), "profile").unwrap();
        let log = storage.append_log("shell.2000-01-01.log").unwrap();
        move |role, bytes| log.save_panic(role, bytes).map_err(|_| ())
    }
    #[cfg(windows)]
    {
        let logs = root.join("profile/logs");
        kumochi_storage::product_folder(&root.join("profile")).unwrap();
        fs::create_dir(&logs).unwrap();
        let folder = kumochi_storage::existing_product_folder(&logs).unwrap();
        let id = kumochi_storage::checked::file_id(&folder).unwrap();
        move |role, bytes| kumochi_storage::save_panic(&logs, id, role, bytes).map_err(|_| ())
    }
}

#[test]
fn a_panic_during_a_claim_replaces_the_record_and_stays_unmarked() {
    let root = scratch();
    let product = root.join("profile");
    let save = writer(&root);
    let shell = PanicFile::Shell;
    let replacement = format!(
        "panic-v1 shell unix-ms=2\nbuild=0.1.0+123456789abc {} unknown {}\nstack\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let old = replacement.replace("unix-ms=2", "unix-ms=1");
    save(shell, old.as_bytes()).unwrap();
    let marked = kumochi_storage::claim_panics(&product, |role, text| {
        assert_eq!(text, old);
        save(role, replacement.as_bytes()).unwrap();
        record(role, text).is_some()
    });
    assert!(marked.unwrap());
    let target = product.join("logs").join(shell.name());
    assert_eq!(fs::read_to_string(target).unwrap(), replacement);
    assert!(claim_panics(&product));
    assert!(!claim_panics(&product));
}

#[test]
fn one_offer_marks_both_records_but_not_a_replacement() {
    let root = scratch();
    let product = root.join("profile");
    assert!(!claim_panics(&product));
    assert!(!product.exists());
    let logs = product.join("logs");
    let write = writer(&root);
    let save = |role, bytes: &[u8]| write(role, bytes).unwrap();
    let shell = PanicFile::Shell;
    let target = logs.join(shell.name());
    let record = format!(
        "panic-v1 shell unix-ms=1\nbuild=0.1.0+123456789abc {} unknown {}\nstack\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    for bad in [
        record.replace("shell", "brain"),
        record.replace("unix-ms=1", "unix-ms=x"),
        record.replace("123456789abc", "invalid"),
        record.replace("stack", "image=bad\nstack"),
        record.replace("stack", "stack zz"),
        record.replace("stack", "at=/private:1\nstack"),
        record.trim_end().to_owned(),
        format!("{record}extra\n"),
    ] {
        save(shell, bad.as_bytes());
        assert!(!claim_panics(&product));
        assert_eq!(fs::read_to_string(&target).unwrap(), bad);
    }
    save(shell, record.as_bytes());
    let oversized = record.replace("0.1.0", &"a".repeat(1024));
    fs::write(&target, &oversized).unwrap();
    assert!(!claim_panics(&product));
    assert_eq!(fs::read_to_string(&target).unwrap(), oversized);
    save(shell, record.as_bytes());
    let busy = fs::File::options().write(true).open(&target).unwrap();
    busy.try_lock().unwrap();
    assert!(!claim_panics(&product));
    drop(busy);
    let alias = logs.join("alias");
    fs::hard_link(&target, &alias).unwrap();
    assert!(!claim_panics(&product));
    fs::remove_file(alias).unwrap();
    #[cfg(target_os = "macos")]
    {
        let other = logs.join("other");
        fs::rename(&target, &other).unwrap();
        std::os::unix::fs::symlink(&other, &target).unwrap();
        assert!(!claim_panics(&product));
        fs::rename(other, &target).unwrap();
    }
    save(
        PanicFile::Brain,
        record.replace("shell", "brain").as_bytes(),
    );
    assert!(claim_panics(&product));
    assert!(!claim_panics(&product));
    assert_eq!(fs::read_to_string(&target).unwrap(), format!("{record}\n"));
    save(shell, record.as_bytes());
    assert!(claim_panics(&product));
    assert!(!claim_panics(&product));
}

#[test]
fn only_a_complete_private_record_replaces_the_previous_one() {
    let root = scratch();
    let logs = root.join("profile/logs");
    let role = PanicFile::Shell;
    let write = writer(&root);
    let save = |bytes: &[u8]| write(role, bytes);
    let target = logs.join(role.name());
    save(&[1; 1023]).unwrap();
    assert!(save(&[2; 1024]).is_err());
    assert_eq!(fs::read(&target).unwrap(), [1; 1023]);
    save(b"new").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    let temp = target.with_extension("tmp");
    fs::hard_link(&target, &temp).unwrap();
    assert!(save(b"unsafe").is_err());
    assert_eq!(fs::read(&target).unwrap(), b"new");
    fs::remove_file(&temp).unwrap();
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::write(&temp, b"not private").unwrap();
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(save(b"unsafe").is_err());
        assert_eq!(fs::read(&temp).unwrap(), b"not private");
        fs::remove_file(&temp).unwrap();
    }
    fs::remove_file(&target).unwrap();
    #[cfg(target_os = "macos")]
    fs::remove_file(logs.join("shell.2000-01-01.log")).unwrap();
    #[cfg(windows)]
    {
        fs::rename(&logs, root.join("old")).unwrap();
        fs::create_dir(&logs).unwrap();
    }
    assert!(save(b"after erase").is_err());
    assert!(!target.exists());
}

#[test]
#[ignore = "global hook child; run cargo test -p kumochi-logging each_main_hook"]
fn panic_child() {
    let role = std::env::var("PANIC_TEST_ROLE").unwrap();
    let root = std::path::PathBuf::from(std::env::var_os("PANIC_TEST_ROOT").unwrap());
    #[cfg(target_os = "macos")]
    let _logger = crate::platform::Logger::install(
        kumochi_storage::open_shell_storage(&root, "profile").unwrap(),
        &role,
        tracing_subscriber::filter::Targets::new(),
    )
    .unwrap();
    #[cfg(windows)]
    {
        let profile = root.join("profile");
        kumochi_storage::product_folder(&profile).unwrap();
        let logs = profile.join("logs");
        fs::create_dir(&logs).unwrap();
        crate::platform::install_panic_hook(Some((&logs, &role)));
    }
    let result = std::panic::catch_unwind(|| panic!("private-panic-marker"));
    assert!(result.is_err());
    std::process::exit(86);
}

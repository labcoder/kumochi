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
            if let Some(id) = native::Image::current().symbols() {
                assert!(text.lines().any(|line| line == format!("image={id}")));
            } else {
                assert!(cfg!(windows) && !text.contains("image="));
            }
            assert!(text.contains("tests.rs:"));
            let stack = text.lines().last().unwrap().strip_prefix("stack ").unwrap();
            assert!((1..=32).contains(&stack.split_whitespace().count()));
            for frame in stack.split_whitespace() {
                assert!(u32::from_str_radix(frame, 16).unwrap() > 0);
            }
        }
        assert_eq!(records, 1);
    }
}

#[test]
fn only_a_complete_private_record_replaces_the_previous_one() {
    let root = scratch();
    let logs = root.join("profile/logs");
    let role = PanicFile::Shell;
    #[cfg(target_os = "macos")]
    let save = {
        let storage = kumochi_storage::open_shell_storage(root.path(), "profile").unwrap();
        let log = storage.append_log("shell.2000-01-01.log").unwrap();
        move |bytes: &[u8]| log.save_panic(role, bytes)
    };
    #[cfg(windows)]
    let save = {
        kumochi_storage::product_folder(&root.join("profile")).unwrap();
        fs::create_dir(&logs).unwrap();
        let folder = kumochi_storage::existing_product_folder(&logs).unwrap();
        let id = kumochi_storage::checked::file_id(&folder).unwrap();
        let path = logs.clone();
        move |bytes: &[u8]| kumochi_storage::save_panic(&path, id, role, bytes)
    };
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

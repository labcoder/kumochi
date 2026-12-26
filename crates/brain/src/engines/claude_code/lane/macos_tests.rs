use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};

use kumochi_protocol::constants::{CLAUDE_CODE_DELETING, CLAUDE_CODE_DIR};
use kumochi_storage::with_sync_root;

use super::{Failure, Host, Outcome, Work, Worker, owned_folders};
use crate::platform::{Job, Stdio, Untrusted, claude, owner_only_dir};
use crate::test_support::Scratch;

#[test]
fn a_sync_root_blocks_starts_but_not_disconnect_or_its_retry() {
    let base = Scratch::trusted("claude-sync");
    let parent = owner_only_dir(base.dir()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut worker = Worker {
        host: Host {
            find: Box::new(|| panic!("no discovery")),
            base: base.dir().to_owned(),
            vault_held: Arc::new(AtomicBool::new(true)),
            brain_job: Arc::new(Job::new().unwrap()),
            console: Stdio::Null,
            terminate: Job::terminate,
            brain_exe: std::env::current_exe().unwrap(),
            runtime: runtime.handle().clone(),
        },
        guard: None,
        stuck: false,
        found: None,
        current: Arc::new(AtomicU64::new(0)),
        closing: Arc::new(AtomicBool::new(false)),
    };
    let config = worker.preflight().unwrap().paths.config;
    with_sync_root(&fs::File::open(config).unwrap(), || {
        assert_eq!(worker.preflight().err(), Some(Failure::Folders));
    });
    let root = base.dir().join(CLAUDE_CODE_DIR);
    let marker = base.dir().join(CLAUDE_CODE_DELETING);
    with_sync_root(&parent, || {
        assert_eq!(worker.preflight().err(), Some(Failure::Folders));
        assert_eq!(worker.run(0, Work::Disconnect, None), Ok(Outcome::Removed));
        assert!(!root.exists() && !marker.exists());
        owner_only_dir(&root).unwrap();
        crate::platform::mark(&marker).unwrap();
        assert_eq!(worker.run(0, Work::Cleanup, None), Ok(Outcome::Removed));
        assert!(!root.exists() && !marker.exists());
    });
}

#[test]
fn a_nested_sign_in_file_must_be_private_before_another_call() {
    let base = Scratch::trusted("claude-private");
    owner_only_dir(base.dir()).unwrap();
    let config = owned_folders(base.dir()).unwrap().paths.config;
    let file = config.join("saved");
    fs::write(&file, b"fixture").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(owned_folders(base.dir()).err(), Some(Untrusted::Unsafe));
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o644);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(owned_folders(base.dir()).is_ok());
}

#[test]
fn the_bridge_config_is_private_and_cannot_replace_an_existing_file() {
    let base = Scratch::trusted("claude-mcp");
    owner_only_dir(base.dir()).unwrap();
    let work = owned_folders(base.dir()).unwrap().paths.work;
    let path = work.join("mcp.json");
    claude::write_config(&path, b"first").unwrap();
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(claude::write_config(&path, b"second").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"first");
    let moved = work.join("moved");
    fs::rename(&path, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &path).unwrap();
    assert!(claude::write_config(&path, b"third").is_err());
    assert_eq!(fs::read(moved).unwrap(), b"first");
}

#[test]
fn the_bridge_config_is_not_written_after_an_ancestor_starts_syncing() {
    let base = Scratch::trusted("claude-mcp-sync");
    let parent = owner_only_dir(base.dir()).unwrap();
    let work = owned_folders(base.dir()).unwrap().paths.work;
    let path = work.join("mcp.json");
    with_sync_root(&parent, || {
        assert!(claude::write_config(&path, b"fixture").is_err());
        assert!(!path.exists());
    });
    let neighbor = work.join("open");
    fs::write(&neighbor, []).unwrap();
    fs::set_permissions(&neighbor, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(claude::write_config(&path, b"fixture").is_err());
    assert_eq!(fs::metadata(path).unwrap().len(), 0);
}

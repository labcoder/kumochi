use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use super::owned_folders;
use crate::platform::{Untrusted, claude, owner_only_dir};
use crate::test_support::Scratch;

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

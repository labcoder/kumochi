use super::*;
use crate::test_support::Scratch;

const V: ClaudeVersion = ClaudeVersion {
    major: 2,
    minor: 1,
    patch: 306,
};

#[test]
fn the_first_native_exe_present_is_found() {
    let scratch = Scratch::new("claude-locate");
    let profile = scratch.dir();
    let paths = [r".local\bin\claude.exe", r"other\claude.exe"];
    assert_eq!(locate_in(profile, &paths), Err(FindError::NotFound));
    std::fs::create_dir_all(profile.join("other")).expect("folder");
    std::fs::write(profile.join(paths[1]), b"").expect("file");
    assert_eq!(locate_in(profile, &paths), Ok(profile.join(paths[1])));
    std::fs::create_dir_all(profile.join(r".local\bin")).expect("folder");
    std::fs::write(profile.join(paths[0]), b"").expect("file");
    assert_eq!(locate_in(profile, &paths), Ok(profile.join(paths[0])));
}

#[test]
fn a_folder_named_like_the_exe_is_not_an_install() {
    let scratch = Scratch::new("claude-locate-dir");
    std::fs::create_dir_all(scratch.dir().join("claude.exe")).expect("folder");
    assert_eq!(
        locate_in(scratch.dir(), &["claude.exe"]),
        Err(FindError::NotFound)
    );
}

#[test]
fn shims_are_refused_before_anything_is_looked_at() {
    let scratch = Scratch::new("claude-locate-shim");
    for shim in [
        "claude.cmd",
        "claude",
        "claude.ps1",
        "npm/node_modules/claude/claude.exe",
        "npm/NODE_MODULES/claude.exe",
    ] {
        assert_eq!(
            locate_in(scratch.dir(), &[shim, "claude.exe"]),
            Err(FindError::Shim),
            "{shim}"
        );
    }
    assert_eq!(
        locate_in(scratch.dir(), &["CLAUDE.EXE"]),
        Err(FindError::NotFound),
        "the extension's case doesn't matter"
    );
}

#[test]
fn the_shipped_paths_are_native_exes() {
    let scratch = Scratch::under(
        &std::env::temp_dir().canonicalize().unwrap(),
        "claude-locate-shipped",
    );
    assert_eq!(locate(scratch.dir()), Err(FindError::NotFound));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_discovery_finds_the_native_install_and_its_version_link() {
    use std::fs;
    use std::os::unix::fs::symlink;

    let scratch = Scratch::new("claude-mac-install");
    let profile = mac::root(&scratch);
    assert_eq!(locate(&profile), Err(FindError::NotFound));
    let bin = mac::install(&profile, ".local/bin/claude");
    assert_eq!(locate(&profile), Ok(bin.clone()));

    let version = profile.join(".local/share/claude/versions/2.1.306");
    fs::create_dir_all(version.parent().unwrap()).unwrap();
    fs::rename(&bin, &version).unwrap();
    for target in [
        version.as_path(),
        Path::new("../share/claude/versions/2.1.306"),
    ] {
        symlink(target, &bin).unwrap();
        assert_eq!(locate(&profile), Ok(version.clone()));
        fs::remove_file(&bin).unwrap();
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::fs;
    use std::os::unix::fs::{FileExt as _, PermissionsExt as _, symlink};

    use super::*;

    pub(super) fn install(root: &Path, name: &str) -> PathBuf {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    pub(super) fn root(scratch: &Scratch) -> PathBuf {
        fs::create_dir(scratch.dir()).unwrap();
        scratch.dir().canonicalize().unwrap()
    }

    #[test]
    fn an_ancestor_cannot_redirect_either_install_path() {
        for name in [
            ".local",
            ".local/bin",
            ".local/share",
            ".local/share/claude",
            ".local/share/claude/versions",
        ] {
            let here = Scratch::new("claude-mac-here");
            let there = Scratch::new("claude-mac-there");
            let profile = root(&here);
            let other = root(&there);
            if name.starts_with(".local/share") {
                install(&profile, ".local/share/claude/versions/2.1.306");
                fs::create_dir_all(profile.join(".local/bin")).unwrap();
                symlink(
                    "../share/claude/versions/2.1.306",
                    profile.join(".local/bin/claude"),
                )
                .unwrap();
            } else {
                install(&profile, ".local/bin/claude");
            }
            let redirected = other.join("redirected");
            fs::rename(profile.join(name), &redirected).unwrap();
            symlink(redirected, profile.join(name)).unwrap();
            assert_eq!(locate(&profile), Err(FindError::Shim), "{name}");
        }
    }

    #[test]
    fn only_the_exact_installer_link_to_one_version_file_is_allowed() {
        let scratch = Scratch::new("claude-mac-links");
        let profile = root(&scratch);
        let bin = profile.join(".local/bin/claude");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        let file = install(&profile, ".local/share/claude/versions/2.1.306");
        let dir = file.parent().unwrap();
        symlink(&file, dir.join("2.1.307")).unwrap();
        let outside = install(&profile, "elsewhere/2.1.306");
        for target in [
            outside.as_path(),
            Path::new("../share/claude/versions/2.1.307"),
            Path::new("../share/claude/versions/2.1.308"),
            Path::new("../share/claude/versions/./2.1.306"),
            Path::new("../share/claude/versions/../versions/2.1.306"),
            Path::new("../share/claude/versions//2.1.306"),
        ] {
            symlink(target, &bin).unwrap();
            assert_eq!(locate(&profile), Err(FindError::Shim), "{target:?}");
            fs::remove_file(&bin).unwrap();
        }
        for version in [
            "2.1.0306",
            "2.1.306 extra",
            "65536.1.0",
            "2.1",
            "v2.1.306",
            "65535.0.0",
        ] {
            let target = dir.join(version);
            fs::rename(&file, &target).unwrap();
            symlink(&target, &bin).unwrap();
            if version == "65535.0.0" {
                assert_eq!(locate(&profile), Ok(target.clone()));
            } else {
                assert_eq!(locate(&profile), Err(FindError::Shim), "{version}");
            }
            fs::remove_file(&bin).unwrap();
            fs::rename(&target, &file).unwrap();
        }
    }

    #[test]
    fn a_profile_alias_or_package_tree_is_not_a_native_root() {
        let scratch = Scratch::new("claude-mac-root");
        let profile = root(&scratch);
        install(&profile, ".local/bin/claude");
        let alias = profile.with_file_name("alias");
        symlink(&profile, &alias).unwrap();
        let nested = profile.join("NODE_MODULES");
        install(&nested, ".local/bin/claude");
        for root in [alias, profile.join("."), nested.join(".."), nested] {
            assert_eq!(locate(&root), Err(FindError::Shim));
        }
    }

    #[test]
    fn a_native_name_alone_cannot_make_a_file_an_executable() {
        let scratch = Scratch::new("claude-mac-image");
        let profile = root(&scratch);
        let file = install(&profile, ".local/bin/claude");
        for mode in [0o644, 0o775, 0o757] {
            fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(locate(&profile), Err(FindError::Shim));
        }
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let alias = profile.join("other");
        fs::hard_link(&file, &alias).unwrap();
        assert_eq!(locate(&profile), Err(FindError::Shim));
        fs::remove_file(alias).unwrap();
        let mut header = [0; 32];
        let image = fs::File::options()
            .read(true)
            .write(true)
            .open(&file)
            .unwrap();
        image.read_exact_at(&mut header, 0).unwrap();
        let command_bytes = u32::from_le_bytes(header[20..24].try_into().unwrap());
        let command_end = 32 + u64::from(command_bytes);
        assert!(command_end < image.metadata().unwrap().len());
        for (offset, value) in [
            (0, 0xcafe_babe_u32),
            (4, 0),
            (12, 6),
            (16, 0),
            (16, u32::MAX),
            (20, 7),
            (20, command_bytes + 1),
            (20, u32::MAX - 7),
        ] {
            image.write_all_at(&value.to_le_bytes(), offset).unwrap();
            assert_eq!(locate(&profile), Err(FindError::Shim), "{offset}");
            image.write_all_at(&header, 0).unwrap();
        }
        image.set_len(command_end - 1).unwrap();
        assert_eq!(locate(&profile), Err(FindError::Shim));
        image.set_len(31).unwrap();
        assert_eq!(locate(&profile), Err(FindError::Shim));
        fs::write(&file, b"#!/bin/sh\nexit 0\n").unwrap();
        assert_eq!(locate(&profile), Err(FindError::Shim));
    }
}

#[test]
fn the_version_is_the_first_word() {
    assert_eq!(parse_version(b"2.1.306 (Claude Code)\n"), Some(V));
    assert_eq!(parse_version(b"  2.1.306\r\n"), Some(V));
    assert_eq!(parse_version(b"2.1.306"), Some(V));
    for bad in [
        &b""[..],
        b"\n",
        b"2.1",
        b"2.1.",
        b"v2.1.306",
        b"2.1.306(Claude",
        b"Claude Code 2.1.306",
        b"2.1.70000",
        b"\xff2.1.306",
    ] {
        assert_eq!(parse_version(bad), None, "{bad:?}");
    }
}

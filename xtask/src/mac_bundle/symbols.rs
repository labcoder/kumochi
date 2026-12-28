use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, ensure};

use super::{BRAIN_EXE, SHELL_EXE, SIGN_WAIT, bounded, command};

pub(super) fn archive(
    dir: &Path,
    built: Vec<(String, PathBuf)>,
    shell: &Path,
    brain: &Path,
) -> Result<()> {
    let shell_exe = shell.join("Contents/MacOS").join(SHELL_EXE);
    let brain_exe = brain.join("Contents/MacOS").join(BRAIN_EXE);
    for exe in [&shell_exe, &brain_exe] {
        ensure!(
            command("/usr/bin/lipo", &["-archs"], exe)? == b"arm64\n",
            "release downloads require arm64 programs"
        );
    }
    let installed = crate::release_paths::check(
        &shell_exe,
        &brain_exe,
        &shell.join("Contents/Resources"),
        false,
    )?;
    println!("installed core: {installed} bytes");
    let images = built.into_iter().map(|(name, path)| {
        let app = if name == BRAIN_EXE { brain } else { shell };
        (path, app.join("Contents/MacOS").join(name))
    });
    crate::symbols::archive(dir, images)
}

pub(crate) fn copy_symbols(built: &Path, exe: &Path) -> Result<(String, String)> {
    let source = built.with_added_extension("dSYM");
    let saved = exe.with_file_name(source.file_name().context("no dSYM name")?);
    let ditto = "/usr/bin/ditto";
    bounded(
        ditto,
        Command::new(ditto).arg(source).arg(&saved),
        None,
        SIGN_WAIT,
    )?;
    let uuid = |path: &Path| parse(&command("/usr/bin/dwarfdump", &["--uuid"], path)?);
    Ok((uuid(exe)?, uuid(&saved)?))
}

fn parse(bytes: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(bytes)?;
    let mut fields = text.split_whitespace();
    ensure!(
        text.lines().count() == 1 && fields.next() == Some("UUID:"),
        "expected one Mach-O image"
    );
    let uuid = fields.next().context("missing UUID")?.replace('-', "");
    let id = u128::from_str_radix(&uuid, 16)?;
    ensure!(uuid.len() == 32 && id != 0, "invalid Mach-O UUID");
    let arch = fields.next().context("missing architecture")?;
    Ok(format!("{id:032X} {arch}"))
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn the_index_matches_the_panic_uuid_and_distinguishes_slices() {
        let line = "UUID: 1234abcd-1234-5678-9012-abcdef012345 (arm64) path with spaces\n";
        let id = parse(line.as_bytes()).unwrap();
        assert_eq!(id, "1234ABCD123456789012ABCDEF012345 (arm64)");
        assert_ne!(
            id,
            parse(line.replace("arm64", "x86_64").as_bytes()).unwrap()
        );
        assert!(parse(line.repeat(2).as_bytes()).is_err());
        assert!(parse(b"UUID: 0000 (arm64)").is_err());
    }

    #[test]
    #[ignore = "needs both unsigned release binaries and dSYMs in target/release; cargo test -p xtask release_symbols -- --ignored"]
    fn release_symbols_only_index_matching_executables_in_a_private_sibling() {
        use crate::mac_bundle::{BRAIN_EXE, NSH_BIN};
        use crate::symbols::{archive, create};
        use std::os::unix::fs::MetadataExt as _;
        use std::path::Path;

        let root = crate::scratch::dir("release-symbols");
        let release = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/release");
        let shell = release.join(NSH_BIN);
        let brain = release.join(BRAIN_EXE);
        let out = root.join("beta");
        std::fs::create_dir(&out).unwrap();
        let saved = create(&out).unwrap();
        assert_eq!(saved, root.join("beta.symbols"));
        assert!(create(&out).is_err());
        archive(
            &saved,
            [&shell, &brain].map(|exe| (exe.clone(), exe.clone())),
        )
        .unwrap();
        assert!(out.read_dir().unwrap().next().is_none());
        assert_eq!(saved.metadata().unwrap().mode() & 0o777, 0o700);
        assert!(!saved.join(format!("{NSH_BIN}.dSYM")).is_symlink());
        assert!(saved.join("index.txt").is_file());
        let wrong = create(&root.join("wrong")).unwrap();
        let error = archive(&wrong, [(shell, brain)]).unwrap_err();
        assert!(error.to_string().contains("don't match"));
        assert!(!root.join("wrong.symbols/index.txt").exists());
    }
}

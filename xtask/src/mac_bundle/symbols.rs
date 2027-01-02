use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::BUILD_ID;

use super::{BRAIN_EXE, PICTURE_EXE, PROGRAMS, SHELL_EXE, SIGN_WAIT, bounded, built_exe, command};

/// Saves the unsigned programs in `dir` with their matching symbols, for `--built`.
pub(super) fn save(dir: &Path, built: Vec<(String, PathBuf)>) -> Result<()> {
    for (_, program) in &built {
        // Here too: signing can run on another machine, which looks for its own home folder.
        crate::release_paths::check_file(program)?;
    }
    crate::symbols::archive(dir, built.into_iter().map(|(_, exe)| (exe.clone(), exe)))
}

/// The programs `save` left in `dir`, by the name the bundle carries.
pub(super) fn saved(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    // Written last, so a folder that has it is complete.
    let index = std::fs::read_to_string(dir.join("index.txt"))
        .context("--built needs the folder a finished --prepare-beta saved")?;
    let commit = index
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("build="));
    ensure!(
        commit == Some(BUILD_ID),
        "--built needs a build of this commit"
    );
    Ok(PROGRAMS
        .map(|(_, exe, staged)| (staged.to_owned(), dir.join(exe)))
        .into())
}

pub(super) fn archive(
    dir: &Path,
    built: &[(String, PathBuf)],
    shell: &Path,
    brain: &Path,
    picture: &Path,
) -> Result<()> {
    let mut images = Vec::new();
    for (name, app) in [
        (SHELL_EXE, shell),
        (BRAIN_EXE, brain),
        (PICTURE_EXE, picture),
    ] {
        let exe = app.join("Contents/MacOS").join(name);
        ensure!(
            command("/usr/bin/lipo", &["-archs"], &exe)? == b"arm64\n",
            "release downloads require arm64 programs"
        );
        images.push((built_exe(name, built)?.to_owned(), exe));
    }
    let installed = crate::release_paths::check(
        images.iter().map(|(_, exe)| exe.as_path()),
        &shell.join("Contents/Resources"),
        &[],
    )?;
    println!("installed core: {installed} bytes");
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
    use super::{parse, saved};

    #[test]
    fn a_given_build_must_be_finished_and_from_this_commit() {
        use crate::mac_bundle::{BRAIN_EXE, NSH_BIN, PICTURE_EXE, SHELL_EXE};
        use kumochi_protocol::BUILD_ID;

        let dir = crate::scratch::dir("given-build");
        assert!(saved(&dir).is_err(), "no index");
        let index = dir.join("index.txt");
        std::fs::write(&index, format!("build={BUILD_ID}0\n")).unwrap();
        assert!(saved(&dir).is_err(), "another commit");
        std::fs::write(&index, format!("build={BUILD_ID}\nkumochid image=1\n")).unwrap();
        assert_eq!(
            saved(&dir).unwrap(),
            [
                (SHELL_EXE, NSH_BIN),
                (BRAIN_EXE, BRAIN_EXE),
                (PICTURE_EXE, PICTURE_EXE)
            ]
            .map(|(staged, exe)| (staged.to_owned(), dir.join(exe)))
        );
    }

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
    #[ignore = "needs all three unsigned release binaries and dSYMs in target/release; cargo test -p xtask release_symbols -- --ignored"]
    fn release_symbols_only_index_matching_executables_in_a_private_sibling() {
        use crate::mac_bundle::{BRAIN_EXE, DOCUMENTS, NSH_BIN, PICTURE_EXE, SHELL_EXE, stage_exe};
        use crate::symbols::{archive, create};
        use std::os::unix::fs::MetadataExt as _;
        use std::path::Path;

        let root = crate::scratch::dir("release-symbols");
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let release = workspace.join("target/release");
        let shell = release.join(NSH_BIN);
        let brain = release.join(BRAIN_EXE);
        let out = root.join("beta");
        std::fs::create_dir(&out).unwrap();
        let saved = create(&out).unwrap();
        assert_eq!(saved, root.join("beta.symbols"));
        assert!(create(&out).is_err());
        let built = [
            (SHELL_EXE.to_owned(), shell.clone()),
            (BRAIN_EXE.to_owned(), brain.clone()),
            (PICTURE_EXE.to_owned(), release.join(PICTURE_EXE)),
        ];
        let [outer, inner, picture] = ["shell", "brain", "picture"].map(|n| root.join(n));
        let resources = stage_exe(SHELL_EXE, &outer, &built)
            .unwrap()
            .join("Resources");
        std::fs::create_dir(&resources).unwrap();
        for (source, name) in DOCUMENTS {
            std::fs::copy(workspace.join(source), resources.join(name)).unwrap();
        }
        stage_exe(BRAIN_EXE, &inner, &built).unwrap();
        let save = || super::archive(&saved, &built, &outer, &inner, &picture);
        assert!(save().is_err());
        assert!(!saved.join("index.txt").exists());
        stage_exe(PICTURE_EXE, &picture, &built).unwrap();
        save().unwrap();
        assert!(out.read_dir().unwrap().next().is_none());
        assert_eq!(saved.metadata().unwrap().mode() & 0o777, 0o700);
        assert!(!saved.join(format!("{NSH_BIN}.dSYM")).is_symlink());
        assert!(saved.join("index.txt").is_file());
        let index = std::fs::read_to_string(saved.join("index.txt")).unwrap();
        for (name, _) in &built {
            assert!(index.contains(&format!("{name} image=")));
        }
        let wrong = create(&root.join("wrong")).unwrap();
        let error = archive(&wrong, [(shell, brain)]).unwrap_err();
        assert!(error.to_string().contains("don't match"));
        assert!(!root.join("wrong.symbols/index.txt").exists());
    }
}

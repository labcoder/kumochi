//! Rehearse a Windows release without starting the app or publishing anything.

use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::constants::DISPLAY_NAME;
use kumochi_protocol::update::Version;

use crate::{git, update_answer};

#[cfg(windows)]
pub(crate) fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let args: Vec<_> = args.collect();
    let [flag, out] = args.as_slice() else {
        anyhow::bail!("usage: release --dry-run <new-output-dir>");
    };
    ensure!(flag == "--dry-run", "release requires --dry-run");
    ensure!(
        !out.contains('=') && !out.starts_with("--"),
        "the output directory cannot start with -- or contain the answer's = separator"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("xtask lives inside the workspace")?;
    let head = source(root)?;
    crate::notices::run(["--check".to_owned()].into_iter())?;
    let out = Path::new(out);
    fs::create_dir(out).context("creating a new release directory")?;
    let package = out.join("package");
    crate::package_windows::run([package.display().to_string()].into_iter())?;
    ensure!(source(root)? == head, "HEAD changed during packaging");
    rehearse(out)?;
    println!(
        "Unsigned Windows Setup at {}. Nothing published.",
        head.trim()
    );
    Ok(())
}

fn source(root: &Path) -> Result<String> {
    let status = git(root, &["status", "--porcelain", "--untracked-files=normal"])?;
    ensure!(status.is_empty(), "release requires a clean working tree");
    let head = git(root, &["rev-parse", "HEAD"])?;
    git(
        root,
        &[
            "merge-base",
            "--is-ancestor",
            head.trim(),
            "refs/remotes/origin/main",
        ],
    )
    .context("release requires a commit on fetched origin/main")?;
    let tags = git(root, &["tag", "--list", "v[0-9]*"])?;
    newer(env!("CARGO_PKG_VERSION"), &tags)?;
    Ok(head)
}

fn newer(version: &str, tags: &str) -> Result<()> {
    let candidate = Version::parse(version)?;
    for tag in tags.lines() {
        let previous = Version::parse(tag.strip_prefix('v').context("expected a v tag")?)
            .with_context(|| format!("invalid release tag {tag}"))?;
        ensure!(
            candidate.cmp_precedence(&previous).is_gt(),
            "version {candidate} must be higher than {tag}"
        );
    }
    Ok(())
}

fn rehearse(out: &Path) -> Result<()> {
    let installer = format!("package/{DISPLAY_NAME}-Setup.exe");
    let system = "windows-x86_64";
    let file = format!("{system}={}", out.join(&installer).display());
    let path = out.join("rehearsal.answer").display().to_string();
    let answer = update_answer::make(&[
        "--rehearsal".into(),
        path.clone(),
        env!("CARGO_PKG_VERSION").into(),
        "1".into(),
        "https://example.invalid/notes".into(),
        format!("{file}=https://example.invalid/Setup.exe"),
    ])?;
    update_answer::run(
        [
            "check".into(),
            "--rehearsal".into(),
            path,
            "0.0.0".into(),
            file,
        ]
        .into_iter(),
    )?;
    let hash = &answer
        .files
        .get(system)
        .context("no Windows download")?
        .sha256;
    writeln!(
        File::create_new(out.join("SHA256SUMS"))?,
        "{hash}  {installer}"
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_an_untracked_file_refuses_the_release() {
        let root = crate::scratch::dir("release-tree");
        git(root.path(), &["init", "--quiet"]).unwrap();
        fs::write(root.join("untracked.rs"), "changed").unwrap();
        assert!(
            source(root.path())
                .unwrap_err()
                .to_string()
                .contains("clean working tree")
        );
    }

    #[test]
    fn a_release_must_beat_every_tag_by_semver_precedence() {
        let tags = "v1.0.0-beta.10\nv1.0.0-beta.2\n";
        for version in ["1.0.0-beta.9", "1.0.0-beta.10", "1.0.0-beta.10+rebuilt"] {
            assert!(newer(version, tags).is_err(), "{version}");
        }
        newer("1.0.0", tags).unwrap();
        newer("0.1.2", "").unwrap();
        assert!(newer("1.0.0", "v1.0").is_err());
    }

    #[test]
    fn the_checksum_names_the_installer_verified_by_the_gate_answer() {
        let out = crate::scratch::dir("release-answer");
        fs::create_dir(out.join("package")).unwrap();
        fs::write(out.join("package/Kumochi-Setup.exe"), b"abc").unwrap();
        rehearse(out.path()).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("SHA256SUMS")).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  package/Kumochi-Setup.exe\n"
        );
    }
}

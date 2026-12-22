use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::notices::SHIPPED_PACKAGES;
use anyhow::{Context as _, Result, bail, ensure};
use kumochi_protocol::constants::{
    BRAIN_EXE, DISPLAY_NAME, DOCUMENTS, FORGET_CONTAINERS_ARG, GATE_EDITION, NSH_SHELL_EXE,
    ProductIdentity, SHELL_EXE,
};
use kumochi_protocol::voice::{NATIVE_FILES, VoicePart};

const TARGET: &str = "x86_64-pc-windows-msvc";
const NSIS_VERSION: &[u8] = b"v3.13";

/// Which shell the package carries. Either is installed as `SHELL_EXE`, the name the brain admits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shell {
    /// The GPUI shell, `kumochi-shell`: the default.
    Gpui,
    /// The `NativeShell` shell, `kumochi-shell-nsh`.
    Nsh,
}

impl Shell {
    /// The packages the release build selects.
    fn packages(self) -> [&'static str; 2] {
        match self {
            Self::Gpui => SHIPPED_PACKAGES,
            Self::Nsh => ["kumochi-shell-nsh", "kumochi-brain"],
        }
    }

    /// Each image's name as built and the name it's staged under.
    fn pair(self) -> [(&'static str, &'static str); 2] {
        let built = match self {
            Self::Gpui => SHELL_EXE,
            Self::Nsh => NSH_SHELL_EXE,
        };
        [(built, SHELL_EXE), (BRAIN_EXE, BRAIN_EXE)]
    }
}

pub(crate) fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let (shell, output) = parse(args)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("xtask lives inside the workspace")?;
    let version = Command::new("makensis.exe")
        .arg("/VERSION")
        .output()
        .context("put the standalone NSIS 3.13 compiler on PATH")?;
    ensure!(
        version.status.success() && version.stdout == NSIS_VERSION,
        "package-windows requires NSIS 3.13"
    );
    fs::create_dir(&output)
        .with_context(|| format!("creating new directory {}", output.display()))?;
    let sizes = package(root, &output, shell).with_context(|| {
        format!(
            "{} was left incomplete; use a new output directory to retry",
            output.display()
        )
    })?;
    println!("{}:", output.display());
    println!("  Setup download     {:>11} bytes", sizes.setup);
    println!("  installed core     {:>11} bytes", sizes.installed);
    println!(
        "  voice-input add-on {:>11} bytes",
        sizes.voice_natives + sizes.voice_models
    );
    println!("    natives          {:>11} bytes", sizes.voice_natives);
    println!("    models           {:>11} bytes", sizes.voice_models);
    Ok(())
}

/// What a package costs a user, in bytes: the Setup they download, the files it copies, and the
/// pinned natives and models speech input adds, which Setup doesn't carry.
struct Sizes {
    setup: u64,
    installed: u64,
    voice_natives: u64,
    voice_models: u64,
}

/// `[--shell nsh] <new-output-dir>`.
fn parse(args: impl Iterator<Item = String>) -> Result<(Shell, PathBuf)> {
    match args.collect::<Vec<_>>().as_slice() {
        [output] if !output.starts_with("--") => Ok((Shell::Gpui, output.into())),
        [flag, shell, output] if flag == "--shell" && shell == "nsh" => {
            Ok((Shell::Nsh, output.into()))
        }
        _ => bail!("package-windows takes [--shell nsh] and one new output directory"),
    }
}

fn package(root: &Path, output: &Path, shell: Shell) -> Result<Sizes> {
    let mut args = vec!["build", "--locked", "--release", "--target", TARGET];
    args.extend(
        shell
            .packages()
            .into_iter()
            .flat_map(|name| ["--package", name]),
    );
    args.push("--bins");
    let shipped = crate::check_core::shipped::Shipped::check(root, args)?;
    let cache = root.join("target/package-windows-build");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .current_dir(root)
        .args(shipped.args())
        .arg("--target-dir")
        .arg(&cache)
        .status()
        .context("running the Windows release build")?;
    ensure!(status.success(), "Windows release build failed: {status}");
    let staged = stage(&cache.join(TARGET).join("release"), root, output, shell)?;

    let installer = format!("{DISPLAY_NAME}-Setup.exe");
    let status = Command::new("makensis.exe")
        .current_dir(output)
        .args(["/NOCONFIG", "/NOCD", "/WX", "/V2"])
        .arg(format!("/DPRODUCT_NAME={DISPLAY_NAME}"))
        .arg(format!("/DSETUP_EXE={installer}"))
        .arg(format!("/DSHELL_EXE={SHELL_EXE}"))
        .arg(format!("/DBRAIN_EXE={BRAIN_EXE}"))
        .arg(format!("/DFORGET_CONTAINERS_ARG={FORGET_CONTAINERS_ARG}"))
        .arg(root.join("xtask/windows/installer.nsi"))
        .status()
        .context("running the NSIS compiler")?;
    ensure!(status.success(), "NSIS compiler failed: {status}");
    Ok(Sizes {
        setup: fs::metadata(output.join(installer))?.len(),
        installed: staged,
        voice_natives: NATIVE_FILES.iter().map(|file| file.bytes).sum(),
        voice_models: VoicePart::SpeechInput.files().map(|file| file.bytes).sum(),
    })
}

/// Stages what Setup installs into `output` and returns its bytes.
fn stage(images: &Path, root: &Path, output: &Path, shell: Shell) -> Result<u64> {
    let mut installed = 0;
    for (built, name) in shell.pair() {
        let bytes = fs::read(images.join(built)).with_context(|| format!("reading {built}"))?;
        ensure!(
            is_release(&bytes),
            "{built} is not a release-identity image"
        );
        installed += u64::try_from(bytes.len())?;
        fs::write(output.join(name), bytes).with_context(|| format!("staging {built}"))?;
    }
    for (source, shipped) in DOCUMENTS {
        installed += fs::copy(root.join(source), output.join(shipped))
            .with_context(|| format!("staging {source}"))?;
    }
    Ok(installed)
}

fn is_release(bytes: &[u8]) -> bool {
    let contains = |needle: &str| {
        bytes
            .windows(needle.len())
            .any(|part| part == needle.as_bytes())
    };
    contains(ProductIdentity::RELEASE.instance_service)
        && !contains(ProductIdentity::DEV.instance_service)
        && !contains(ProductIdentity::GATE.instance_service)
        && !contains(GATE_EDITION)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{BRAIN_EXE, DOCUMENTS, NSH_SHELL_EXE, SHELL_EXE, Shell, is_release, parse, stage};

    fn parsed(args: &[&str]) -> Result<(Shell, PathBuf), String> {
        parse(args.iter().map(ToString::to_string)).map_err(|error| error.to_string())
    }

    #[test]
    fn the_gpui_shell_is_the_default_and_nsh_the_only_other() {
        assert_eq!(parsed(&["out"]), Ok((Shell::Gpui, PathBuf::from("out"))));
        assert_eq!(
            parsed(&["--shell", "nsh", "out"]),
            Ok((Shell::Nsh, PathBuf::from("out")))
        );
        let refusal = "package-windows takes [--shell nsh] and one new output directory";
        for refused in [
            &[][..],
            &["--shell"],
            &["--shell", "nsh"],
            &["--shell", "gpui", "out"],
            &["out", "--shell", "nsh"],
            &["out", "other"],
            &["--shell", "nsh", "out", "other"],
        ] {
            assert_eq!(parsed(refused), Err(refusal.to_owned()), "{refused:?}");
        }
    }

    /// Both packages install the shell as `SHELL_EXE`, so Setup and the brain's admission agree.
    #[test]
    fn either_shell_is_staged_as_the_shell_the_brain_admits() {
        assert_eq!(
            Shell::Gpui.pair(),
            [(SHELL_EXE, SHELL_EXE), (BRAIN_EXE, BRAIN_EXE)]
        );
        assert_eq!(
            Shell::Nsh.pair(),
            [(NSH_SHELL_EXE, SHELL_EXE), (BRAIN_EXE, BRAIN_EXE)]
        );
        assert_eq!(Shell::Gpui.packages(), ["kumochi-shell", "kumochi-brain"]);
        assert_eq!(
            Shell::Nsh.packages(),
            ["kumochi-shell-nsh", "kumochi-brain"]
        );
    }

    /// Setup installs and removes each document under the name it's staged and opened by.
    #[test]
    fn the_installer_carries_each_document_by_its_shipped_name() {
        let script = include_str!("../windows/installer.nsi");
        for (_, shipped) in DOCUMENTS {
            let line = format!("!insertmacro ${{operation}} \"{shipped}\"");
            assert!(script.contains(&line), "installer.nsi lacks {shipped}");
        }
    }

    /// Installed core counts every staged file once: both images and each document.
    #[test]
    fn the_installed_count_is_every_staged_file() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask lives inside the workspace");
        let scratch = std::env::temp_dir().join(format!("package-sizes-{}", std::process::id()));
        let (images, output) = (scratch.join("images"), scratch.join("output"));
        std::fs::create_dir_all(&images).expect("the images folder");
        std::fs::create_dir_all(&output).expect("the output folder");
        std::fs::write(images.join(NSH_SHELL_EXE), b"Kumochi instance\0shell").expect("shell");
        std::fs::write(images.join(BRAIN_EXE), b"Kumochi instance").expect("brain");
        let documents: u64 = DOCUMENTS
            .iter()
            .map(|(source, _)| std::fs::metadata(root.join(source)).expect(source).len())
            .sum();
        let installed = stage(&images, root, &output, Shell::Nsh);
        let staged: u64 = std::fs::read_dir(&output)
            .expect("the output folder")
            .map(|entry| entry.expect("an entry").metadata().expect("its size").len())
            .sum();
        std::fs::remove_dir_all(&scratch).expect("the scratch folder");
        assert_eq!(installed.expect("staged"), 22 + 16 + documents);
        assert_eq!(staged, 22 + 16 + documents);
    }

    /// Setup installs each document as checked out: Git's line-ending rules pin them to LF, so the
    /// installed-core count doesn't depend on the checkout.
    #[test]
    fn every_shipped_document_is_checked_out_with_lf_line_endings() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask lives inside the workspace");
        for (source, _) in DOCUMENTS {
            let text = std::fs::read(root.join(source)).expect(source);
            assert!(!text.contains(&b'\r'), "{source} has a carriage return");
        }
    }

    #[test]
    fn requires_the_release_identity_without_dev_or_gate_markers() {
        assert!(is_release(b"\0Kumochi instance\0"));
        for refused in [
            b"".as_slice(),
            b"Kumochi instanc",
            b"Kumochi Dev instance",
            b"Kumochi Gate instance",
            b"Kumochi instance\0Kumochi Dev instance",
            b"Kumochi instance\0Kumochi Gate instance",
            b"Kumochi instance\0kumochi-edition-gate",
        ] {
            assert!(!is_release(refused), "accepted {refused:?}");
        }
    }
}

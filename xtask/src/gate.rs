//! Cold-start and draw-timing runs over pinned or freshly built Gate images, with retained
//! evidence.

mod capture;
mod cold;
mod draw_timing;
mod observation;
mod present;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::constants::{BRAIN_EXE, DATA_DIR, SHELL_EXE};

use crate::hermetic::{self, Folders, Prebuilt, Profile, Run};
use crate::platform::gate_capture;
use crate::stage_nsh;

fn evidence_directory(transcript: &Path) -> Result<PathBuf> {
    ensure!(
        transcript.is_absolute(),
        "use an absolute retained transcript path outside the repository"
    );
    let name = transcript
        .file_name()
        .and_then(|name| name.to_str())
        .context("transcript filename is not Unicode")?;
    let stem = name
        .strip_suffix("-session.txt")
        .context("transcript filename must end in -session.txt")?;
    ensure!(
        !stem.is_empty() && stem != "." && stem != "..",
        "invalid evidence directory name"
    );
    Ok(transcript.with_file_name(stem))
}

/// The gate release images and the folders every launch of them uses.
#[derive(Debug)]
struct Images {
    shell: PathBuf,
    brain: PathBuf,
    shell_sha256: String,
    brain_sha256: String,
    folders: Folders,
    /// How long building them took inside the run.
    build: Duration,
}

impl Images {
    fn build(run: &Run) -> Result<Self> {
        let (release, build) = hermetic::build(
            &["kumochi-shell-nsh", "kumochi-brain"],
            Profile::Release,
            None,
        )?;
        let folders = run.folders("app")?;
        let bin = folders
            .local
            .parent()
            .context("a launch folder has a parent")?
            .join("bin");
        stage_nsh::stage(&release, &bin)?;
        let shell = bin.join(SHELL_EXE);
        let brain = bin.join(BRAIN_EXE);
        let shell_sha256 = gate_capture::file_sha256(&shell)?;
        let brain_sha256 = gate_capture::file_sha256(&brain)?;
        Ok(Self {
            shell,
            brain,
            shell_sha256,
            brain_sha256,
            folders,
            build,
        })
    }

    fn prepared(run: &Run, release: &Path, pins: Prebuilt) -> Result<Self> {
        let folders = run.folders("app")?;
        let bin = pins.stage(release, &folders)?;
        Ok(Self {
            shell: bin.join(SHELL_EXE),
            brain: bin.join(BRAIN_EXE),
            shell_sha256: pins.shell_sha256,
            brain_sha256: pins.brain_sha256,
            folders,
            build: Duration::ZERO,
        })
    }

    /// The run's identity record: the driver, the images and the identity they were built with.
    fn identity(&self, exe: &Path) -> Result<String> {
        Ok(format!(
            "driver_build_id={}\nidentity={DATA_DIR}\ndriver_sha256={}\nshell_sha256={}\nbrain_sha256={}\nbuild_seconds={:.1}\n",
            kumochi_protocol::BUILD_ID,
            gate_capture::file_sha256(exe)?,
            self.shell_sha256,
            self.brain_sha256,
            self.build.as_secs_f64()
        ))
    }

    fn unchanged(&self) -> Result<()> {
        ensure!(
            gate_capture::file_sha256(&self.shell)? == self.shell_sha256
                && gate_capture::file_sha256(&self.brain)? == self.brain_sha256,
            "release binaries changed during the gate session"
        );
        Ok(())
    }
}

/// The transcript and its evidence folder, which must not exist yet; the gate run creates it.
fn retained_output(mut args: impl Iterator<Item = String>) -> Result<(PathBuf, PathBuf)> {
    let transcript = PathBuf::from(
        args.next()
            .context("task needs an existing create-new redirected path-session.txt")?,
    );
    ensure!(
        args.next().is_none(),
        "task accepts only its transcript path"
    );
    gate_capture::require_transcript(&transcript)?;
    let output = evidence_directory(&transcript)?;
    ensure!(
        !output.try_exists()?,
        "{} already exists; use a new transcript name",
        output.display()
    );
    Ok((transcript, output))
}

/// Begins the gate run in a new evidence folder for the transcript, records the transcript there,
/// runs `body` with the folder, and ends the run.
fn retained_run(
    args: impl Iterator<Item = String>,
    finish: fn(Run, Result<()>) -> Result<()>,
    body: impl FnOnce(&Path, &Run) -> Result<()>,
) -> Result<()> {
    let (transcript, output) = retained_output(args)?;
    let run = Run::begin("gate")?;
    let result = fs::create_dir(&output)
        .and_then(|()| {
            fs::write(
                output.join("transcript.txt"),
                format!(
                    "path={}\nstdout_and_stderr_verified=true\ncreate_new_redirection_required=true\n",
                    transcript.display()
                ),
            )
        })
        .map_err(anyhow::Error::from)
        .and_then(|()| body(&output, &run));
    finish(run, result)
}

pub(crate) fn cold(args: impl Iterator<Item = String>) -> Result<()> {
    cold::run(args)
}

pub(crate) fn draw_timing(args: impl Iterator<Item = String>) -> Result<()> {
    draw_timing::run(args)
}

#[cfg(test)]
mod tests {
    use super::evidence_directory;
    use std::path::{Path, PathBuf};

    #[test]
    fn transcript_and_evidence_are_adjacent_without_overwriting_the_transcript() {
        assert_eq!(
            evidence_directory(Path::new("C:/gate/run-session.txt")).unwrap(),
            PathBuf::from("C:/gate/run")
        );
        for path in ["run-session.txt", "C:/gate/run.txt", "C:/gate/-session.txt"] {
            assert!(
                evidence_directory(Path::new(path)).is_err(),
                "invalid retained transcript location"
            );
        }
    }
}

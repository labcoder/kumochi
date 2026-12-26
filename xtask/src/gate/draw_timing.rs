//! One offline paint timing trial with prepared Gate images, optionally narrated.

mod evidence;
mod skew;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::constants::{
    BRAIN_EXE, DRAW_NARRATED_ENV, DRAW_PAINT_STAMPS_FILE, DRAW_REPLAY_MODEL, LIVE_BUDGET_ENV,
    LIVE_CHATGPT_TEXT_ENV, LIVE_CHATGPT_TEXT_STAMPS_FILE, LIVE_RUN_BIN_DIR, LIVE_RUNS_DIR,
    ProductIdentity, SHELL_EXE,
};
use kumochi_protocol::message::MaxFrameRate;

use super::{observation, retained_run};
use crate::hermetic::{self, Folders, Prebuilt, Run};
use crate::platform::{self, gate_capture};
use crate::session;
use evidence::Shell;

const LIMIT: Duration = Duration::from_secs(90);
const SHELL_LIMIT_MS: u64 = 65_000;
/// When a `NativeShell` trial's shell quits on its own: well after the replay's four steps show.
const NSH_QUIT_MS: u64 = 30_000;

/// A narrated trial's frame cap and the installed models folder its voice comes from.
struct Narration {
    max_frame_rate: u16,
    models: PathBuf,
}

pub(super) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let transcript = args.next().context("draw-timing needs a transcript path")?;
    if transcript == "summarize" {
        return skew::summarize(args);
    }
    hermetic::require_gate(ProductIdentity::ACTIVE)?;
    let mut args = args.peekable();
    let narration = if args.next_if(|arg| arg == "--narrated").is_some() {
        let cap = args.next().context("--narrated needs a frame cap")?;
        Some(Narration {
            max_frame_rate: frame_cap(&cap)?,
            models: args
                .next()
                .context("--narrated needs a models folder")?
                .into(),
        })
    } else {
        None
    };
    let gpui = args.next_if(|arg| arg == "--gpui").is_some();
    let release_mode = args.next_if(|arg| arg == "--prebuilt").is_some();
    let pins = Prebuilt::parse(&mut args)?;
    ensure!(
        args.next().is_none(),
        "unexpected argument after draw-timing pins"
    );
    let exe = std::env::current_exe()?;
    let images = if release_mode {
        pins.release()?
    } else {
        ensure!(
            cfg!(debug_assertions),
            "release draw-timing requires --prebuilt"
        );
        exe.parent()
            .context("missing prebuilt image directory")?
            .to_owned()
    };
    retained_run(
        std::iter::once(transcript),
        Run::finish_discard,
        |output, run| {
            let folders = run.folders("app")?;
            let narration = narration.as_ref();
            let max_frame_rate = narration.map(|n| n.max_frame_rate);
            let (shell, stamps) = if release_mode {
                prepare(&folders, narration, |bin| pins.stage_into(&images, bin))?
            } else {
                prepare(&folders, narration, |bin| {
                    stage_debug(&images, bin, [&pins.shell_sha256, &pins.brain_sha256])
                })?
            };
            fs::write(
                output.join("identity.txt"),
                format!(
                    "driver_build_id={}\nidentity={}\nprofile={}\nshell={}\nnarrated_max_frame_rate={}\ndriver_sha256={}\nshell_sha256={}\nbrain_sha256={}\n",
                    kumochi_protocol::BUILD_ID,
                    ProductIdentity::ACTIVE.data_dir,
                    if release_mode { "release" } else { "debug" },
                    if gpui { "gpui" } else { "nsh" },
                    narration.map_or_else(|| "none".to_owned(), |n| n.max_frame_rate.to_string()),
                    gate_capture::file_sha256(&exe)?,
                    pins.shell_sha256,
                    pins.brain_sha256,
                ),
            )?;
            if !gpui {
                return nsh_trial(output, &shell, &stamps, &folders, max_frame_rate);
            }
            trial(output, &shell, &stamps, &folders, max_frame_rate)
        },
    )
}

/// A narrated trial's frame cap: one of the caps a user can pick.
fn frame_cap(text: &str) -> Result<u16> {
    let fps = text
        .parse()
        .with_context(|| format!("{text:?} isn't a frame cap"))?;
    MaxFrameRate::cap(fps)?;
    Ok(fps)
}

/// Sets up the launch `folders` for the draw replay, with spoken replies and a frame cap when
/// narrated, and stages its images; returns the shell and the stamps file.
fn prepare(
    folders: &Folders,
    narration: Option<&Narration>,
    stage: impl FnOnce(&Path) -> Result<()>,
) -> Result<(PathBuf, PathBuf)> {
    if let Some(narration) = narration {
        crate::voice_assets::place_spoken_replies(&narration.models, &folders.models())?;
        folders.narrate_drawing(narration.max_frame_rate)?;
    } else {
        folders.choose_model("ChatGpt", DRAW_REPLAY_MODEL)?;
    }
    let launch = folders
        .local
        .parent()
        .context("a launch folder has a parent")?
        .join(LIVE_RUNS_DIR)
        .join("1");
    let bin = launch.join(LIVE_RUN_BIN_DIR);
    fs::create_dir_all(&launch)?;
    stage(&bin)?;
    Ok((
        bin.join(SHELL_EXE),
        launch.join(LIVE_CHATGPT_TEXT_STAMPS_FILE),
    ))
}

fn stage_debug(images: &Path, bin: &Path, hashes: [&str; 2]) -> Result<()> {
    fs::create_dir(bin)?;
    for (name, expected) in [SHELL_EXE, BRAIN_EXE].into_iter().zip(hashes) {
        let copy = bin.join(name);
        fs::copy(images.join(name), &copy).with_context(|| format!("copying pinned {name}"))?;
        ensure!(
            gate_capture::file_sha256(&copy)?.eq_ignore_ascii_case(expected),
            "prebuilt {name} SHA-256 does not match its pin; no launch"
        );
    }
    hermetic::require_compatible(&bin.join(SHELL_EXE), hermetic::SHELL_ROLE)?;
    hermetic::require_compatible(&bin.join(BRAIN_EXE), hermetic::BRAIN_ROLE)
}

/// `max_frame_rate` is set for a narrated trial.
fn trial(
    output: &Path,
    shell: &Path,
    stamps: &Path,
    folders: &Folders,
    max_frame_rate: Option<u16>,
) -> Result<()> {
    let before = output.join("environment-before.txt");
    let after = output.join("environment-after.txt");
    fs::write(&before, gate_capture::desktop_metadata()?)?;
    let trace_path = output.join("observer.log");
    let mut observer_arg = OsString::from("--gate-observer=");
    observer_arg.push(&trace_path);
    let end = Instant::now() + LIMIT;
    ensure!(
        platform::processes()?.is_empty(),
        "unexpected product before draw launch"
    );
    let mut child = platform::launch_with(
        shell,
        folders,
        SHELL_LIMIT_MS,
        [observer_arg, "--draw-timing".into()],
        |command| configure(command, max_frame_rate),
    )?;
    let pid = child.id();
    let mut window = None;
    let mut helpers = Vec::new();
    let painted = (|| {
        window = Some(session::discover(&mut child)?);
        helpers = session::owned_helpers(pid)?;
        let brain = helpers
            .iter()
            .find_map(|(role, process, _)| (*role == "brain").then_some(process.pid))
            .context("missing owned brain")?;
        let mut reader = observation::Reader::open(&trace_path, pid)?;
        // A narrated trial also waits for the last sentence, so every final audio row exists.
        while !reader.update().map(|observed| {
            observed.all_painted() && (max_frame_rate.is_none() || observed.last_speech_settled())
        })? {
            ensure!(Instant::now() < end, "draw paint trial deadline exceeded");
            ensure!(
                child.try_wait()?.is_none(),
                "owned shell exited before four draw paints and the last speech"
            );
            sleep(Duration::from_millis(10));
        }
        Ok(brain)
    })();
    let stopped = session::stop_product(Some(&mut child), window, helpers, end);
    let environment = gate_capture::desktop_metadata()
        .and_then(|metadata| fs::write(&after, metadata).map_err(anyhow::Error::from));
    let result = match painted {
        Ok(brain) => stopped.and_then(|()| {
            let observed = observation::read(&trace_path, pid)?;
            let display = display(&before, &after, max_frame_rate)?;
            evidence::report(output, stamps, brain, Shell::Observed(&observed), display)
        }),
        Err(error) => session::combine([Err(error), stopped]),
    };
    session::combine([result, environment])
}

/// The narrated trial's display, whose refresh is the same `before` and `after` it.
fn display(
    before: &Path,
    after: &Path,
    max_frame_rate: Option<u16>,
) -> Result<Option<skew::Display>> {
    let Some(max_frame_rate) = max_frame_rate else {
        return Ok(None);
    };
    let refresh_hz = skew::refresh_hz(&fs::read_to_string(before)?, &fs::read_to_string(after)?)?;
    Ok(Some(skew::Display {
        refresh_hz,
        max_frame_rate,
    }))
}

/// A `NativeShell` trial. The shell has no observer: it asks once, stamps each step's accepted
/// paint beside the brain's receipt, with its speech's onset when `max_frame_rate` makes the trial
/// narrated, and quits on its own: after [`NSH_QUIT_MS`], or [`SHELL_LIMIT_MS`] when the voice has
/// to load and speak first.
fn nsh_trial(
    output: &Path,
    shell: &Path,
    stamps: &Path,
    folders: &Folders,
    max_frame_rate: Option<u16>,
) -> Result<()> {
    let before = output.join("environment-before.txt");
    let after = output.join("environment-after.txt");
    fs::write(&before, gate_capture::desktop_metadata()?)?;
    let end = Instant::now() + LIMIT;
    ensure!(
        platform::processes()?.is_empty(),
        "unexpected product before draw launch"
    );
    let quit_ms = max_frame_rate.map_or(NSH_QUIT_MS, |_| SHELL_LIMIT_MS);
    let mut child = platform::launch_with(shell, folders, quit_ms, ["--draw-timing"], |command| {
        configure(command, max_frame_rate);
    })?;
    let pid = child.id();
    let mut helpers = Vec::new();
    let found = (|| {
        helpers = session::owned_helpers(pid)?;
        helpers
            .iter()
            .find_map(|(role, process, _)| (*role == "brain").then_some(process.pid))
            .context("missing owned brain")
    })();
    let stopped = session::stop_product(Some(&mut child), None, helpers, end);
    let environment = gate_capture::desktop_metadata()
        .and_then(|metadata| fs::write(&after, metadata).map_err(anyhow::Error::from));
    let result = match found {
        Ok(brain) => stopped.and_then(|()| {
            let frequency = gate_capture::qpc_frequency()?;
            let shell = Shell::Stamped {
                paints: &stamps.with_file_name(DRAW_PAINT_STAMPS_FILE),
                pid,
                frequency,
            };
            let display = display(&before, &after, max_frame_rate)?;
            evidence::report(output, stamps, brain, shell, display)
        }),
        Err(error) => session::combine([Err(error), stopped]),
    };
    session::combine([result, environment])
}

/// The launch's environment: only the system folders, the brain's draw receipt and its one-run
/// budget, and the narrated replay when a trial has a frame cap.
fn configure(command: &mut std::process::Command, max_frame_rate: Option<u16>) {
    command.env_clear().envs(
        ["SystemRoot", "WINDIR"]
            .into_iter()
            .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
    );
    command
        .env(LIVE_CHATGPT_TEXT_ENV, "draw")
        .env(LIVE_BUDGET_ENV, "1");
    if max_frame_rate.is_some() {
        command.env(DRAW_NARRATED_ENV, "1");
    }
}

#[cfg(test)]
#[test]
fn a_narrated_trial_takes_only_a_frame_cap_a_user_can_pick() {
    assert_eq!(frame_cap("144").unwrap(), 144);
    assert_eq!(frame_cap("60").unwrap(), 60);
    for (refused, expected) in [
        ("61", "61 isn't a frame rate cap"),
        ("0", "0 isn't a frame rate cap"),
        ("", "\"\" isn't a frame cap"),
        ("65536", "\"65536\" isn't a frame cap"),
        ("-60", "\"-60\" isn't a frame cap"),
    ] {
        assert_eq!(frame_cap(refused).unwrap_err().to_string(), expected);
    }
}

#[cfg(test)]
#[test]
fn release_draw_stages_the_pinned_pair_in_the_owned_live_layout() {
    let dir = crate::scratch::dir("draw-prebuilt-layout");
    let images = dir.join("images");
    fs::create_dir(&images).unwrap();
    let shell = hermetic::image("shell started", ProductIdentity::GATE);
    let brain = hermetic::image("brain started", ProductIdentity::GATE);
    fs::write(images.join(SHELL_EXE), shell.as_bytes()).unwrap();
    fs::write(images.join(BRAIN_EXE), brain.as_bytes()).unwrap();
    let mut hashes = [SHELL_EXE, BRAIN_EXE]
        .into_iter()
        .map(|name| gate_capture::file_sha256(&images.join(name)).unwrap());
    let pins = Prebuilt::parse(&mut hashes).unwrap();
    let app = dir.join("app");
    let folders = Folders::create(&app).unwrap();
    let (staged, stamps) = prepare(&folders, None, |bin| pins.stage_into(&images, bin)).unwrap();
    let launch = app.join(LIVE_RUNS_DIR).join("1");
    assert_eq!(staged, launch.join(LIVE_RUN_BIN_DIR).join(SHELL_EXE));
    assert_eq!(stamps, launch.join(LIVE_CHATGPT_TEXT_STAMPS_FILE));
    assert!(!stamps.exists());
    assert_eq!(fs::read(staged).unwrap(), shell.as_bytes());
    assert_eq!(
        fs::read(launch.join(LIVE_RUN_BIN_DIR).join(BRAIN_EXE)).unwrap(),
        brain.as_bytes()
    );
}

#[cfg(test)]
#[test]
fn draw_trial_a_broken_or_missing_pin_does_not_poison_the_next_claim() {
    for missing in [false, true] {
        let dir = crate::scratch::dir("draw-bad-pin");
        let images = dir.join("images");
        fs::create_dir(&images).unwrap();
        let shell = images.join(SHELL_EXE);
        fs::write(&shell, b"fake shell").unwrap();
        let shell_pin = gate_capture::file_sha256(&shell).unwrap();
        if !missing {
            fs::write(images.join(BRAIN_EXE), b"fake brain").unwrap();
        }
        hermetic::assert_claim_after_refusal(&dir, |output| {
            let folders = Folders::create(&output.join("app")).unwrap();
            let error = prepare(&folders, None, |bin| {
                stage_debug(&images, bin, [&shell_pin, &"0".repeat(64)])
            })
            .unwrap_err();
            assert_eq!(
                error.to_string(),
                if missing {
                    format!("copying pinned {BRAIN_EXE}")
                } else {
                    format!("prebuilt {BRAIN_EXE} SHA-256 does not match its pin; no launch")
                }
            );
            let local = output.join("app/local");
            assert!(
                local.is_dir(),
                "pin failure leaves a cleanable launch folder"
            );
            let app = local.join(ProductIdentity::GATE.data_dir);
            fs::create_dir(&app).unwrap();
            let db = rusqlite::Connection::open(app.join("fixture.sqlite")).unwrap();
            db.execute_batch("CREATE TABLE draw_fixture (id INTEGER);")
                .unwrap();
            Err(error)
        });
    }
}

//! Build the Windows CPU speech libraries, or recheck a kit without fetching or running it.

use std::collections::BTreeMap;
use std::env;
use std::fmt::{self, Write as _};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};
use ring::digest::{SHA256, digest};
use serde::Deserialize;

use crate::file_digest::measure;
use crate::platform::Job;

mod build;

const LOCK: &str = include_str!("voice_engine/engine.lock");
const OPS: &str = include_str!("voice_engine/ops.config");
const RECEIPT: &str = "SHA256SUMS";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    msvc: String,
    sdk: String,
    system: String,
    exports: String,
    sources: BTreeMap<String, Source>,
    mirror: BTreeMap<String, Source>,
    libraries: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Source(u64, String, String);

/// A kit built by another compiler or from another recipe: it isn't damaged, only not this one.
#[derive(Debug)]
pub(crate) struct OtherRecipe;

impl fmt::Display for OtherRecipe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the speech kit is from another compiler or recipe")
    }
}

impl Recipe {
    fn libraries(&self) -> impl Iterator<Item = (&str, String)> {
        self.libraries.iter().flat_map(|(dir, names)| {
            names
                .split_ascii_whitespace()
                .map(move |name| (dir.as_str(), format!("{name}.lib")))
        })
    }

    /// A receipt's first lines: the compiler and every file that decides what the kit holds.
    fn origin(&self) -> Result<String> {
        let mut receipt = format!("VCToolsVersion={}\n", self.msvc);
        for input in [
            LOCK,
            OPS,
            include_str!("voice_engine.rs"),
            include_str!("voice_engine/build.rs"),
        ] {
            for byte in digest(&SHA256, input.as_bytes()).as_ref() {
                write!(receipt, "{byte:02x}")?;
            }
            receipt.push('\n');
        }
        Ok(receipt)
    }

    fn receipt(&self, kit: &Path) -> Result<String> {
        let mut receipt = self.origin()?;
        for (_, name) in self.libraries() {
            let path = kit.join(&name);
            let info = fs::symlink_metadata(&path).with_context(|| format!("missing {name}"))?;
            ensure!(
                info.is_file() && (1..=512 << 20).contains(&info.len()),
                "invalid {name}"
            );
            let (_, hash) = measure(&path)?;
            writeln!(receipt, "{hash}  {name}")?;
        }
        Ok(receipt)
    }

    fn verify(&self, kit: &Path) -> Result<()> {
        ensure!(fs::symlink_metadata(kit)?.is_dir(), "expected a kit folder");
        let mut files = 0;
        for entry in fs::read_dir(kit)? {
            ensure!(entry?.file_type()?.is_file(), "expected only regular files");
            files += 1;
        }
        let found = fs::read_to_string(kit.join(RECEIPT)).context("reading the kit's receipt")?;
        ensure!(found.starts_with(&self.origin()?), OtherRecipe);
        ensure!(files == self.libraries().count() + 1, "wrong kit contents");
        ensure!(found == self.receipt(kit)?, "damaged speech kit");
        Ok(())
    }
}

struct Work {
    dir: PathBuf,
    end: Instant,
}

#[derive(Clone, Copy)]
enum Action {
    Build,
    Verify,
}

impl Work {
    fn run(&self, cmd: &mut Command) -> Result<()> {
        let name = cmd.get_program().to_string_lossy().into_owned();
        let mut child = cmd
            .current_dir(&self.dir)
            .env("GIT_CEILING_DIRECTORIES", &self.dir)
            .stdin(Stdio::null())
            .spawn()
            .with_context(|| format!("starting {name}"))?;
        loop {
            ensure!(Instant::now() < self.end, "speech kit timed out in {name}");
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "{name} failed: {status}");
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn link(&self, recipe: &Recipe, kit: &Path) -> Result<()> {
        self.run(
            Command::new("link.exe")
                .args(["/NOLOGO", "/DLL", "/OPT:REF,ICF", "/OUT:check.dll"])
                .args(
                    recipe
                        .exports
                        .split_ascii_whitespace()
                        .map(|name| format!("/EXPORT:{name}")),
                )
                .args(recipe.libraries().map(|(_, name)| kit.join(name)))
                .args(recipe.system.split_ascii_whitespace()),
        )?;
        let imports = self.dir.join("imports.txt");
        self.run(
            Command::new("dumpbin.exe")
                .args(["/NOLOGO", "/DEPENDENTS", "check.dll"])
                .stdout(fs::File::create_new(&imports)?),
        )?;
        let listing = fs::read_to_string(imports)?.to_ascii_lowercase();
        crate::windows_imports::check("speech kit", &listing)?;
        ensure!(
            !listing.contains("onnxruntime.dll") && !listing.contains("sherpa-onnx-c-api.dll"),
            "speech kit links a shared engine"
        );
        Ok(())
    }

    fn prepare(&self, recipe: &Recipe, root: &Path, action: Action) -> Result<()> {
        let kit = root.join("kit");
        if matches!(action, Action::Verify) || kit.try_exists()? {
            recipe
                .verify(&kit)
                .context("expected a verified kit; remove stale kit and run voice-engine build")?;
            return self.link(recipe, &kit);
        }
        self.compile(recipe, &root.join("sources"))?;
        let stage = self.dir.join("kit");
        fs::create_dir(&stage)?;
        for (dir, name) in recipe.libraries() {
            fs::rename(self.dir.join(dir).join(&name), stage.join(name))?;
        }
        fs::write(stage.join(RECEIPT), recipe.receipt(&stage)?)?;
        recipe.verify(&stage)?;
        self.link(recipe, &stage)?;
        fs::rename(stage, kit)?;
        Ok(())
    }
}

pub(crate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let action = match (args.next().as_deref(), args.next()) {
        (Some("build"), None) => Action::Build,
        (Some("verify"), None) => Action::Verify,
        _ => bail!("expected voice-engine build or voice-engine verify"),
    };
    let lock: Recipe = toml::from_str(LOCK)?;
    let msvc = env::var("VCToolsVersion").context("missing MSVC developer environment")?;
    ensure!(
        env::var("VSCMD_ARG_TGT_ARCH").as_deref() == Ok("x64")
            && msvc.starts_with(&lock.msvc)
            && env::var("WindowsSDKVersion").is_ok_and(|v| v.trim_end_matches('\\') == lock.sdk),
        "use an x64 MSVC {}x developer prompt with SDK {}",
        lock.msvc,
        lock.sdk
    );
    let recipe = Recipe { msvc, ..lock };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("workspace")?
        .join("target/voice-engine");
    fs::create_dir_all(&root)?;
    let job = Job::kill_on_close()?.hold_self()?;
    let work = Work {
        dir: root.join("work"),
        end: Instant::now() + Duration::from_hours(1),
    };
    fs::create_dir(&work.dir)
        .context("speech build busy; remove abandoned work only after it stops")?;
    let result = work.prepare(&recipe, &root, action);
    let cleanup = job
        .end_others(Duration::from_secs(10))
        .and_then(|()| fs::remove_dir_all(&work.dir).context("removing speech work folder"));
    result.and(cleanup)?;
    println!(
        "Verified {} static Windows CPU speech libraries",
        recipe.libraries().count()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    #[test]
    fn a_damaged_archive_is_refused_before_extraction() -> Result<()> {
        let root = crate::scratch::dir("voice-source");
        let file = root.join("input");
        let pin = Source(
            3,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            String::new(),
        );
        fs::write(&file, b"abc")?;
        pin.check(&file)?;
        for data in ["abd", "ab"] {
            fs::write(&file, data)?;
            ensure!(pin.check(&file).is_err(), "accepted {data}");
        }
        Ok(())
    }

    #[test]
    fn the_kit_must_match_the_recipe_and_every_recorded_byte() -> Result<()> {
        let mut recipe: Recipe = toml::from_str(LOCK)?;
        recipe.msvc = "14.50.35717".into();
        let kit = crate::scratch::dir("voice-kit");
        for (_, name) in recipe.libraries() {
            fs::File::create_new(kit.join(&name))?.write_all(name.as_bytes())?;
        }
        ensure!(recipe.verify(&kit).is_err(), "missing receipt accepted");
        let receipt = recipe.receipt(&kit)?;
        fs::write(kit.join(RECEIPT), &receipt)?;
        recipe.verify(&kit)?;
        recipe.msvc = "14.52.37025".into();
        let other = |recipe: &Recipe| recipe.verify(&kit).is_err_and(|e| e.is::<OtherRecipe>());
        ensure!(other(&recipe), "different MSVC not recognized");
        recipe.msvc = "14.50.35717".into();
        fs::write(kit.join(RECEIPT), format!("stale\n{receipt}"))?;
        ensure!(other(&recipe), "stale receipt not recognized");
        fs::write(kit.join(RECEIPT), receipt)?;
        fs::write(kit.join("onnxruntime_session.lib"), "replaced")?;
        let damaged = recipe
            .verify(&kit)
            .expect_err("substituted library accepted");
        ensure!(
            !damaged.is::<OtherRecipe>(),
            "damage taken for another recipe"
        );
        fs::remove_file(kit.join("onnxruntime_session.lib"))?;
        fs::write(kit.join("unexpected.lib"), "extra")?;
        ensure!(recipe.verify(&kit).is_err(), "unlisted library accepted");
        Ok(())
    }
}

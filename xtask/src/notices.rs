//! Generates the shipped Windows dependency and asset notices (docs/development/release.md).

mod graph;
mod licenses;
mod sources;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::voice::{
    GPU_NATIVE_ARCHIVE, GPU_NATIVE_FILES, MODEL_FILES, NATIVE_ARCHIVE_URL, NATIVE_FILES,
};
use serde_json::Value;

use licenses::Policy;

/// The packages the Windows installer is built from and its third-party notices start at, so the
/// package and its notices can't name different shells.
pub(crate) const SHIPPED_PACKAGES: [&str; 2] = ["kumochi-shell-nsh", "kumochi-brain"];

/// The inventory row of the NSIS code Setup carries: its stub, System plug-in and bzip2 decompressor.
const INSTALLER: &str = "installer:nsis-bzip2";

pub(crate) fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let args: Vec<_> = args.collect();
    ensure!(
        args.is_empty() || args == ["--check"],
        "usage: cargo xtask notices [--check]"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("xtask is in the workspace")?;
    let policy = Policy::read(root)?;
    let packages = graph::packages(root)?;
    sources::check_exclusions(&packages)?;
    let mut output = fs::read_to_string(root.join("THIRD-PARTY-NOTICES.md"))?.replace("\r\n", "\n");
    output.push_str("\n\n# Bundled assets\n");
    output.push_str(&assets(root, &policy)?);
    let mut groups: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for package in &packages {
        let name = package["name"].as_str().context("package name missing")?;
        let version = package["version"]
            .as_str()
            .context("package version missing")?;
        for (license, text) in policy.package(package)? {
            groups
                .entry((license, text))
                .or_default()
                .push(format!("{name} {version}"));
        }
    }
    output.push_str("\n# Rust dependencies\n\nThese source-package notices are not an audit of the linked installer.\n");
    for ((license, text), mut names) in groups {
        names.sort();
        names.dedup();
        writeln!(
            output,
            "\n## {license}\n\n{}\n\n{}",
            names.join("\n"),
            text.trim_end()
        )?;
    }
    let path = root.join("assets/licenses/third-party.txt");
    if args.is_empty() {
        fs::write(path, output)?;
    } else {
        ensure!(
            fs::read_to_string(path)
                .context("generate third-party notices first")?
                .replace("\r\n", "\n")
                == output,
            "third-party notices are stale; run cargo xtask notices"
        );
    }
    println!(
        "{} shipped crates; third-party notices {}",
        packages.len(),
        if args.is_empty() {
            "generated"
        } else {
            "current"
        }
    );
    Ok(())
}

fn assets(root: &Path, policy: &Policy) -> Result<String> {
    let inventory: Value = serde_json::from_str(&fs::read_to_string(
        root.join("assets/licenses/inventory.json"),
    )?)?;
    let mut seen = BTreeSet::new();
    let expected: BTreeSet<_> = MODEL_FILES
        .iter()
        .map(|file| format!("model:{}:{}", file.name, file.sha256))
        .chain(
            NATIVE_FILES
                .iter()
                .chain(GPU_NATIVE_FILES)
                .map(|file| format!("native:{}:{}", file.name, file.sha256)),
        )
        .chain([INSTALLER.to_owned()])
        .collect();
    let mut output = String::new();
    for entry in inventory
        .as_array()
        .context("asset inventory must be an array")?
    {
        let field = |key| entry[key].as_str().context("asset inventory field missing");
        let name = field("name")?;
        let license = field("license")?;
        let source = field("source")?;
        policy.asset(name, license)?;
        ensure!(
            source.starts_with("https://"),
            "asset source must be an HTTPS provenance URL"
        );
        for file in entry["files"].as_array().context("asset files missing")? {
            let file = file.as_str().context("asset file must be a string")?;
            ensure!(
                expected.contains(file) && seen.insert(file.to_owned()),
                "unknown or duplicated inventory asset"
            );
            if file.starts_with("model:") {
                let model = MODEL_FILES
                    .iter()
                    .find(|model| format!("model:{}:{}", model.name, model.sha256) == file)
                    .context("unknown model")?;
                ensure!(
                    model.url.starts_with(&format!("{source}/")),
                    "model provenance differs from the inventory"
                );
            } else if let Some(pin) = file.strip_prefix("native:") {
                let cpu = NATIVE_FILES
                    .iter()
                    .any(|n| format!("{}:{}", n.name, n.sha256) == pin);
                let archive = if cpu {
                    NATIVE_ARCHIVE_URL
                } else {
                    GPU_NATIVE_ARCHIVE.url
                };
                ensure!(
                    source == archive,
                    "native archive differs from the inventory"
                );
            } else {
                ensure!(
                    compresses_with_solid_bzip2(include_str!("../windows/installer.nsi")),
                    "Setup's compressor changed: its NSIS notice needs a new license review"
                );
            }
        }
        writeln!(
            output,
            "\n## {name}\n\nLicense: {license}\nSource: {source}\n"
        )?;
        let notices = entry["notices"]
            .as_array()
            .context("asset notices missing")?;
        ensure!(!notices.is_empty(), "asset notice text is missing");
        for notice in notices {
            let notice = notice.as_str().context("notice path must be a string")?;
            let path = Path::new(notice);
            ensure!(
                path.components()
                    .all(|part| matches!(part, std::path::Component::Normal(_))),
                "notice path must stay inside assets/licenses"
            );
            let text = fs::read_to_string(root.join("assets/licenses").join(path))?;
            ensure!(!text.trim().is_empty(), "empty asset notice");
            writeln!(output, "{}", text.replace("\r\n", "\n").trim_end())?;
        }
    }
    ensure!(
        expected == seen,
        "a model, native runtime or the installer lacks an inventory entry"
    );
    Ok(output)
}

/// Whether an NSIS `script` compresses with solid bzip2, the compressor its notice covers.
fn compresses_with_solid_bzip2(script: &str) -> bool {
    script
        .lines()
        .any(|line| line.trim_end() == "SetCompressor /FINAL /SOLID bzip2")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speech_runtime_names_its_exceptions_and_keeps_the_full_notices() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let policy = Policy::read(root).unwrap();
        let output = assets(root, &policy).unwrap();
        let (_, speech) = output
            .split_once("\n## voice-native-runtime\n\nLicense: ")
            .unwrap();
        let (license, speech) = speech.split_once('\n').unwrap();
        let speech = speech.split("\n\nLicense: ").next().unwrap();
        for required in ["Unicode-3.0", "Apache-2.0 WITH LLVM-exception"] {
            assert!(license.split(" AND ").any(|id| id == required), "{license}");
        }
        for exception in [
            "LicenseRef-utf8proc-Unicode-1991-2007",
            "LicenseRef-MurmurHash3-Public-Domain",
            "LicenseRef-RE2-Lucent",
            "CC-BY-3.0",
            "HPND",
            "Unlicense",
            "CC-BY-SA-3.0",
            "CC-BY-SA-4.0",
        ] {
            assert!(
                license.split(" AND ").any(|id| id == exception),
                "{license}"
            );
            for other in ["llama-cpp-vulkan", "parakeet", "other"] {
                assert!(policy.asset(other, exception).is_err(), "{other}");
            }
        }
        for file in [
            "voice-native-runtime.txt",
            "utf8proc-LICENSE.txt",
            "Unicode-3.0.txt",
            "re2-Lucent.txt",
            "supertonic-code-LICENSE.txt",
            "whisper-LICENSE.txt",
            "llama-cpp-LICENSE.txt",
            "wil-libcxx.txt",
            "gsl-lite-LICENSE.txt",
            "MS-STL-LICENSE.txt",
            "ort-float16.txt",
            "CC-BY-3.0.txt",
            "CC-BY-SA-3.0.txt",
            "CC-BY-SA-4.0.txt",
            "onnxruntime-ThirdPartyNotices.txt",
            "onnx-NOTICE.txt",
        ] {
            let text = fs::read_to_string(root.join("assets/licenses").join(file)).unwrap();
            assert!(
                speech.contains(text.replace("\r\n", "\n").trim_end()),
                "{file}"
            );
        }
    }

    #[test]
    fn gradium_model_blocks_carry_the_publishers_attribution_not_gpuis() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let policy = Policy::read(root).unwrap();
        let output = assets(root, &policy).unwrap();
        let apache = fs::read_to_string(root.join("assets/licenses/Apache-2.0.txt"))
            .unwrap()
            .replace("\r\n", "\n");
        for (name, credit) in [
            ("phonon", "Phonon 31M English by Gradium, Apache-2.0."),
            ("juniper", "Juniper voice by Gradium, Apache-2.0."),
        ] {
            let (_, rest) = output.split_once(&format!("\n## {name}\n")).unwrap();
            let block = rest.split_once("\n## ").map_or(rest, |(block, _)| block);
            assert!(block.contains(credit));
            assert!(block.lines().any(|line| line == "License: Apache-2.0"));
            assert!(block.contains("Version 2.0, January 2004"));
            assert!(block.contains(apache.trim_end()));
            assert!(!block.contains("Zed Industries"));
            assert!(!block.to_ascii_lowercase().contains("gpui"));
        }
    }

    /// Any other compressor line fails the NSIS notice's check, which then asks for a license
    /// review; line endings don't matter.
    #[test]
    fn only_solid_bzip2_passes_the_installer_notice() {
        let shipped = include_str!("../windows/installer.nsi");
        assert!(compresses_with_solid_bzip2(shipped));
        assert!(compresses_with_solid_bzip2(&shipped.replace('\n', "\r\n")));
        for other in [
            "SetCompressor /FINAL zlib",
            "SetCompressor /FINAL /SOLID lzma",
            "SetCompressor /FINAL bzip2",
            "; SetCompressor /FINAL /SOLID bzip2",
        ] {
            let changed = shipped.replace("SetCompressor /FINAL /SOLID bzip2", other);
            assert!(!compresses_with_solid_bzip2(&changed), "{other}");
        }
    }

    #[test]
    fn an_added_model_or_removed_inventory_row_fails_coverage() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let policy = Policy::read(root).unwrap();
        let dir = crate::scratch::dir("incomplete-inventory");
        let licenses = dir.join("assets/licenses");
        fs::create_dir_all(&licenses).unwrap();
        fs::write(licenses.join("fixture.txt"), "Fixture notice").unwrap();
        let file = &NATIVE_FILES[0];
        let partial = serde_json::json!([{
            "name": "voice-native-runtime",
            "license": "MIT",
            "source": NATIVE_ARCHIVE_URL,
            "files": [format!("native:{}:{}", file.name, file.sha256)],
            "notices": ["fixture.txt"]
        }]);
        for inventory in [serde_json::json!([]), partial] {
            fs::write(licenses.join("inventory.json"), inventory.to_string()).unwrap();
            let error = assets(&dir, &policy).expect_err("incomplete inventory");
            assert!(error.to_string().contains("inventory"), "{error}");
        }
    }
}

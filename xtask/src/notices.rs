//! Generates dependency and asset notices shared by the Windows and Mac packages
//! (docs/development/release.md).

mod graph;
mod licenses;
mod sources;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use kumochi_protocol::voice::{
    GPU_NATIVE_ARCHIVE, GPU_NATIVE_FILES, MODEL_FILES, NativeFile, mac_arm64,
};
use serde_json::Value;

use licenses::Policy;

pub(crate) const SHELL_PACKAGE: &str = "kumochi-shell-nsh";
pub(crate) const BRAIN_PACKAGE: &str = "kumochi-brain";
pub(crate) const SHIPPED_PACKAGES: [&str; 2] = [SHELL_PACKAGE, BRAIN_PACKAGE];
pub(crate) const MAC_BETA_FEATURE: &str = "kumochi-protocol/mac-bundle-release";
pub(crate) const MAC_PICTURE_FEATURE: &str = "kumochi-brain/picture-helper";
pub(crate) const SPEECH_LIBRARIES: &str = "kumochi-protocol/mac-speech-libraries";
/// Whether Release hears on the Mac, as `ProductIdentity::mac_speech` admits its bundle made with
/// the speech libraries: the beta then requires them, and the notices cover them.
pub(crate) const MAC_BETA_SPEECH: bool = true;
pub(crate) const WINDOWS_SPEECH: &str = "kumochi-brain/windows-speech";
const SPEECH_SOURCES: &str = "https://github.com/labcoder/kumochi/blob/8362db250bf2849f2e081fcdd4c6ac4b1dea3ffe/xtask/src/voice_engine/engine.lock";

/// The Mac's two speech libraries, which only a build made with them carries.
const MAC_NATIVE_FILES: [NativeFile; 2] = [mac_arm64::SHERPA, mac_arm64::ORT];
/// The release archive [`MAC_NATIVE_FILES`] come from, which nothing downloads.
const MAC_NATIVE_ARCHIVE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.1/sherpa-onnx-v2.0.1-osx-arm64-shared-lib.tar.bz2";

/// The inventory row for Setup's NSIS stubs, plug-ins and bzip2 decompressor.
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
    output.push_str("\n\n# Packaged and optional-download assets\n");
    output.push_str(&assets(root, &policy)?);
    output.push_str(&rust_runtime(root)?);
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
    output.push_str("\n# Rust dependencies\n\nSource-package notices for the Windows x64 installer and Apple silicon Mac beta.\nThis combined list includes platform-specific crates and build-host macro inputs;\nit is not an inventory of what is linked into either individual package.\n");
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
        "{} source packages; third-party notices {}",
        packages.len(),
        if args.is_empty() {
            "generated"
        } else {
            "current"
        }
    );
    Ok(())
}

fn rust_runtime(root: &Path) -> Result<String> {
    let toolchain: toml::Value =
        toml::from_str(&fs::read_to_string(root.join("rust-toolchain.toml"))?)?;
    let channel = toolchain
        .get("toolchain")
        .and_then(|toolchain| toolchain.get("channel"))
        .and_then(toml::Value::as_str)
        .context("pinned Rust toolchain channel missing")?;
    ensure!(
        !channel.is_empty()
            && channel
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
        "Rust runtime notices need an exact toolchain version"
    );
    let path = root.join(format!("assets/licenses/rust-runtime-{channel}.txt"));
    let text = fs::read_to_string(path)
        .with_context(|| format!("retain runtime license texts for Rust {channel}"))?;
    ensure!(
        !text.trim().is_empty(),
        "empty Rust {channel} runtime notice"
    );
    Ok(format!("\n{}", text.replace("\r\n", "\n")))
}

fn assets(root: &Path, policy: &Policy) -> Result<String> {
    let inventory: Value = serde_json::from_str(&fs::read_to_string(
        root.join("assets/licenses/inventory.json"),
    )?)?;
    let mut seen = BTreeSet::new();
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/voice_engine/engine.lock");
    let speech = format!("static:speech:{}", crate::file_digest::measure(&lock)?.1);
    let expected: BTreeSet<_> = MODEL_FILES
        .iter()
        .map(|file| format!("model:{}:{}", file.name, file.sha256))
        .chain(
            GPU_NATIVE_FILES
                .iter()
                .chain(&MAC_NATIVE_FILES)
                .map(|file| format!("native:{}:{}", file.name, file.sha256)),
        )
        .chain([INSTALLER.to_owned(), speech.clone()])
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
        let archive = (source == GPU_NATIVE_ARCHIVE.url).then_some(GPU_NATIVE_ARCHIVE.sha256);
        policy.asset(name, license, archive)?;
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
                let archive = if MAC_NATIVE_FILES
                    .iter()
                    .any(|n| format!("{}:{}", n.name, n.sha256) == pin)
                {
                    MAC_NATIVE_ARCHIVE
                } else {
                    GPU_NATIVE_ARCHIVE.url
                };
                ensure!(
                    source == archive,
                    "native archive differs from the inventory"
                );
            } else if file == speech {
                ensure!(
                    name == "voice-native-runtime" && source == SPEECH_SOURCES,
                    "static speech sources differ from the inventory"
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
    fn a_toolchain_bump_cannot_reuse_the_previous_runtime_notice() {
        let root = crate::scratch::dir("rust-runtime-notice");
        let pin = root.join("rust-toolchain.toml");
        let licenses = root.join("assets/licenses");
        fs::create_dir_all(&licenses).unwrap();
        fs::write(&pin, "[toolchain]\nchannel = '1.100.1'\n").unwrap();
        fs::write(
            licenses.join("rust-runtime-1.100.1.txt"),
            "Runtime grant\r\n",
        )
        .unwrap();
        assert_eq!(rust_runtime(root.path()).unwrap(), "\nRuntime grant\n");
        fs::write(pin, "[toolchain]\nchannel = '1.100.2'\n").unwrap();
        let err = rust_runtime(root.path()).expect_err("new pin needs its own grant");
        assert_eq!(
            err.to_string(),
            "retain runtime license texts for Rust 1.100.2"
        );
    }

    /// The license asks every copy to keep this line: the source carries it in the README, and the
    /// installed app in the packaged notices.
    #[test]
    fn the_source_and_the_packaged_notices_carry_the_required_notice() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let notice = format!(
            "Required Notice: {} (https://oscarsanchez.com)",
            kumochi_protocol::constants::COPYRIGHT
        );
        for file in ["README.md", "assets/licenses/third-party.txt"] {
            let text = fs::read_to_string(root.join(file)).unwrap();
            assert!(text.lines().any(|line| line == notice), "{file}");
        }
    }

    #[test]
    fn speech_credits_keep_the_full_notices_and_limit_exceptions_to_named_assets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let policy = Policy::read(root).unwrap();
        let output = assets(root, &policy).unwrap();
        let (_, speech) = output
            .split_once("\n## voice-native-runtime\n\nLicense: ")
            .unwrap();
        let (license, speech) = speech.split_once('\n').unwrap();
        let speech = speech.split("\n\nLicense: ").next().unwrap();
        for id in [
            "Unicode-3.0",
            "LicenseRef-utf8proc-Unicode-1991-2007",
            "LicenseRef-MurmurHash3-Public-Domain",
            "LicenseRef-RE2-Lucent",
            "CC-BY-3.0",
            "Apache-2.0 WITH LLVM-exception",
            "HPND",
            "Unlicense",
            "CC-BY-SA-3.0",
            "CC-BY-SA-4.0",
        ] {
            assert!(license.split(" AND ").any(|term| term == id), "{id}");
            if id != "Unicode-3.0" {
                for other in ["voice-native-runtime-mac", "parakeet", "other"] {
                    assert!(policy.asset(other, id, None).is_err(), "{other}: {id}");
                }
                assert_eq!(
                    policy.asset("llama-cpp-vulkan", id, None).is_ok(),
                    id == "Apache-2.0 WITH LLVM-exception",
                    "{id}"
                );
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
    fn the_vulkan_downloads_nested_exceptions_require_the_reviewed_archive() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let policy = Policy::read(root).unwrap();
        let output = assets(root, &policy).unwrap();
        let gpu = output
            .split_once("\n## llama-cpp-vulkan\n")
            .unwrap()
            .1
            .split_once("\n## nsis\n")
            .unwrap()
            .0;
        for grant in [
            "MIT-0",
            "Unlicense",
            "LicenseRef-Igor-Pavlov-SHA256-Public-Domain",
        ] {
            assert!(
                gpu.lines()
                    .any(|line| line.starts_with("License: ") && line.contains(grant))
            );
            assert!(
                policy
                    .asset("llama-cpp-vulkan", grant, Some(GPU_NATIVE_ARCHIVE.sha256))
                    .is_ok()
            );
            for (name, archive) in [
                ("llama-cpp-vulkan", None),
                ("llama-cpp-vulkan", Some("changed")),
                ("other", Some(GPU_NATIVE_ARCHIVE.sha256)),
            ] {
                assert!(
                    policy.asset(name, grant, archive).is_err(),
                    "{name}: {grant}"
                );
            }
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
        let file = &MAC_NATIVE_FILES[0];
        let partial = serde_json::json!([{
            "name": "voice-native-runtime-mac",
            "license": "MIT",
            "source": MAC_NATIVE_ARCHIVE,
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

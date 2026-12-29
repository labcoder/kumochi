//! Notarizing a `--beta` bundle and its disk image. The task passes notarytool only the
//! keychain profile's name, never the credentials.

use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use kumochi_protocol::constants::ProductIdentity;
use serde_json::Value;

use super::process::{bounded, command, output};
use super::{disk_image, private_output};

/// How notarytool reports a profile name the keychain doesn't hold, before it contacts Apple.
const MISSING: &[u8] = b"No Keychain password item found for profile";
/// notarytool's exit for a missing profile (`EX_UNAVAILABLE`).
const UNAVAILABLE: i32 = 69;
/// The longest notarytool may take to check the profile against Apple.
const CHECK_WAIT: Duration = Duration::from_secs(120);
/// The longest an upload and Apple's verdict may take, so a stalled one fails the task.
const NOTARY_WAIT: Duration = Duration::from_hours(1);
/// The longest `ditto` may take to zip the app for notarization: a few hundred MB on a busy
/// disk is minutes, and a hung one must still fail the task.
const ZIP_WAIT: Duration = Duration::from_mins(5);

/// The keychain profile `xcrun notarytool store-credentials` saves the notary credentials under:
/// the team's, so it's named after the product, not the edition.
pub(super) fn profile() -> String {
    format!("{}-notary", ProductIdentity::RELEASE.object_prefix)
}

fn notarytool(args: &[&str], keychain: Option<&OsStr>) -> Command {
    let mut tool = Command::new("/usr/bin/xcrun");
    tool.args(args);
    if let Some(path) = keychain {
        tool.arg("--keychain").arg(path);
    }
    tool
}

/// Check that Apple accepts the profile's credentials before building.
pub(super) fn check(profile: &str) -> Result<()> {
    let mut history = notarytool(&history_args(profile), hosted_keychain().as_deref());
    readiness(&output("notarytool", &mut history, None, CHECK_WAIT)?)
}

fn hosted_keychain() -> Option<std::ffi::OsString> {
    std::env::var_os("KUMOCHI_NOTARY_KEYCHAIN")
}

fn history_args(profile: &str) -> [&str; 6] {
    [
        "notarytool",
        "history",
        "--keychain-profile",
        profile,
        "--output-format",
        "json",
    ]
}

fn readiness(output: &Output) -> Result<()> {
    if output.status.success() {
        return Ok(());
    }
    if output.status.code() == Some(UNAVAILABLE)
        && output
            .stderr
            .windows(MISSING.len())
            .any(|bytes| bytes == MISSING)
    {
        let profile = profile();
        bail!(
            "notarytool has no keychain profile {profile}; \
             `xcrun notarytool store-credentials {profile}` adds it"
        );
    }
    bail!(
        "notarytool couldn't use its keychain profile ({}, {} bytes of stderr withheld)",
        output.status,
        output.stderr.len()
    )
}

pub(super) fn package(app: &Path, out: &Path, profile: &str, identity: &str) -> Result<()> {
    downloads(
        app,
        out,
        identity,
        disk_image::build,
        |file| {
            let mut submit = notarytool(&submit_args(profile), hosted_keychain().as_deref());
            submit.arg(file);
            accepted(
                &output("notarytool", &mut submit, None, NOTARY_WAIT)?,
                profile,
            )
        },
        command,
    )
}

fn downloads(
    app: &Path,
    out: &Path,
    identity: &str,
    build_image: impl FnOnce(&Path, &Path) -> Result<()>,
    submit: impl Fn(&Path) -> Result<()>,
    run: impl Fn(&str, &[&str], &Path) -> Result<Vec<u8>>,
) -> Result<()> {
    let staple = |path: &Path| -> Result<()> {
        run("/usr/bin/xcrun", &["stapler", "staple"], path).context("stapling the ticket")?;
        run("/usr/bin/xcrun", &["stapler", "validate"], path)
            .context("validating the stapled ticket")?;
        Ok(())
    };
    let upload = out.join("notarize.zip");
    zip(app, &upload)?;
    let verdict = submit(&upload);
    fs::remove_file(upload).context("removing the notarization zip")?;
    verdict.context("notarizing the app")?;
    staple(app)?;

    let work = out.join("package.work");
    private_output(&work)?;
    let name = ProductIdentity::RELEASE.display_name;
    zip(app, &work.join(format!("{name}-arm64.zip")))?;
    let image = work.join(format!("{name}-arm64.dmg"));
    build_image(app, &image)?;
    run(
        "/usr/bin/codesign",
        &["--timestamp", "--sign", identity],
        &image,
    )
    .context("signing the disk image")?;
    run("/usr/bin/codesign", &["--verify", "--strict"], &image)
        .context("verifying the disk image signature")?;
    submit(&image).context("notarizing the disk image")?;
    staple(&image)?;
    fs::rename(work, out.join("package")).context("naming the finished downloads folder")
}

fn zip(app: &Path, file: &Path) -> Result<()> {
    let mut ditto = Command::new("/usr/bin/ditto");
    ditto
        .args([
            "-c",
            "-k",
            "--keepParent",
            "--rsrc",
            "--extattr",
            "--sequesterRsrc",
        ])
        .arg(app)
        .arg(file);
    bounded("ditto", &mut ditto, None, ZIP_WAIT).context("zipping the app")?;
    Ok(())
}

/// notarytool's arguments before the zip or disk image path.
fn submit_args(profile: &str) -> [&str; 7] {
    [
        "notarytool",
        "submit",
        "--keychain-profile",
        profile,
        "--wait",
        "--output-format",
        "json",
    ]
}

/// Apple's verdict from `submit --wait`'s JSON, which must be Accepted from a notarytool that
/// succeeded. A refusal names the submission, whose log says why; the log can quote paths, so it
/// isn't fetched here.
fn accepted(verdict: &Output, profile: &str) -> Result<()> {
    let read: Option<Value> = serde_json::from_slice(&verdict.stdout).ok();
    let Some(status) = read.as_ref().and_then(|read| read["status"].as_str()) else {
        bail!(
            "notarytool gave no verdict ({}, {} bytes of stderr withheld)",
            verdict.status,
            verdict.stderr.len()
        );
    };
    let id = read
        .as_ref()
        .and_then(|read| read["id"].as_str())
        .unwrap_or("unknown");
    ensure!(
        status == "Accepted" && verdict.status.success(),
        "notarization didn't pass ({status}, {}); \
         `xcrun notarytool log {id} --keychain-profile {profile}` says why",
        verdict.status
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::ExitStatus;

    use super::*;

    fn exited(code: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn both_downloads_need_the_stapled_app_and_a_verified_notarized_image() {
        for fail in ["app", "sign", "verify", "image", "staple", "validate", ""] {
            let root = crate::scratch::dir("mac-downloads");
            let app = root.join("Kumochi.app");
            let exe = app.join("Contents/program");
            fs::create_dir_all(app.join("Contents")).unwrap();
            fs::write(&exe, b"program").unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            symlink("program", app.join("Contents/link")).unwrap();
            if fail.is_empty() {
                command("/usr/bin/xattr", &["-w", "com.example.mark", "kept"], &exe).unwrap();
            }
            let ticket = app.join("Contents/ticket");
            let package = root.join("package");
            let build = |source: &Path, image: &Path| {
                fs::copy(source.join("Contents/ticket"), image)?;
                Ok(())
            };
            let submit = |file: &Path| {
                let step = if file == root.join("notarize.zip") {
                    assert!(!ticket.exists());
                    "app"
                } else {
                    assert_eq!(fs::read(file)?, b"verified");
                    "image"
                };
                ensure!(step != fail, "submission refused");
                Ok(())
            };
            let run = |tool: &str, args: &[&str], file: &Path| {
                let target = if file == app { ticket.as_path() } else { file };
                let (step, before, after) = match (tool, args) {
                    ("/usr/bin/codesign", ["--timestamp", "--sign", "identity"]) => {
                        ("sign", "validated", "signed")
                    }
                    ("/usr/bin/codesign", ["--verify", "--strict"]) => {
                        ("verify", "signed", "verified")
                    }
                    ("/usr/bin/xcrun", ["stapler", "staple"]) => ("staple", "", "stapled"),
                    ("/usr/bin/xcrun", ["stapler", "validate"]) => {
                        ("validate", "stapled", "validated")
                    }
                    _ => panic!("unexpected command"),
                };
                ensure!(file == app || step != fail, "failed {step}");
                if !before.is_empty() {
                    assert_eq!(fs::read_to_string(target)?, before);
                }
                fs::write(target, after)?;
                Ok(Vec::new())
            };
            let result = downloads(&app, &root, "identity", build, submit, run);
            assert!(!root.join("notarize.zip").exists());
            if !fail.is_empty() {
                assert!(result.is_err() && !package.exists(), "failed {fail}");
                continue;
            }
            result.unwrap();
            assert_eq!(package.read_dir().unwrap().count(), 2);
            assert_eq!(
                fs::read(package.join("Kumochi-arm64.dmg")).unwrap(),
                b"validated"
            );
            let unpack = root.join("unpacked");
            let mut ditto = Command::new("/usr/bin/ditto");
            ditto
                .args(["-x", "-k"])
                .arg(package.join("Kumochi-arm64.zip"))
                .arg(&unpack);
            bounded("ditto", &mut ditto, None, ZIP_WAIT).unwrap();
            assert_eq!(unpack.read_dir().unwrap().count(), 1);
            let contents = unpack.join("Kumochi.app/Contents");
            assert_eq!(fs::read(contents.join("ticket")).unwrap(), b"validated");
            assert_eq!(
                fs::read_link(contents.join("link")).unwrap(),
                Path::new("program")
            );
            let program = contents.join("program");
            assert_eq!(program.metadata().unwrap().mode() & 0o777, 0o755);
            let mark = command("/usr/bin/xattr", &["-p", "com.example.mark"], &program).unwrap();
            assert_eq!(mark, b"kept\n");
        }
    }

    /// What notarytool 1.1.2 wrote for a profile the keychain doesn't hold, run with the network
    /// denied.
    const NO_PROFILE: &str = "Error: No Keychain password item found for profile: kumochi-notary\n\n\
        Run 'notarytool store-credentials' to create another credential profile.\n";

    #[test]
    fn both_notary_calls_use_the_hosted_jobs_temporary_keychain_only_when_given() {
        let profile = "kumochi-notary";
        for args in [&history_args(profile)[..], &submit_args(profile)[..]] {
            assert!(notarytool(args, None).get_args().eq(args.iter().copied()));
            let hosted = notarytool(args, Some(OsStr::new("private keychain")));
            let expected = args
                .iter()
                .copied()
                .chain(["--keychain", "private keychain"]);
            assert!(hosted.get_args().eq(expected));
        }
    }

    #[test]
    fn the_profile_is_the_products_and_notarytool_gets_only_its_name() {
        assert_eq!(profile(), "kumochi-notary");
        assert_eq!(
            history_args("kumochi-notary"),
            [
                "notarytool",
                "history",
                "--keychain-profile",
                "kumochi-notary",
                "--output-format",
                "json"
            ]
        );
        assert_eq!(
            submit_args("kumochi-notary"),
            [
                "notarytool",
                "submit",
                "--keychain-profile",
                "kumochi-notary",
                "--wait",
                "--output-format",
                "json"
            ]
        );
    }

    #[test]
    fn a_missing_or_unusable_profile_stops_the_beta_before_building() {
        readiness(&exited(0, "{\"history\":[]}", "")).expect("ready");
        let refused = |output: &Output| readiness(output).expect_err("refused").to_string();
        assert_eq!(
            refused(&exited(69, "", NO_PROFILE)),
            "notarytool has no keychain profile kumochi-notary; \
             `xcrun notarytool store-credentials kumochi-notary` adds it"
        );
        assert_eq!(
            refused(&exited(1, "", NO_PROFILE)),
            format!(
                "notarytool couldn't use its keychain profile (exit status: 1, {} bytes of stderr withheld)",
                NO_PROFILE.len()
            )
        );
        assert_eq!(
            refused(&exited(
                69,
                "",
                "Error: HTTP status code: 401. Unable to authenticate."
            )),
            "notarytool couldn't use its keychain profile (exit status: 69, 53 bytes of stderr withheld)"
        );
        assert_eq!(
            refused(&exited(69, "", "")),
            "notarytool couldn't use its keychain profile (exit status: 69, 0 bytes of stderr withheld)"
        );
    }

    #[test]
    fn only_an_accepted_verdict_from_a_notarytool_that_succeeded_passes() {
        let id = "2efe2717-52ef-43a5-96dc-0797e4ca1041";
        let verdict =
            |status: &str| format!(r#"{{"id":"{id}","status":"{status}","message":"m"}}"#);
        assert!(accepted(&exited(0, &verdict("Accepted"), ""), "p").is_ok());
        let refused = |output: &Output| accepted(output, "p").expect_err("refused").to_string();
        let log = format!("`xcrun notarytool log {id} --keychain-profile p` says why");
        assert_eq!(
            refused(&exited(1, &verdict("Invalid"), "")),
            format!("notarization didn't pass (Invalid, exit status: 1); {log}")
        );
        assert_eq!(
            refused(&exited(0, &verdict("In Progress"), "")),
            format!("notarization didn't pass (In Progress, exit status: 0); {log}")
        );
        assert_eq!(
            refused(&exited(1, &verdict("Accepted"), "")),
            format!("notarization didn't pass (Accepted, exit status: 1); {log}")
        );
        assert_eq!(
            refused(&exited(0, r#"{"status":"Rejected"}"#, "")),
            "notarization didn't pass (Rejected, exit status: 0); \
             `xcrun notarytool log unknown --keychain-profile p` says why"
        );
        for stdout in ["", "{", r#"{"id":"x"}"#, r#"{"status":1}"#] {
            assert_eq!(
                refused(&exited(1, stdout, "boom")),
                "notarytool gave no verdict (exit status: 1, 4 bytes of stderr withheld)"
            );
        }
    }
}

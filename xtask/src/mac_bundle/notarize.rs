//! Notarizing a `--beta` bundle with notarytool's keychain profile, and stapling the ticket. The
//! step stays dormant on a Mac without that profile: the task never reads notary credentials
//! itself, and passes notarytool only the profile's name.

use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use kumochi_protocol::constants::ProductIdentity;
use serde_json::Value;

use super::process::{bounded, command, output};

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

/// Whether this Mac can notarize: notarytool lists past submissions with the profile, which also
/// shows Apple accepts its credentials before the build. `false` when the keychain has no such
/// profile; any other failure fails the task, so a broken profile is never taken for none.
pub(super) fn configured(profile: &str) -> Result<bool> {
    let mut history = Command::new("/usr/bin/xcrun");
    history.args(history_args(profile));
    readiness(&output("notarytool", &mut history, None, CHECK_WAIT)?)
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

fn readiness(output: &Output) -> Result<bool> {
    if output.status.success() {
        return Ok(true);
    }
    if output.status.code() == Some(UNAVAILABLE)
        && output
            .stderr
            .windows(MISSING.len())
            .any(|bytes| bytes == MISSING)
    {
        return Ok(false);
    }
    bail!(
        "notarytool couldn't use its keychain profile ({}, {} bytes of stderr withheld)",
        output.status,
        output.stderr.len()
    )
}

/// The line a beta without the profile ends with.
pub(super) fn dormant(profile: &str) -> String {
    format!(
        "not notarized: this Mac has no notarytool keychain profile {profile}; \
         `xcrun notarytool store-credentials {profile}` adds it. Until then the beta has no \
         secure timestamp and Gatekeeper refuses it once it's downloaded to another Mac"
    )
}

/// Zips the signed `app` beside it in `out`, submits the zip with `profile` and waits for Apple's
/// verdict, which must be Accepted, then staples the ticket to `app` and validates it.
pub(super) fn notarize(app: &Path, out: &Path, profile: &str) -> Result<()> {
    let zip = out.join("notarize.zip");
    let mut ditto = Command::new("/usr/bin/ditto");
    ditto.args(["-c", "-k", "--keepParent"]).arg(app).arg(&zip);
    bounded("ditto", &mut ditto, None, ZIP_WAIT).context("zipping the app for notarization")?;
    let mut submit = Command::new("/usr/bin/xcrun");
    submit.args(submit_args(profile)).arg(&zip);
    let verdict = output("notarytool", &mut submit, None, NOTARY_WAIT)
        .context("submitting the app for notarization");
    std::fs::remove_file(&zip).context("removing the notarization zip")?;
    accepted(&verdict?, profile)?;
    command("/usr/bin/xcrun", &["stapler", "staple"], app).context("stapling the ticket")?;
    command("/usr/bin/xcrun", &["stapler", "validate"], app)
        .context("validating the stapled ticket")?;
    Ok(())
}

/// notarytool's arguments before the zip's path.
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

    /// What notarytool 1.1.2 wrote for a profile the keychain doesn't hold, run with the network
    /// denied.
    const NO_PROFILE: &str = "Error: No Keychain password item found for profile: kumochi-notary\n\n\
        Run 'notarytool store-credentials' to create another credential profile.\n";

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
    fn only_notarytools_missing_profile_report_leaves_the_step_dormant() {
        assert!(readiness(&exited(0, "{\"history\":[]}", "")).expect("ready"));
        assert!(!readiness(&exited(69, "", NO_PROFILE)).expect("dormant"));
        let refused = |output: &Output| readiness(output).expect_err("refused").to_string();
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
        assert!(dormant("kumochi-notary").starts_with(
            "not notarized: this Mac has no notarytool keychain profile kumochi-notary; \
             `xcrun notarytool store-credentials kumochi-notary` adds it."
        ));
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

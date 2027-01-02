//! `cargo xtask mac-bundle`: a shell app with the brain nested in it as a background
//! helper, each with its own provisioning profile, and a sandboxed picture helper. All three
//! are signed with Apple Development for Dev (with `--beta`, Developer ID for Release), checked as staged,
//! and its brain launched once to show the system accepts its entitlements. A `--beta` bundle
//! must also be notarized and carry a validated ticket.

use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use kumochi_process::AppleSigner;
use kumochi_protocol::constants::{
    AppleIds, BRAIN_EXE, COPYRIGHT, DOCUMENTS, LIVE_BUDGET_ARG, NSH_SHELL_EXE, PICTURE_EXE,
    ProductIdentity, SHELL_EXE, live_budget_arg, live_budget_count,
};
use serde_json::{Value, json};

use crate::notices::{
    BRAIN_PACKAGE, MAC_BETA_FEATURE, MAC_BETA_SPEECH, MAC_PICTURE_FEATURE, SHELL_PACKAGE,
    SPEECH_LIBRARIES,
};

use plist::{catalog_line, plist};
use process::{bounded, command, pipe, wait_for};

pub(crate) mod disk_image;
mod icon;
mod layout;
mod notarize;
mod plist;
mod process;
mod speech;
mod symbols;
pub(crate) use symbols::copy_symbols;

const APP_ID: &str = "com.apple.application-identifier";
const TEAM_ID: &str = "com.apple.developer.team-identifier";
const GROUPS: &str = "keychain-access-groups";
/// The hardened runtime's exception that lets an app read the microphone at all.
const AUDIO_INPUT: &str = "com.apple.security.device.audio-input";
/// The shell catalog's message that macOS shows when it asks for the microphone.
const MICROPHONE_USAGE: &str = "mac-microphone-usage";
/// The `Info.plist` key macOS reads that text from.
const MICROPHONE_KEY: &str = "NSMicrophoneUsageDescription";
/// The shell's catalogs by language, English first as the fallback.
const CATALOGS: [(&str, &str); 2] = [
    ("en", include_str!("../../locales/en/shell.ftl")),
    ("es", include_str!("../../locales/es/shell.ftl")),
];
/// The debugger entitlement, which no bundle this task builds may carry (K-8).
const GET_TASK_ALLOW: &str = "com.apple.security.get-task-allow";
/// The code directory flag for the hardened runtime (`CS_RUNTIME`).
const RUNTIME: u32 = 0x1_0000;
/// A bare brain launch exits with this on macOS: it's detached, which no Mac build supports.
const UNAVAILABLE: i32 = 69;
const LAUNCH_WAIT: Duration = Duration::from_secs(10);
/// The longest a codesign call may take, so one waiting on a keychain prompt nobody answers ends.
const SIGN_WAIT: Duration = Duration::from_secs(120);
/// The longest a profile or plist tool may take.
const TOOL_WAIT: Duration = Duration::from_secs(30);
/// The longest each Cargo build may take, so a hung build fails packaging instead of stalling it.
const BUILD_WAIT: Duration = Duration::from_mins(90);
/// The workspace profile for the optimized Dev edition.
const PROFILE: &str = "bundle";
/// More development certificates than any profile carries.
const MAX_CERTIFICATES: usize = 64;
/// The default-off features that add the debug-only drawing replay to the brain and the shell.
const FIRST_LIGHT: &str = "kumochi-brain/first-light,kumochi-shell-nsh/first-light";
const FIRST_LIGHT_KEY_PASTE: &str = "kumochi-brain/first-light,kumochi-shell-nsh/first-light,kumochi-shell-nsh/key-paste-acceptance";
const SPEECH_LEAF_FIXTURE: &str = "kumochi-brain/speech-leaf-fixture";
/// The shell's binary target, which the bundle carries as `SHELL_EXE`: its Windows
/// executable's stem.
const NSH_BIN: &str = NSH_SHELL_EXE.split_at(NSH_SHELL_EXE.len() - ".exe".len()).0;
/// The bundled programs: their package, their binary target and the name the bundle carries.
const PROGRAMS: [(&str, &str, &str); 3] = [
    (SHELL_PACKAGE, NSH_BIN, SHELL_EXE),
    (BRAIN_PACKAGE, BRAIN_EXE, BRAIN_EXE),
    (BRAIN_PACKAGE, PICTURE_EXE, PICTURE_EXE),
];

pub(crate) const USAGE: &str =
    "  mac-bundle --prepare-beta <new-dir>
                    Compile the beta with speech, without signing credentials, and save the
                    unsigned programs, their symbols and the commit there. Don't package or launch.
  mac-bundle [--beta --speech-libraries <dir> [--built <dir>]
              | [--first-light] [--live-budget=<count>]
              | [--speech-leaf-fixture] [--speech-libraries <dir>]]
             --identity <sha1> --shell-profile <file> --brain-profile <file> --out <new-dir>
                    --speech-libraries signs the two pinned arm64 dylibs locally, without loading them.
                    Use it in plain Dev or with --speech-leaf-fixture. --beta requires it:
                    Release hears and speaks other languages only with them. Fixtures are Dev only.
                    --built signs what --prepare-beta saved at this commit instead of compiling.
                    --first-light adds the drawing replay;
                    it excludes --beta. Neither connects a Claude subscription.
                    --key-paste adds the legacy stage writer to --first-light only.
                    --live-budget (not with --beta) prints the argument for a
                    separately approved capped shell launch. It does not launch the shell.
                    Build the Dev shell (--beta: Release), nest the brain and
                    sandboxed picture helper, embed the two profiles, sign all three
                    with that Apple Development identity (--beta: Developer ID, with
                    Developer ID profiles), check the signed apps carry no get-task-allow,
                    the hardened runtime and their embedded profiles' App ID prefix and
                    groups, and launch the brain once without arguments: it must
                    exit 69, not be killed.
                    A Release pair opens the real Kumochi data of the macOS login that
                    launches it.
                    --beta requires notarytool's kumochi-notary keychain profile
                    to notarize, staple and validate the app and disk image.
                    The finished disk image and update zip go in package under --out;
                    prints no team, identity, profile or path";

/// Which identity and profiles sign the bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Apple Development, with development profiles.
    Dev,
    /// Developer ID, with Developer ID profiles, for the Release edition.
    Beta,
}

impl Mode {
    fn edition(self) -> (ProductIdentity, AppleIds) {
        match self {
            Self::Dev => (ProductIdentity::DEV, AppleIds::DEV),
            Self::Beta => (ProductIdentity::RELEASE, AppleIds::RELEASE),
        }
    }

    fn build_profile(self) -> &'static str {
        match self {
            Self::Dev => PROFILE,
            Self::Beta => "release",
        }
    }

    fn signer(self) -> AppleSigner {
        match self {
            Self::Dev => AppleSigner::Development,
            Self::Beta => AppleSigner::DeveloperIdApplication,
        }
    }

    fn timestamp(self) -> &'static str {
        match self {
            Self::Beta => "--timestamp",
            Self::Dev => "--timestamp=none",
        }
    }

    fn identity_feature(self) -> &'static str {
        match self {
            Self::Dev => "kumochi-protocol/mac-bundle-dev",
            Self::Beta => MAC_BETA_FEATURE,
        }
    }
}

/// How an app shows itself, which its `Info.plist` sets before any of its code runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ui {
    /// No Dock icon or app menu, as a menu bar app (`LSUIElement`): the shell.
    MenuBar,
    /// No UI at all (`LSBackgroundOnly`): the brain.
    Background,
}

#[derive(Debug, PartialEq, Eq)]
struct Args {
    mode: Mode,
    first_light: bool,
    key_paste: bool,
    speech_leaf_fixture: bool,
    speech_libraries: Option<PathBuf>,
    live_budget: Option<u32>,
    /// What `--prepare-beta` saved, to sign instead of compiling.
    built: Option<PathBuf>,
    identity: String,
    shell_profile: PathBuf,
    brain_profile: PathBuf,
    out: PathBuf,
}

/// What a profile grants, and the exact bytes that were checked, which are the ones embedded.
struct Profile {
    bytes: Vec<u8>,
    team: String,
    /// The App ID prefix, which keychain groups and the App ID start with; usually, but not
    /// always, the team.
    prefix: String,
    /// A Developer ID profile's mark: `ProvisionsAllDevices` is exactly true.
    all_devices: bool,
    /// How many devices a development profile lists; `None` when it lists none.
    devices: Option<usize>,
    entitlements: Value,
    expires: String,
    platforms: Vec<String>,
    /// Uppercase SHA-1 hashes of the certificates it authorizes.
    certificates: Vec<String>,
}

/// Whether an app reads the microphone, which the hardened runtime allows only by exception.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Microphone {
    Reads,
    Unused,
}

/// One signed app: its bundle identifier, its executable and the profile that must authorize it.
struct Role<'a> {
    name: &'a str,
    id: &'a str,
    exe: &'a str,
    profile: Profile,
    ui: Ui,
    microphone: Microphone,
}

pub(crate) fn private_output(out: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(out)
        .context("creating a private output folder, which must not exist")?;
    ensure!(
        out.metadata()?.mode() & 0o777 == 0o700,
        "private output needs mode 0700"
    );
    Ok(())
}

fn load_profile(file: &Path, name: &str) -> Result<Profile> {
    let bytes = std::fs::read(file).with_context(|| format!("reading the {name} profile"))?;
    decode(bytes).with_context(|| format!("decoding the {name} profile"))
}

pub(crate) fn run(args: impl Iterator<Item = String>) -> Result<()> {
    let mut args = args.peekable();
    if args.next_if(|arg| arg == "--prepare-beta").is_some() {
        let dir = args.next().context("--prepare-beta needs a new folder")?;
        ensure!(
            !dir.starts_with("--") && args.next().is_none(),
            "--prepare-beta takes no other options"
        );
        let speech = MAC_BETA_SPEECH.then_some(SPEECH_LIBRARIES);
        let feature = beta_speech(speech, ProductIdentity::RELEASE.update_keys.len())?;
        private_output(Path::new(&dir))?;
        return symbols::save(Path::new(&dir), build(Some(feature), Mode::Beta)?);
    }
    bundle(&parse(args)?)
}

fn beta_speech(speech: Option<&str>, keys: usize) -> Result<&str> {
    let feature = speech.context("Release speech must be enabled before signing")?;
    ensure!(
        keys == 2,
        "both public update keys are required before signing"
    );
    Ok(feature)
}

fn bundle(args: &Args) -> Result<()> {
    let (product, ids) = args.mode.edition();
    let [shell, brain] = roles(
        &ids,
        load_profile(&args.shell_profile, "shell")?,
        load_profile(&args.brain_profile, "brain")?,
    );
    let checked = || check_pair([&shell, &brain], args, ids.instance_group);
    checked()?;
    let (team, prefix) = (&shell.profile.team, &shell.profile.prefix);
    let notary = notarize::profile();
    if args.mode == Mode::Beta {
        notarize::check(&notary)?;
    }

    let archive = args.create_output()?;
    let version = build_version()?;
    let built = match &args.built {
        Some(dir) => symbols::saved(dir)?,
        None => build(args.features(), args.mode)?,
    };
    let shell_app = args.out.join(format!("{}.app", product.display_name));
    let brain_app = shell_app.join(format!("Contents/Helpers/{BRAIN_EXE}.app"));
    for (role, app) in [(&shell, &shell_app), (&brain, &brain_app)] {
        stage(role, app, &built, version).with_context(|| format!("staging the {}", role.name))?;
    }
    // The build can be long, so a profile that expired meanwhile is refused before signing.
    checked()?;
    let (picture_app, sandbox) = stage_picture(&shell_app, &built, version, &args.out, ids.picture)
        .context("staging the picture helper")?;
    sign(&picture_app, &sandbox, &args.identity, args.mode, None)
        .context("signing the picture helper")?;
    let constraint = args
        .speech_libraries
        .as_deref()
        .map(|source| speech::stage(source, &brain_app, args, team))
        .transpose()?;
    for (role, app, constraint) in [
        (&brain, &brain_app, constraint.as_deref()),
        (&shell, &shell_app, None),
    ] {
        let file = args.out.join(format!("{}.entitlements", role.exe));
        std::fs::write(
            &file,
            plist(&entitlements(
                prefix,
                team,
                role.id,
                ids.instance_group,
                role.microphone,
            ))?,
        )?;
        sign(app, &file, &args.identity, args.mode, constraint)
            .with_context(|| format!("signing the {}", role.name))?;
    }
    command(
        "/usr/bin/codesign",
        &["--verify", "--strict", "--deep"],
        &shell_app,
    )
    .context("verifying the shell app")?;
    for (app, id) in [
        (&shell_app, ids.shell),
        (&brain_app, ids.brain),
        (&picture_app, ids.picture),
    ] {
        verify_signer(app, args.mode, team, id, &args.identity)
            .with_context(|| format!("verifying the signer of {id}"))?;
    }
    let (signed, display) = signature(&picture_app)?;
    audit_picture(&signed, &display, ids.picture).context("the signed picture helper")?;
    for (role, app) in [(&brain, &brain_app), (&shell, &shell_app)] {
        audit(app, role.id, ids.instance_group, role.microphone)
            .with_context(|| format!("the signed {}", role.name))?;
    }
    if constraint.is_some() {
        let bytes = speech::verify(&brain_app, &args.identity, team, args.mode)?;
        println!("signed speech libraries: {bytes} bytes");
    }
    if let Some(dir) = archive {
        symbols::archive(&dir, &built, &shell_app, &brain_app, &picture_app)?;
        println!("keep the .symbols folder beside the output on this machine");
    }
    let mut brain_run = Command::new(brain_app.join(format!("Contents/MacOS/{BRAIN_EXE}")));
    launch(&mut brain_run, LAUNCH_WAIT)?;
    println!("signed and verified the bundle; the detached brain refused launch as expected");
    if args.mode == Mode::Beta {
        notarize::package(&shell_app, &args.out, &notary, &args.identity)?;
        println!("installed app: {} bytes", installed_bytes(&shell_app)?);
        println!("notarized and stapled the app and disk image; the downloads are in package");
    }
    if let Some(count) = args.live_budget {
        println!(
            "shell launch argument (pass with open -n <app> --args): {}",
            live_budget_arg(count)
        );
    }
    Ok(())
}

fn installed_bytes(app: &Path) -> Result<u64> {
    let mut total = 0;
    for entry in std::fs::read_dir(app)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        total += if meta.is_dir() {
            installed_bytes(&entry.path())?
        } else {
            ensure!(meta.is_file(), "unexpected entry in the signed app");
            meta.len()
        };
    }
    Ok(total)
}

/// The shell, which will capture the microphone, and the brain nested in it as a background helper.
fn roles(ids: &AppleIds, shell: Profile, brain: Profile) -> [Role<'static>; 2] {
    [
        Role {
            name: "shell",
            id: ids.shell,
            exe: SHELL_EXE,
            profile: shell,
            ui: Ui::MenuBar,
            microphone: Microphone::Reads,
        },
        Role {
            name: "brain",
            id: ids.brain,
            exe: BRAIN_EXE,
            profile: brain,
            ui: Ui::Background,
            microphone: Microphone::Unused,
        },
    ]
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Args> {
    let (mut identity, mut shell, mut brain, mut out) = (None, None, None, None);
    let mut mode = Mode::Dev;
    let (mut first_light, mut key_paste, mut speech_leaf_fixture) = (false, false, false);
    let (mut live_budget, mut speech_libraries, mut built) = (None, None, None);
    while let Some(flag) = args.next() {
        if let Some(value) = flag.strip_prefix(LIVE_BUDGET_ARG) {
            let count =
                live_budget_count(value).context("--live-budget needs a positive u32 count")?;
            ensure!(
                live_budget.replace(count).is_none(),
                "--live-budget given twice"
            );
            continue;
        }
        if flag == "--beta" {
            ensure!(mode == Mode::Dev, "--beta given twice");
            mode = Mode::Beta;
            continue;
        }
        if flag == "--first-light" {
            ensure!(!first_light, "--first-light given twice");
            first_light = true;
            continue;
        }
        if flag == "--key-paste" {
            ensure!(!key_paste, "--key-paste given twice");
            key_paste = true;
            continue;
        }
        if flag == "--speech-leaf-fixture" {
            ensure!(!speech_leaf_fixture, "--speech-leaf-fixture given twice");
            speech_leaf_fixture = true;
            continue;
        }
        let (name, slot) = match flag.as_str() {
            "--identity" => ("--identity", &mut identity),
            "--shell-profile" => ("--shell-profile", &mut shell),
            "--brain-profile" => ("--brain-profile", &mut brain),
            "--out" => ("--out", &mut out),
            "--speech-libraries" => ("--speech-libraries", &mut speech_libraries),
            "--built" => ("--built", &mut built),
            // An unknown argument could be a misplaced hash or path, so it isn't echoed.
            _ => bail!("mac-bundle doesn't take that argument"),
        };
        ensure!(slot.is_none(), "{name} given twice");
        *slot = Some(
            args.next()
                .with_context(|| format!("{name} needs a value"))?,
        );
    }
    let plain_dev = mode == Mode::Dev && !first_light && !key_paste && live_budget.is_none();
    ensure!(
        !speech_leaf_fixture || plain_dev,
        "--speech-leaf-fixture excludes --beta, --first-light, --key-paste and --live-budget"
    );
    ensure!(
        mode == Mode::Beta || speech_libraries.is_none() || plain_dev,
        "--speech-libraries excludes --first-light, --key-paste and --live-budget"
    );
    ensure!(
        !(first_light && mode == Mode::Beta),
        "--first-light builds a Dev bundle only, so it can't be given with --beta"
    );
    ensure!(!key_paste || first_light, "--key-paste needs --first-light");
    ensure!(
        live_budget.is_none() || mode == Mode::Dev,
        "--live-budget excludes --beta"
    );
    ensure!(
        mode == Mode::Dev || speech_libraries.is_some() == MAC_BETA_SPEECH,
        "the beta must include --speech-libraries exactly when release speech is enabled"
    );
    ensure!(
        built.is_none() || mode == Mode::Beta,
        "--built needs --beta"
    );
    Ok(Args {
        mode,
        first_light,
        key_paste,
        speech_leaf_fixture,
        speech_libraries: speech_libraries.map(PathBuf::from),
        live_budget,
        built: built.map(PathBuf::from),
        identity: signing_identity(identity)?,
        shell_profile: shell.context("mac-bundle needs --shell-profile")?.into(),
        brain_profile: brain.context("mac-bundle needs --brain-profile")?.into(),
        out: out.context("mac-bundle needs --out")?.into(),
    })
}

fn signing_identity(value: Option<String>) -> Result<String> {
    let identity = value.context("mac-bundle needs --identity")?;
    // Only an exact certificate hash, so codesign never picks an identity by name.
    ensure!(
        identity.len() == 40 && identity.bytes().all(|b| b.is_ascii_hexdigit()),
        "--identity is a 40-digit SHA-1 certificate hash"
    );
    Ok(identity.to_ascii_uppercase())
}

impl Args {
    fn create_output(&self) -> Result<Option<PathBuf>> {
        if self.mode == Mode::Beta || self.speech_libraries.is_some() {
            private_output(&self.out)?;
        } else {
            std::fs::create_dir(&self.out)
                .context("creating the output folder, which must not exist")?;
        }
        (self.mode == Mode::Beta)
            .then(|| crate::symbols::create(&self.out))
            .transpose()
    }

    /// Extra features selected by the bundle inputs.
    fn features(&self) -> Option<&'static str> {
        if self.speech_leaf_fixture {
            return Some(if self.speech_libraries.is_some() {
                "kumochi-brain/speech-leaf-libraries"
            } else {
                SPEECH_LEAF_FIXTURE
            });
        }
        if self.speech_libraries.is_some() {
            return Some(SPEECH_LIBRARIES);
        }
        self.first_light.then_some(if self.key_paste {
            FIRST_LIGHT_KEY_PASTE
        } else {
            FIRST_LIGHT
        })
    }
}

fn decode(bytes: Vec<u8>) -> Result<Profile> {
    let plist = pipe("/usr/bin/security", &["cms", "-D"], &bytes)?;
    read_profile(bytes, &plist)
}

/// The fields of a decoded profile's property list; `bytes` are the signed ones it came from.
fn read_profile(bytes: Vec<u8>, plist: &[u8]) -> Result<Profile> {
    let field = |key: &str, format: &str, expect: Option<&str>| {
        let mut args = vec!["-extract", key, format];
        if let Some(kind) = expect {
            args.extend(["-expect", kind]);
        }
        args.extend(["-o", "-", "-"]);
        pipe("/usr/bin/plutil", &args, plist).with_context(|| format!("the profile's {key}"))
    };
    let teams = strings("TeamIdentifier", &field("TeamIdentifier", "json", None)?)?;
    let [team] = <[String; 1]>::try_from(teams)
        .ok()
        .context("the profile names one team")?;
    let prefixes = strings(
        "ApplicationIdentifierPrefix",
        &field("ApplicationIdentifierPrefix", "json", None)?,
    )?;
    let [prefix] = <[String; 1]>::try_from(prefixes)
        .ok()
        .context("the profile names one App ID prefix")?;
    // One successful parse decides which optional keys are present: plutil writes each top-level
    // key on its own line, indented by one tab. A present key that then can't be read as its
    // type refuses the profile, so a failed read never passes for an absent key.
    let canonical = pipe(
        "/usr/bin/plutil",
        &["-convert", "xml1", "-o", "-", "-"],
        plist,
    )
    .context("the profile's property list")?;
    let canonical = String::from_utf8_lossy(&canonical);
    let present = |key: &str| {
        canonical.lines().any(|line| {
            line.strip_prefix("\t<key>")
                .and_then(|rest| rest.strip_suffix("</key>"))
                == Some(key)
        })
    };
    let all_devices = present("ProvisionsAllDevices")
        && field("ProvisionsAllDevices", "raw", Some("bool"))
            .ok()
            .context("the profile's ProvisionsAllDevices has the wrong type")?
            .trim_ascii()
            == b"true";
    let devices = if present("ProvisionedDevices") {
        let json = field("ProvisionedDevices", "json", None)
            .ok()
            .context("the profile's ProvisionedDevices has the wrong type")?;
        Some(strings("ProvisionedDevices", &json)?.len())
    } else {
        None
    };
    let mut certificates = Vec::new();
    while certificates.len() < MAX_CERTIFICATES {
        let key = format!("DeveloperCertificates.{}", certificates.len());
        let Ok(encoded) = field(&key, "raw", Some("data")) else {
            break;
        };
        let der = pipe("/usr/bin/base64", &["-D"], &encoded)?;
        let hash = pipe("/usr/bin/shasum", &["-a", "1"], &der)?;
        let hash = String::from_utf8(hash)?;
        let hash = hash
            .split_whitespace()
            .next()
            .context("a certificate hash")?;
        certificates.push(hash.to_ascii_uppercase());
    }
    Ok(Profile {
        bytes,
        team,
        prefix,
        all_devices,
        devices,
        entitlements: object("Entitlements", &field("Entitlements", "json", None)?)?,
        expires: String::from_utf8(field("ExpirationDate", "raw", Some("date"))?)?
            .trim()
            .to_owned(),
        platforms: strings("Platform", &field("Platform", "json", None)?)?,
        certificates,
    })
}

/// A profile field's JSON, which must be an object. A conversion error can quote the value, so
/// only the field is named.
fn object(key: &str, json: &[u8]) -> Result<Value> {
    serde_json::from_slice::<Value>(json)
        .ok()
        .filter(Value::is_object)
        .with_context(|| format!("the profile's {key} has the wrong type"))
}

/// A profile field's JSON, which must be an array of strings, named the same way.
fn strings(key: &str, json: &[u8]) -> Result<Vec<String>> {
    let value: Option<Value> = serde_json::from_slice(json).ok();
    value
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .with_context(|| format!("the profile's {key} has the wrong type"))
}

fn check_pair([shell, brain]: [&Role<'_>; 2], args: &Args, group: &str) -> Result<()> {
    let now = utc_now()?;
    for role in [shell, brain] {
        check(
            &role.profile,
            role.id,
            group,
            &args.identity,
            &now,
            args.mode,
        )
        .with_context(|| format!("the {} profile", role.name))?;
    }
    ensure!(
        shell.profile.team == brain.profile.team,
        "the two profiles belong to different teams"
    );
    ensure!(
        shell.profile.prefix == brain.profile.prefix,
        "the two profiles have different App ID prefixes"
    );
    Ok(())
}

/// The profile is a current macOS one from a well-formed team, for exactly `id`, authorizing
/// `identity`'s certificate, allowing both of the role's keychain groups, and of the kind the mode
/// signs with: Developer ID for beta, development otherwise.
fn check(
    profile: &Profile,
    id: &str,
    group: &str,
    identity: &str,
    now: &str,
    mode: Mode,
) -> Result<()> {
    let team = &profile.team;
    let prefix = &profile.prefix;
    let text = |key| profile.entitlements.get(key).and_then(Value::as_str);
    ensure!(identifier(team), "its team isn't a team identifier");
    ensure!(identifier(prefix), "its App ID prefix isn't one");
    ensure!(
        profile.platforms.iter().any(|platform| platform == "OSX"),
        "it isn't a macOS profile"
    );
    match mode {
        Mode::Beta => ensure!(
            profile.all_devices && profile.devices.is_none(),
            "it isn't a Developer ID profile"
        ),
        Mode::Dev => {
            ensure!(
                !profile.all_devices,
                "it's a Developer ID profile, which needs --beta"
            );
            ensure!(
                profile.devices.is_some_and(|count| count > 0),
                "it isn't a development profile: it lists no devices"
            );
        }
    }
    let (_, ids) = mode.edition();
    ensure!(
        [ids.shell, ids.brain].contains(&id) && group == ids.instance_group,
        "the App ID and keychain group must belong to the signing mode's edition"
    );
    ensure!(utc_seconds(&profile.expires), "its expiry isn't a UTC time");
    // Both are ISO 8601 UTC with seconds, so text order is time order.
    ensure!(profile.expires.as_str() > now, "it has expired");
    ensure!(
        text(TEAM_ID) == Some(team.as_str()),
        "its team doesn't match its entitlements"
    );
    ensure!(
        text(APP_ID) == Some(format!("{prefix}.{id}").as_str()),
        "it isn't for exactly {id}"
    );
    ensure!(
        profile.certificates.iter().any(|hash| hash == identity),
        "it doesn't authorize the signing certificate"
    );
    for wanted in [id, group] {
        ensure!(
            allows(profile, &format!("{prefix}.{wanted}")),
            "it doesn't allow the keychain group {wanted}"
        );
    }
    Ok(())
}

/// Ten uppercase letters or digits, the form of a team and of an App ID prefix.
fn identifier(text: &str) -> bool {
    text.len() == 10
        && text
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Whether the profile grants keychain group `wanted`, exactly or by its prefix's wildcard.
fn allows(profile: &Profile, wanted: &str) -> bool {
    let any = format!("{}.*", profile.prefix);
    profile
        .entitlements
        .get(GROUPS)
        .and_then(Value::as_array)
        .is_some_and(|groups| {
            groups
                .iter()
                .filter_map(Value::as_str)
                .any(|have| have == wanted || have == any)
        })
}

/// K-8 on a signed app as it will ship: read back its signature and its embedded profile, never
/// the ones this task asked for.
fn audit(app: &Path, id: &str, group: &str, microphone: Microphone) -> Result<()> {
    let embedded = std::fs::read(app.join("Contents/embedded.provisionprofile"))
        .context("reading its embedded profile")?;
    let profile = decode(embedded).context("decoding its embedded profile")?;
    let (signed, display) = signature(app)?;
    audited(&profile, &signed, &display, id, group, microphone)
}

fn verify_signer(app: &Path, mode: Mode, team: &str, id: &str, identity: &str) -> Result<()> {
    let requirement = mode
        .signer()
        .requirement(team, id)
        .context("invalid team or identifier")?;
    let pinned = format!("-R={requirement} and certificate leaf = H\"{identity}\"");
    command("/usr/bin/codesign", &["--verify", "--strict", &pinned], app).map(drop)
}

/// An app's signed entitlements, and `codesign -dvvv`'s description of its code directories.
fn signature(app: &Path) -> Result<(Value, Vec<u8>)> {
    let signed = command(
        "/usr/bin/codesign",
        &["-d", "--xml", "--entitlements", "-"],
        app,
    )?;
    Ok((to_json(&signed)?, description(app)?))
}

fn description(app: &Path) -> Result<Vec<u8>> {
    // codesign writes the description to stderr, so the shell moves it to stdout.
    let mut display = Command::new("/bin/sh");
    display
        .args(["-c", "exec /usr/bin/codesign -dvvv \"$1\" 2>&1", "sh"])
        .arg(app);
    bounded("codesign", &mut display, None, SIGN_WAIT)
}

/// The checks `audit` makes, on what it read: no debugger entitlement, the hardened runtime on
/// every code directory, and exactly the App ID, team and groups the embedded profile grants
/// under its own prefix, with the audio-input exception only where `microphone` asks for it.
fn audited(
    profile: &Profile,
    signed: &Value,
    display: &[u8],
    id: &str,
    group: &str,
    microphone: Microphone,
) -> Result<()> {
    let prefix = &profile.prefix;
    ensure!(
        signed.get(GET_TASK_ALLOW).is_none(),
        "it's signed with get-task-allow"
    );
    check_runtime(display)?;
    let app_id = format!("{prefix}.{id}");
    let granted = |key| profile.entitlements.get(key).and_then(Value::as_str);
    ensure!(
        granted(APP_ID) == Some(app_id.as_str()),
        "its embedded profile isn't for {id}"
    );
    ensure!(
        signed.get(APP_ID).and_then(Value::as_str) == Some(app_id.as_str()),
        "its App ID isn't its profile's prefix and {id}"
    );
    check_identifier(display, id)?;
    ensure!(
        granted(TEAM_ID) == Some(profile.team.as_str())
            && signed.get(TEAM_ID).and_then(Value::as_str) == Some(profile.team.as_str()),
        "its team isn't its profile's"
    );
    let groups = [format!("{prefix}.{id}"), format!("{prefix}.{group}")];
    ensure!(
        signed.get(GROUPS) == Some(&json!(groups))
            && groups.iter().all(|wanted| allows(profile, wanted)),
        "its keychain groups aren't its profile's"
    );
    ensure!(
        *signed == entitlements(prefix, &profile.team, id, group, microphone),
        "it carries entitlements beyond its App ID, team and groups"
    );
    Ok(())
}

fn check_runtime(display: &[u8]) -> Result<()> {
    ensure!(thin(display), "it isn't a single-architecture app");
    ensure!(
        one_digest(display),
        "it isn't signed with exactly one code directory"
    );
    ensure!(
        hardened(display),
        "it isn't signed with the hardened runtime"
    );
    Ok(())
}

fn check_identifier(display: &[u8], id: &str) -> Result<()> {
    let text = String::from_utf8_lossy(display);
    let mut identifiers = text
        .lines()
        .filter_map(|line| line.strip_prefix("Identifier="));
    ensure!(
        identifiers.next() == Some(id) && identifiers.next().is_none(),
        "its signed bundle identifier isn't {id}"
    );
    Ok(())
}

/// Whether `codesign -dv` describes a thin Mach-O: one architecture, so the one code directory
/// it shows is the whole signature. A universal app would show only the host's slice.
fn thin(display: &[u8]) -> bool {
    let text = String::from_utf8_lossy(display);
    let mut formats = text.lines().filter_map(|line| line.strip_prefix("Format="));
    formats
        .next()
        .is_some_and(|format| format.contains("Mach-O thin ("))
        && formats.next().is_none()
}

/// Whether `codesign -dvvv` lists exactly one hash choice: a slice signed with several digests
/// has alternate code directories that `-dv` describes as one.
fn one_digest(display: &[u8]) -> bool {
    let text = String::from_utf8_lossy(display);
    let mut choices = text
        .lines()
        .filter_map(|line| line.strip_prefix("Hash choices="));
    choices
        .next()
        .is_some_and(|choice| !choice.is_empty() && !choice.contains(','))
        && choices.next().is_none()
}

/// Whether `codesign -dv` shows exactly one code directory, with the runtime flag.
fn hardened(display: &[u8]) -> bool {
    code_flags(display).is_some_and(|flags| flags & RUNTIME != 0)
}

fn code_flags(display: &[u8]) -> Option<u32> {
    let text = String::from_utf8_lossy(display);
    let mut directories = text
        .lines()
        .filter(|line| line.starts_with("CodeDirectory "));
    let hex = directories.next()?.split_once(" flags=0x")?.1;
    if directories.next().is_some() {
        return None;
    }
    let end = hex
        .find(|c: char| !c.is_ascii_hexdigit())
        .unwrap_or(hex.len());
    u32::from_str_radix(&hex[..end], 16).ok()
}

/// `YYYY-MM-DDTHH:MM:SSZ`, the only form text order compares as time.
fn utc_seconds(text: &str) -> bool {
    let shape = b"0000-00-00T00:00:00Z";
    text.len() == shape.len()
        && text.bytes().zip(shape).all(|(byte, &want)| {
            if want == b'0' {
                byte.is_ascii_digit()
            } else {
                byte == want
            }
        })
}

/// The entitlements a role is signed with: its own App ID under the profile's prefix, which is
/// also its private keychain group, its team, the instance group it shares, and the audio-input
/// exception when it reads the microphone.
fn entitlements(prefix: &str, team: &str, id: &str, group: &str, microphone: Microphone) -> Value {
    let mut signed = json!({
        APP_ID: format!("{prefix}.{id}"),
        TEAM_ID: team,
        GROUPS: [format!("{prefix}.{id}"), format!("{prefix}.{group}")],
    });
    if microphone == Microphone::Reads {
        signed[AUDIO_INPUT] = Value::Bool(true);
    }
    signed
}

/// `CFBundleVersion` for a bundle packaged now: the Unix time in seconds, so `LaunchServices`, which
/// resolves a bundle identifier to its highest-versioned copy, picks the newest build over stale
/// ones that share the Dev identifier.
fn build_version() -> Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .context("reading the time failed")?
        .as_secs())
}

fn app_info(id: &str, exe: &str, version: u64) -> Value {
    json!({
        "CFBundleIdentifier": id,
        "CFBundleExecutable": exe,
        "CFBundlePackageType": "APPL",
        "NSHumanReadableCopyright": COPYRIGHT,
        "LSMinimumSystemVersion": "14.0",
        "CFBundleVersion": version.to_string(),
        "CFBundleShortVersionString": concat!(
            env!("CARGO_PKG_VERSION_MAJOR"), ".",
            env!("CARGO_PKG_VERSION_MINOR"), ".",
            env!("CARGO_PKG_VERSION_PATCH"),
        ),
    })
}

fn info(role: &Role<'_>, version: u64) -> Result<Value> {
    let mut info = app_info(role.id, role.exe, version);
    match role.ui {
        Ui::MenuBar => info["LSUIElement"] = Value::Bool(true),
        Ui::Background => info["LSBackgroundOnly"] = Value::Bool(true),
    }
    if role.ui != Ui::Background {
        info["CFBundleIconFile"] = Value::String(icon::ICON_FILE.to_owned());
    }
    if role.microphone == Microphone::Reads {
        let [(english, catalog), _] = CATALOGS;
        info["CFBundleDevelopmentRegion"] = Value::String(english.to_owned());
        purposes(&mut info, role, catalog)?;
    }
    Ok(info)
}

fn purposes(texts: &mut Value, role: &Role<'_>, catalog: &str) -> Result<()> {
    let product = [ProductIdentity::DEV, ProductIdentity::RELEASE]
        .into_iter()
        .find(|edition| edition.shell_app_id == role.id)
        .context("only a shell has permission prompts")?;
    texts[MICROPHONE_KEY] = Value::String(catalog_line(catalog, MICROPHONE_USAGE)?);
    let localized = catalog.replace("{ $app }", product.display_name);
    let files = catalog_line(&localized, "mac-folder-usage")?;
    for key in [
        "NSDesktopFolderUsageDescription",
        "NSDocumentsFolderUsageDescription",
        "NSDownloadsFolderUsageDescription",
    ] {
        texts[key] = Value::String(files.clone());
    }
    Ok(())
}

/// The texts macOS shows for the app, in every language Kumochi has; the `Info.plist`'s own stay
/// for any other.
fn localize(resources: &Path, role: &Role<'_>) -> Result<()> {
    for (language, catalog) in CATALOGS {
        let folder = resources.join(format!("{language}.lproj"));
        std::fs::create_dir(&folder)?;
        let mut texts = json!({});
        purposes(&mut texts, role, catalog)?;
        std::fs::write(folder.join("InfoPlist.strings"), plist(&texts)?)?;
    }
    Ok(())
}

/// The Cargo arguments of the selected edition's build of the shell and the brain, with `features`
/// when given.
fn build_args(features: Option<&'static str>, mode: Mode) -> Vec<&'static str> {
    let mut args = vec![
        "build",
        "--locked",
        "--profile",
        mode.build_profile(),
        "--message-format=json-render-diagnostics",
        "-p",
        SHELL_PACKAGE,
        "-p",
        BRAIN_PACKAGE,
    ];
    if let Some(features) = features {
        args.extend(["--features", features]);
    }
    args.extend([
        "--features",
        mode.identity_feature(),
        "--features",
        MAC_PICTURE_FEATURE,
    ]);
    args
}

/// The binaries Cargo builds now, by executable name.
fn build(features: Option<&'static str>, mode: Mode) -> Result<Vec<(String, PathBuf)>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("xtask lives inside the workspace")?;
    let shipped = crate::check_core::shipped::Shipped::check(root, build_args(features, mode))?;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut metadata = Command::new(&cargo);
    metadata.args(["metadata", "--format-version", "1", "--no-deps", "--locked"]);
    let metadata: Value =
        serde_json::from_slice(&bounded("cargo metadata", &mut metadata, None, TOOL_WAIT)?)
            .context("Cargo's metadata")?;
    let mut command = Command::new(cargo);
    command.args(shipped.args());
    if mode == Mode::Beta {
        command
            .args(crate::symbols::PROFILE)
            .arg("--config")
            .arg(crate::release_paths::config(root)?);
    }
    // Cargo's diagnostics name local paths, so `bounded` withholds them.
    let stdout = bounded("cargo build", &mut command, None, BUILD_WAIT).with_context(|| {
        let args = shipped
            .args()
            .iter()
            .copied()
            .filter(|arg| !arg.starts_with("--message-format"))
            .collect::<Vec<_>>()
            .join(" ");
        format!("the bundle build failed; `cargo {args}` shows why")
    })?;
    artifacts(&stdout, &members(&metadata)?, mode)
}

/// Each workspace package's opaque Cargo ID, by name.
fn members(metadata: &Value) -> Result<Vec<(String, String)>> {
    let workspace = metadata["workspace_members"]
        .as_array()
        .context("Cargo's workspace members")?;
    let packages = metadata["packages"]
        .as_array()
        .context("Cargo's packages")?;
    Ok(packages
        .iter()
        .filter(|package| workspace.contains(&package["id"]))
        .filter_map(|package| {
            Some((
                package["name"].as_str()?.to_owned(),
                package["id"].as_str()?.to_owned(),
            ))
        })
        .collect())
}

/// Exactly one `compiler-artifact` per bundled binary target, matched by each
/// package's exact ID, by the executable name the bundle carries it as.
fn artifacts(
    stdout: &[u8],
    members: &[(String, String)],
    mode: Mode,
) -> Result<Vec<(String, PathBuf)>> {
    let mut built = Vec::new();
    for (package, exe, staged) in PROGRAMS {
        let id = members
            .iter()
            .find(|(name, _)| name == package)
            .map(|(_, id)| id.as_str())
            .with_context(|| format!("the workspace has no {package}"))?;
        let mut found = stdout
            .split(|&byte| byte == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .filter(|message| {
                let target = &message["target"];
                message["reason"] == "compiler-artifact"
                    && message["package_id"] == id
                    && target["name"] == exe
                    && target["kind"] == json!(["bin"])
            })
            .filter_map(|message| {
                Some((
                    PathBuf::from(message["executable"].as_str()?),
                    message["profile"]["debug_assertions"].as_bool(),
                ))
            });
        let (path, debug) = found
            .next()
            .with_context(|| format!("Cargo built no {exe}"))?;
        ensure!(found.next().is_none(), "Cargo built more than one {exe}");
        ensure!(
            debug == Some(mode == Mode::Dev),
            "Cargo didn't build {exe} for the signing mode's edition"
        );
        built.push((staged.to_owned(), path));
    }
    Ok(built)
}

fn built_exe<'a>(name: &str, built: &'a [(String, PathBuf)]) -> Result<&'a Path> {
    built
        .iter()
        .find(|(target, _)| target == name)
        .map(|(_, path)| path.as_path())
        .with_context(|| format!("Cargo built no {name}"))
}

fn stage_exe(name: &str, app: &Path, built: &[(String, PathBuf)]) -> Result<PathBuf> {
    let exe = built_exe(name, built)?;
    let contents = app.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS"))?;
    std::fs::copy(exe, contents.join("MacOS").join(name))?;
    Ok(contents)
}

fn stage_picture(
    shell: &Path,
    built: &[(String, PathBuf)],
    version: u64,
    out: &Path,
    id: &str,
) -> Result<(PathBuf, PathBuf)> {
    let app = shell.join(format!("Contents/Helpers/{PICTURE_EXE}.app"));
    let contents = stage_exe(PICTURE_EXE, &app, built)?;
    let mut info = app_info(id, PICTURE_EXE, version);
    info["LSBackgroundOnly"] = Value::Bool(true);
    std::fs::write(contents.join("Info.plist"), plist(&info)?)?;
    let file = out.join(format!("{PICTURE_EXE}.entitlements"));
    std::fs::write(&file, plist(&picture_entitlements())?)?;
    Ok((app, file))
}

fn picture_entitlements() -> Value {
    json!({"com.apple.security.app-sandbox": true})
}

fn audit_picture(signed: &Value, display: &[u8], id: &str) -> Result<()> {
    ensure!(
        *signed == picture_entitlements(),
        "the picture helper needs only App Sandbox"
    );
    check_runtime(display)?;
    ensure!(
        code_flags(display) == Some(RUNTIME),
        "unexpected picture helper flags"
    );
    check_identifier(display, id)
}

fn stage(role: &Role<'_>, app: &Path, built: &[(String, PathBuf)], version: u64) -> Result<()> {
    let contents = stage_exe(role.exe, app, built)?;
    std::fs::write(
        contents.join("embedded.provisionprofile"),
        &role.profile.bytes,
    )?;
    std::fs::write(contents.join("Info.plist"), plist(&info(role, version)?)?)?;
    if role.ui != Ui::Background {
        let resources = contents.join("Resources");
        std::fs::create_dir(&resources)?;
        std::fs::write(
            resources.join(format!("{}.icns", icon::ICON_FILE)),
            icon::app_icon()?,
        )?;
        if role.microphone == Microphone::Reads {
            localize(&resources, role)?;
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .context("xtask lives inside the workspace")?;
        for (source, name) in DOCUMENTS {
            std::fs::copy(root.join(source), resources.join(name))
                .with_context(|| format!("staging {name}"))?;
        }
    }
    Ok(())
}

fn sign(
    app: &Path,
    entitlements: &Path,
    identity: &str,
    mode: Mode,
    constraint: Option<&Path>,
) -> Result<()> {
    let entitlements = entitlements
        .to_str()
        .context("an entitlements path that is text")?;
    let mut args = sign_args(entitlements, identity, mode).to_vec();
    if let Some(path) = constraint {
        args.extend([
            "--enforce-constraint-validity",
            "--library-constraint",
            path.to_str().context("a text constraint path")?,
        ]);
    }
    command("/usr/bin/codesign", &args, app).map(drop)
}

/// codesign's arguments before the app. Beta needs a secure timestamp; Dev signs offline.
fn sign_args<'a>(entitlements: &'a str, identity: &'a str, mode: Mode) -> [&'a str; 8] {
    [
        "--force",
        mode.timestamp(),
        "--options",
        "runtime",
        "--entitlements",
        entitlements,
        "--sign",
        identity,
    ]
}

/// Runs `program` once, expecting exit 69 within `wait`. The brain refuses a bare launch with
/// 69, with or without first light; a profile or signature the system refused would kill it
/// before `main`.
fn launch(program: &mut Command, wait: Duration) -> Result<()> {
    let mut child = program
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("launching the signed brain")?;
    let status = wait_for(&mut child, wait)?
        .with_context(|| format!("the signed brain didn't exit within {wait:?}"))?;
    ensure!(
        status.code() == Some(UNAVAILABLE),
        "the signed brain ended with {status}, not {UNAVAILABLE}"
    );
    Ok(())
}

fn to_json(plist: &[u8]) -> Result<Value> {
    let json = pipe(
        "/usr/bin/plutil",
        &["-convert", "json", "-o", "-", "-"],
        plist,
    )?;
    Ok(serde_json::from_slice(&json)?)
}

fn utc_now() -> Result<String> {
    let output = Command::new("/bin/date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()?;
    ensure!(output.status.success(), "reading the time failed");
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

#[cfg(test)]
mod tests;

//! Claude Code's models and what each entry point gets on its command line and in its
//! environment. Pure data and functions: C2 and C5a start the processes, own the jobs and keep
//! [`LaunchData`] alive.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};

use kumochi_protocol::message::Effort;
use sha2::{Digest as _, Sha256};

use super::stream::MAX_NATIVE_TURNS;
use crate::platform::UserFolders;

/// One alias a run may name, with the name the picker shows. It takes text and pictures on every
/// version; a CLI that refuses a picture fails that question.
#[derive(Debug)]
pub(crate) struct ClaudeModel {
    pub(crate) alias: &'static str,
    pub(crate) name: &'static str,
    pub(crate) efforts: &'static [Effort],
}

const EFFORTS: &[Effort] = &[
    Effort::Low,
    Effort::Medium,
    Effort::High,
    Effort::XHigh,
    Effort::Max,
];

/// The owner's list (OSC-742), the same for every version, in the order the picker lists it. Only
/// these reach `--model`. P0's `default` alias is left out: it names no fixed model.
pub(crate) const MODELS: &[ClaudeModel] = &[
    ClaudeModel {
        alias: "sonnet",
        name: "Sonnet",
        efforts: EFFORTS,
    },
    ClaudeModel {
        alias: "opus",
        name: "Opus",
        efforts: EFFORTS,
    },
    ClaudeModel {
        alias: "haiku",
        name: "Haiku",
        efforts: EFFORTS,
    },
    ClaudeModel {
        alias: "fable",
        name: "Fable",
        efforts: EFFORTS,
    },
];

/// The alias a profile with only Claude Code starts on, at `Low`: the owner's default (OSC-742).
pub(crate) const DEFAULT_MODEL: &str = "haiku";

/// The Anthropic profile store's folder in `appdata`, which `ANTHROPIC_CONFIG_DIR` names for every
/// entry point, so a Console sign-in without an API key stays in Kumochi's folder too.
pub(crate) const ANTHROPIC_DIR: &str = "Anthropic";

/// The longest working folder path whose log folder's name is the path itself: a longer one is
/// cut to this and given an ending Kumochi can't derive.
const LOG_NAME_MAX: usize = 200;

/// Where Claude Code keeps the MCP log of a question asked from `work` when it's given the real
/// `home`: a folder no variable moves into Kumochi's. Seen on the macOS builds of 2.1.248 and
/// 2.1.319: its name is `work`'s path with every character but an ASCII letter or digit as `-`.
/// None for a path that isn't ASCII or is longer than [`LOG_NAME_MAX`], where the name wasn't
/// seen to follow that rule; no question may be asked from there.
pub(crate) fn question_log(home: &Path, work: &Path) -> Option<PathBuf> {
    let work = work
        .to_str()
        .filter(|path| path.is_ascii() && path.len() <= LOG_NAME_MAX)?;
    let name: String = work
        .chars()
        .map(|letter| {
            if letter.is_ascii_alphanumeric() {
                letter
            } else {
                '-'
            }
        })
        .collect();
    Some(
        home.join("Library")
            .join("Caches")
            .join("claude-cli-nodejs")
            .join(name),
    )
}

/// A name Claude Code keeps a sign-in under in the login keychain. Only [`keychain_names`] makes
/// one, so it always carries its config folder's own ending: `Claude Code-credentials` alone,
/// which is the person's own entry, can't be one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeychainName(String);

impl KeychainName {
    #[cfg_attr(
        not(any(test, target_os = "macos")),
        expect(dead_code, reason = "only the Mac has a keychain to look a name up in")
    )]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// The two names Claude Code asks the login keychain for when `config` is its
/// `CLAUDE_CONFIG_DIR`; a subscription's sign-in was seen saved under the first. Seen on the
/// macOS builds of 2.1.248 and 2.1.319: each ends in the first eight hex digits of the SHA-256
/// of that path as given. None for a path that isn't absolute or isn't ASCII: Claude Code
/// composes other letters before it hashes, so the names couldn't be told without a guess.
pub(crate) fn keychain_names(config: &Path) -> Option<[KeychainName; 2]> {
    let path = config.to_str().filter(|path| path.is_ascii())?;
    if !config.is_absolute() {
        return None;
    }
    let mut ending = String::with_capacity(8);
    for byte in Sha256::digest(path).iter().take(4) {
        write!(ending, "{byte:02x}").ok()?;
    }
    Some(
        ["Claude Code-credentials", "Claude Code"]
            .map(|name| KeychainName(format!("{name}-{ending}"))),
    )
}

/// Kumochi's folders under its Claude Code folder; C2 creates them and Disconnect removes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnedFolders {
    pub(crate) config: PathBuf,
    pub(crate) profile: PathBuf,
    pub(crate) appdata: PathBuf,
    pub(crate) local_appdata: PathBuf,
    pub(crate) tmp: PathBuf,
    /// Every entry point's working folder but a sign-in's.
    pub(crate) work: PathBuf,
}

/// What a launch is for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum EntryPoint<'a> {
    /// `--version`.
    Version,
    /// `auth status --json`.
    Status,
    /// `auth login`.
    Login,
    /// One question.
    Question {
        /// The launch's `mcp.json`.
        mcp_config: &'a Path,
        /// C5b's frozen `mcp__kumochi__*` set for the launch.
        allowed_tools: &'a BTreeSet<String>,
        /// From C5b's snapshot.
        model: &'a str,
        /// From C5b's snapshot; `None` leaves Claude Code's default.
        effort: Option<&'a str>,
    },
}

/// A launch's arguments and whole environment, owned, so the caller can borrow them into
/// `platform::Launch` with the exe, `folders.work` and stdio. On Windows `Run` adds the jobs.
#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct LaunchData {
    pub(crate) args: Vec<OsString>,
    pub(crate) env: Vec<(OsString, OsString)>,
}

impl fmt::Debug for LaunchData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchData")
            .field("args", &self.args.len())
            .field("env", &self.env.len())
            .finish()
    }
}

/// The documented switches every entry point gets, with their values. Kumochi's server is the only
/// one Claude Code may offer, so a claude.ai sign-in's connectors are never fetched.
const SWITCHES: [(&str, &str); 11] = [
    ("DISABLE_AUTOUPDATER", "1"),
    ("DISABLE_TELEMETRY", "1"),
    ("DISABLE_ERROR_REPORTING", "1"),
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1"),
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
    // Claude Code reads CLAUDE.md from every folder above its working one, and above Kumochi's
    // is the person's own user folder: nothing there is Kumochi's to follow.
    ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1"),
    ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
    // Above `MAX_LAUNCH`, which bounds every wait a call has, so no call times out while its
    // launch lives, and no idle check: a call waiting on the store sends no progress.
    ("MCP_TOOL_TIMEOUT", "300000"),
    ("CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT", "0"),
    // Above every MCP tool's description, which the seed no longer repeats. shortcut: versions
    // before 2.1.280 ignore it and cut `draw`'s at 4096, after its screen marking and
    // first example; a minimum version would stop running every version, so add one only if
    // those versions draw badly.
    ("CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH", "16384"),
];

/// The arguments and environment for `entry`. `system` is `platform::system_env()` and `user`
/// is `platform::user_folders()`: the only values not owned by Kumochi, read from the OS and
/// never from the brain's environment.
pub(crate) fn launch_data(
    folders: &OwnedFolders,
    system: &[(OsString, OsString)],
    user: Option<&UserFolders>,
    entry: &EntryPoint<'_>,
) -> LaunchData {
    let words = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    let args = match *entry {
        EntryPoint::Version => words(&["--version"]),
        EntryPoint::Status => words(&["auth", "status", "--json"]),
        EntryPoint::Login => words(&["auth", "login"]),
        EntryPoint::Question {
            mcp_config,
            allowed_tools,
            model,
            effort,
        } => {
            // P0's order: `--allowedTools` takes every value up to the next switch.
            let mut args = words(&["-p", "--restricted", "--strict-mcp-config", "--mcp-config"]);
            args.push(mcp_config.into());
            args.extend(words(&[
                "--disable-slash-commands",
                "--tools",
                "",
                "--no-session-persistence",
            ]));
            if !allowed_tools.is_empty() {
                args.push("--allowedTools".into());
                args.extend(allowed_tools.iter().map(OsString::from));
            }
            args.extend(words(&[
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
                "--max-turns",
            ]));
            args.push(MAX_NATIVE_TURNS.to_string().into());
            args.extend(words(&[
                "--exclude-dynamic-system-prompt-sections",
                "--model",
                model,
            ]));
            if let Some(effort) = effort {
                args.extend(words(&["--effort", effort]));
            }
            args
        }
    };
    let anthropic = folders.appdata.join(ANTHROPIC_DIR);
    let user_temp;
    // The variables each system's programs read for a user's folders, and whose folders they name.
    let named = if let Some(UserFolders::Home(home)) = user {
        // Only the home is the person's. Claude Code's settings stay in `CLAUDE_CONFIG_DIR`, and
        // what it keeps by the XDG names and in `TMPDIR` stays in Kumochi's folders.
        vec![
            ("HOME", home),
            ("XDG_CONFIG_HOME", &folders.appdata),
            ("XDG_DATA_HOME", &folders.appdata),
            ("XDG_CACHE_HOME", &folders.local_appdata),
            ("XDG_STATE_HOME", &folders.local_appdata),
            ("TMPDIR", &folders.tmp),
        ]
    } else {
        // The browser a sign-in opens inherits these, so it must find the real profile there.
        let (profile, appdata, local_appdata, temp) = match user {
            Some(UserFolders::SignIn {
                profile,
                appdata,
                local_appdata,
                ..
            }) => {
                user_temp = local_appdata.join("Temp");
                (profile, appdata, local_appdata, &user_temp)
            }
            _ => (
                &folders.profile,
                &folders.appdata,
                &folders.local_appdata,
                &folders.tmp,
            ),
        };
        vec![
            ("USERPROFILE", profile),
            ("HOME", &folders.profile),
            ("APPDATA", appdata),
            ("LOCALAPPDATA", local_appdata),
            ("TEMP", temp),
            ("TMP", temp),
        ]
    };
    let env = [
        ("CLAUDE_CONFIG_DIR", &folders.config),
        ("ANTHROPIC_CONFIG_DIR", &anthropic),
    ]
    .into_iter()
    .chain(named)
    .chain([("CLAUDE_CODE_TMPDIR", &folders.tmp)])
    .map(|(name, path)| (name.into(), path.into()))
    .chain(
        SWITCHES
            .into_iter()
            .map(|(name, value)| (name.into(), value.into())),
    )
    .chain(system.iter().cloned())
    .collect();
    LaunchData { args, env }
}

#[cfg(test)]
mod tests;

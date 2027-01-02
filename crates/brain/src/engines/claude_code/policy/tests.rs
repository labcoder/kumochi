use std::collections::BTreeSet;
use std::ffi::OsString;
#[cfg(windows)]
use std::path::Path;
use std::path::PathBuf;

use super::*;

#[test]
fn claude_code_never_times_out_a_call_while_its_launch_lives() {
    let switch = |name| {
        SWITCHES
            .iter()
            .find(|(switch, _)| *switch == name)
            .map(|(_, value)| *value)
    };
    let timeout: u128 = switch("MCP_TOOL_TIMEOUT")
        .expect("pinned")
        .parse()
        .expect("milliseconds");
    assert!(timeout > super::super::supervisor::MAX_LAUNCH.as_millis());
    assert_eq!(switch("CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT"), Some("0"));
}

/// The seed doesn't repeat the tools, so each MCP description must reach the model whole; Claude
/// Code counts the cap in UTF-16 units.
#[test]
fn every_mcp_description_reaches_the_model_whole() {
    let cap: usize = SWITCHES
        .iter()
        .find(|(name, _)| *name == "CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH")
        .map(|(_, value)| *value)
        .expect("pinned")
        .parse()
        .expect("a count");
    let tools = crate::dispatch::mcp_schemas(crate::context::Origin::Kumo);
    assert!(tools.iter().any(|tool| tool.name == "draw"));
    for tool in &tools {
        let units = tool.description.encode_utf16().count();
        assert!(units <= cap, "{} is {units} units", tool.name);
    }
}

/// Versions before 2.1.280 ignore the switch and cut a description at 4,096 UTF-16 units, so
/// what they need to mark a screen has to end before that: the rules and one whole example.
#[test]
fn an_old_claude_code_still_reads_draws_marking_rules_and_first_screen_example() {
    let tools = crate::dispatch::mcp_schemas(crate::context::Origin::Kumo);
    let draw = &tools
        .iter()
        .find(|tool| tool.name == "draw")
        .expect("draw")
        .description;
    let (through_fence, rest) = draw.split_once("```json").expect("an example");
    let (example, _) = rest.split_once("```").expect("closed example");
    let call: serde_json::Value = serde_json::from_str(example).expect("example JSON");
    assert_eq!(call["records"][0]["begin"]["surface"], "screen");
    let end = through_fence.len() + example.len() + "```json```".len();
    let units = draw[..end].encode_utf16().count();
    assert!(units <= 4096, "the first screen example ends at {units}");
}

fn folders() -> OwnedFolders {
    let at = |name: &str| PathBuf::from(format!(r"C:\k\claude-code\{name}"));
    OwnedFolders {
        config: at("config"),
        profile: at("profile"),
        appdata: at("appdata"),
        local_appdata: at("local"),
        tmp: at("tmp"),
        work: at("work"),
    }
}

fn system() -> Vec<(OsString, OsString)> {
    [
        ("SystemRoot", r"C:\Windows"),
        ("SystemDrive", "C:"),
        ("PATH", r"C:\Windows\System32;C:\Windows"),
    ]
    .map(|(name, value)| (name.into(), value.into()))
    .to_vec()
}

fn strings(values: &[OsString]) -> Vec<&str> {
    values
        .iter()
        .map(|value| value.to_str().expect("ascii"))
        .collect()
}

#[test]
fn each_entry_point_gets_exactly_its_arguments() {
    let tools: BTreeSet<String> = ["mcp__kumochi__see", "mcp__kumochi__draw"]
        .map(String::from)
        .into();
    let mcp = PathBuf::from(r"C:\k\engine\0a\work\mcp.json");
    let question = |effort| EntryPoint::Question {
        mcp_config: &mcp,
        allowed_tools: &tools,
        model: "sonnet",
        effort,
    };
    let head = [
        "-p",
        "--restricted",
        "--strict-mcp-config",
        "--mcp-config",
        r"C:\k\engine\0a\work\mcp.json",
        "--disable-slash-commands",
        "--tools",
        "",
        "--no-session-persistence",
        "--allowedTools",
        "mcp__kumochi__draw",
        "mcp__kumochi__see",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--max-turns",
        "8",
        "--exclude-dynamic-system-prompt-sections",
        "--model",
        "sonnet",
    ];
    let args = |entry| launch_data(&folders(), &system(), None, &entry).args;
    assert_eq!(strings(&args(question(None))), head);
    assert_eq!(
        strings(&args(question(Some("high")))),
        [&head[..], &["--effort", "high"]].concat()
    );
    assert_eq!(strings(&args(EntryPoint::Version)), ["--version"]);
    assert_eq!(
        strings(&args(EntryPoint::Status)),
        ["auth", "status", "--json"]
    );
    assert_eq!(strings(&args(EntryPoint::Login)), ["auth", "login"]);

    let none = BTreeSet::new();
    let bare = launch_data(
        &folders(),
        &system(),
        None,
        &EntryPoint::Question {
            mcp_config: &mcp,
            allowed_tools: &none,
            model: "haiku",
            effort: None,
        },
    );
    let without_tools: Vec<&str> = head
        .iter()
        .copied()
        .filter(|word| {
            !["--allowedTools", "mcp__kumochi__draw", "mcp__kumochi__see"].contains(word)
        })
        .map(|word| if word == "sonnet" { "haiku" } else { word })
        .collect();
    assert_eq!(
        strings(&bare.args),
        without_tools,
        "no tools, no switch to swallow the next one, and the built-in tools still off"
    );
}

/// The exact environment a launch gets around `named`, the variables its system reads for a
/// user's folders. The Anthropic folder is joined the way the launch joins it, so its separator
/// is the platform's.
fn environment_around(named: &[(&str, &str)]) -> Vec<(String, String)> {
    let anthropic = PathBuf::from(r"C:\k\claude-code\appdata").join("Anthropic");
    let anthropic = anthropic.to_str().expect("ascii");
    let mut env = vec![
        ("CLAUDE_CONFIG_DIR", r"C:\k\claude-code\config"),
        ("ANTHROPIC_CONFIG_DIR", anthropic),
    ];
    env.extend_from_slice(named);
    env.extend([
        ("CLAUDE_CODE_TMPDIR", r"C:\k\claude-code\tmp"),
        ("DISABLE_AUTOUPDATER", "1"),
        ("DISABLE_TELEMETRY", "1"),
        ("DISABLE_ERROR_REPORTING", "1"),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1"),
        ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
        ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1"),
        ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
        ("MCP_TOOL_TIMEOUT", "300000"),
        ("CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT", "0"),
        ("CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH", "16384"),
        ("SystemRoot", r"C:\Windows"),
        ("SystemDrive", "C:"),
        ("PATH", r"C:\Windows\System32;C:\Windows"),
    ]);
    env.into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// A Windows launch's environment, with `profile`, `appdata`, `local` and `temp` as its user's
/// folders.
fn environment(profile: &str, appdata: &str, local: &str, temp: &str) -> Vec<(String, String)> {
    environment_around(&[
        ("USERPROFILE", profile),
        ("HOME", r"C:\k\claude-code\profile"),
        ("APPDATA", appdata),
        ("LOCALAPPDATA", local),
        ("TEMP", temp),
        ("TMP", temp),
    ])
}

fn env_of(user: Option<&UserFolders>, entry: &EntryPoint<'_>) -> Vec<(String, String)> {
    launch_data(&folders(), &system(), user, entry)
        .env
        .into_iter()
        .map(|(name, value)| {
            (
                name.into_string().expect("ascii"),
                value.into_string().expect("ascii"),
            )
        })
        .collect()
}

#[test]
fn every_entry_point_but_sign_in_gets_only_kumochis_folders() {
    let expected = environment(
        r"C:\k\claude-code\profile",
        r"C:\k\claude-code\appdata",
        r"C:\k\claude-code\local",
        r"C:\k\claude-code\tmp",
    );
    let tools = BTreeSet::new();
    let mcp = PathBuf::from("mcp.json");
    for entry in [
        EntryPoint::Version,
        EntryPoint::Status,
        EntryPoint::Question {
            mcp_config: &mcp,
            allowed_tools: &tools,
            model: "opus",
            effort: None,
        },
    ] {
        assert_eq!(env_of(None, &entry), expected, "{entry:?}");
    }
}

/// On the Mac the real home is the only folder of the person's a launch is told of, a sign-in
/// gets nothing more, and no variable names Kumochi's stand-in profile as a home.
#[test]
fn with_the_real_home_every_entry_point_keeps_kumochis_other_folders() {
    let user = UserFolders::Home(PathBuf::from("/Users/someone"));
    let expected = environment_around(&[
        ("HOME", "/Users/someone"),
        ("XDG_CONFIG_HOME", r"C:\k\claude-code\appdata"),
        ("XDG_DATA_HOME", r"C:\k\claude-code\appdata"),
        ("XDG_CACHE_HOME", r"C:\k\claude-code\local"),
        ("XDG_STATE_HOME", r"C:\k\claude-code\local"),
        ("TMPDIR", r"C:\k\claude-code\tmp"),
    ]);
    let tools = BTreeSet::new();
    let mcp = PathBuf::from("mcp.json");
    for entry in [
        EntryPoint::Version,
        EntryPoint::Status,
        EntryPoint::Login,
        EntryPoint::Question {
            mcp_config: &mcp,
            allowed_tools: &tools,
            model: "opus",
            effort: None,
        },
    ] {
        assert_eq!(env_of(Some(&user), &entry), expected, "{entry:?}");
    }
}

#[test]
fn sign_in_gets_the_users_own_folders_and_kumochis_config() {
    let local_appdata = PathBuf::from(r"D:\Local");
    let temp = local_appdata.join("Temp");
    let user = UserFolders::SignIn {
        profile: PathBuf::from(r"C:\Users\someone"),
        appdata: PathBuf::from(r"C:\Users\someone\AppData\Roaming"),
        local_appdata,
        work: PathBuf::from(r"C:\Windows"),
    };
    assert_eq!(
        env_of(Some(&user), &EntryPoint::Login),
        environment(
            r"C:\Users\someone",
            r"C:\Users\someone\AppData\Roaming",
            r"D:\Local",
            temp.to_str().expect("ascii"),
        )
    );
}

#[cfg(windows)]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test owns the child and holds the spawn lock"
)]
fn the_system_values_come_from_the_os_and_no_parent_path_entry_reaches_the_child() {
    const PROBE: &str = "KUMOCHI_TEST_CLAUDE_PARENT_PATH";
    let planted = r"c:\kumochi-test-parent-path";
    let respelled = "C:/KUMOCHI-TEST-PARENT-PATH";
    if std::env::var_os(PROBE).is_none() {
        let exe = std::env::current_exe().expect("test binary");
        let child = {
            let _spawning = crate::platform::spawn_lock();
            std::process::Command::new(&exe)
                .args([
                    "--exact",
                    "engines::claude_code::policy::tests::the_system_values_come_from_the_os_and_no_parent_path_entry_reaches_the_child",
                ])
                .env_clear()
                .env(PROBE, "1")
                .env("PATH", respelled)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("spawn the isolated PATH probe")
        };
        let output = child.wait_with_output().expect("reap the PATH probe");
        assert!(output.status.success(), "the isolated PATH probe failed");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed;"));
        return;
    }

    let system = crate::platform::system_env().expect("system folders");
    let names: Vec<&str> = system
        .iter()
        .map(|(name, _)| name.to_str().expect("ascii"))
        .collect();
    assert_eq!(names, ["SystemRoot", "SystemDrive", "PATH"]);
    let root = system[0].1.to_str().expect("ascii").to_owned();
    assert_eq!(
        system[1].1,
        OsString::from(&root[..2]),
        "the drive of SystemRoot"
    );
    let path = system[2].1.to_str().expect("ascii");
    let (first, second) = path.split_once(';').expect("two folders");
    assert_eq!(second, root, "then the Windows folder");
    assert_eq!(
        first.to_lowercase(),
        format!(r"{}\system32", root.to_lowercase()),
        "the system folder first"
    );

    let normalized_path =
        |value: &std::ffi::OsStr| value.to_string_lossy().to_lowercase().replace('/', "\\");
    assert!(
        normalized_path(Path::new(respelled).as_os_str()).contains(planted),
        "a forward-slash, upper-case spelling is the same folder"
    );
    let parent = std::env::var_os("PATH").expect("a parent PATH");
    assert_eq!(
        normalized_path(&parent),
        planted,
        "the probe planted its sentinel on PATH"
    );
    let tools = BTreeSet::new();
    let mcp = PathBuf::from("mcp.json");
    let data = launch_data(
        &folders(),
        &system,
        None,
        &EntryPoint::Question {
            mcp_config: &mcp,
            allowed_tools: &tools,
            model: "opus",
            effort: None,
        },
    );
    for (name, value) in &data.env {
        assert!(
            !normalized_path(value).contains(planted),
            "{name:?} carries a parent PATH entry"
        );
    }
}

#[test]
fn launch_data_debug_prints_counts_only() {
    let tools: BTreeSet<String> = ["mcp__kumochi__planted"].map(String::from).into();
    let mcp = PathBuf::from(r"C:\planted\mcp.json");
    let data = launch_data(
        &folders(),
        &system(),
        None,
        &EntryPoint::Question {
            mcp_config: &mcp,
            allowed_tools: &tools,
            model: "planted",
            effort: None,
        },
    );
    let printed = format!("{data:?}");
    assert_eq!(
        printed,
        format!("LaunchData {{ args: {}, env: 23 }}", data.args.len())
    );
}

/// The names follow the rule both builds were seen to use, for a made-up folder. Every name ends
/// in its folder's eight digits, so none is the person's own `Claude Code-credentials`, and a
/// path Claude Code would change before hashing has no name at all.
#[test]
fn keychain_names_always_carry_their_folders_ending() {
    let of = |config: &str| keychain_names(std::path::Path::new(config));
    let names = of("/Users/sam/Library/Application Support/Kumochi/claude-code/config")
        .map(|names| names.map(|name| name.as_str().to_owned()));
    assert_eq!(
        names,
        Some([
            "Claude Code-credentials-a7ed9266".to_owned(),
            "Claude Code-a7ed9266".to_owned()
        ])
    );
    for config in ["/", "/a", "/Users/sam/claude-code/config/", "/ "] {
        for name in of(config).expect("an ASCII absolute path") {
            let (kind, ending) = name.as_str().rsplit_once('-').expect("an ending");
            assert!(["Claude Code-credentials", "Claude Code"].contains(&kind));
            assert_eq!(ending.len(), 8);
            assert!(ending.bytes().all(|digit| digit.is_ascii_hexdigit()));
        }
    }
    assert_eq!(of(""), None);
    assert_eq!(of("claude-code/config"), None);
    assert_eq!(of("/Users/s\u{e4}m/claude-code/config"), None);
    assert_eq!(of("/Users/sa\u{308}m/claude-code/config"), None);
}

/// The names are the ones Claude Code was seen to make. Past 200 characters it cuts the name and
/// adds an ending of its own, and a letter outside ASCII wasn't seen to follow the rule at all:
/// for both there's no name, so nothing is deleted by a guess.
#[test]
fn a_questions_log_folder_is_named_only_for_a_path_seen_to_name_it() {
    let home = std::path::Path::new("/Users/sam");
    let logs = home.join("Library/Caches/claude-cli-nodejs");
    let named = |work: &str| question_log(home, std::path::Path::new(work));
    assert_eq!(
        named("/Users/sam/Library/Application Support/Kumochi_Pr+o~o,f=@(x)/claude-code/work"),
        Some(
            logs.join(
                "-Users-sam-Library-Application-Support-Kumochi-Pr-o-o-f---x--claude-code-work"
            )
        )
    );
    let long = |len: usize| format!("/{}", "a".repeat(len - 1));
    assert_eq!(
        named(&long(200)),
        Some(logs.join(format!("-{}", "a".repeat(199))))
    );
    assert_eq!(named(&long(201)), None);
    assert_eq!(named("/Users/sam/Kumochi Pr\u{f6}of/work"), None);
}

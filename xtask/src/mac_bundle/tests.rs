use std::time::Instant;

use super::*;

const TEAM: &str = "ABCDE12345";
const NOW: &str = "2026-11-26T06:00:00Z";
const BRAIN: &str = "ai.kumochi.dev.brain";
const GROUP: &str = "ai.kumochi.dev.instance";
const SHA1: &str = "0123456789ABCDEF0123456789ABCDEF01234567";
const BUILD: u64 = 1_765_920_000;

fn args(list: &[&str]) -> Result<Args> {
    parse(list.iter().map(|&arg| arg.to_owned()))
}

fn profile(entitlements: Value) -> Profile {
    Profile {
        bytes: Vec::new(),
        team: TEAM.to_owned(),
        prefix: TEAM.to_owned(),
        all_devices: false,
        devices: Some(1),
        entitlements,
        expires: "2027-11-23T04:40:22Z".to_owned(),
        platforms: vec!["OSX".to_owned()],
        certificates: vec![
            "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF".to_owned(),
            SHA1.to_owned(),
        ],
    }
}

fn granted(groups: &[&str]) -> Value {
    json!({ APP_ID: format!("{TEAM}.{BRAIN}"), TEAM_ID: TEAM, GROUPS: groups })
}

fn wildcard() -> Profile {
    profile(granted(&[&format!("{TEAM}.*")]))
}

#[test]
fn a_development_profile_cannot_stage_a_release_app_id() {
    for id in ["ai.kumochi.shell", "ai.kumochi.brain"] {
        let mut release = wildcard();
        release.entitlements[APP_ID] = json!(format!("{TEAM}.{id}"));
        assert_eq!(
            check(&release, id, "ai.kumochi.instance", SHA1, NOW, Mode::Dev)
                .expect_err("development signs only the Dev edition")
                .to_string(),
            "the App ID and keychain group must belong to the signing mode's edition"
        );
    }
}

fn refusal(profile: &Profile) -> String {
    check(profile, BRAIN, GROUP, SHA1, NOW, Mode::Dev)
        .expect_err("refused")
        .to_string()
}

fn role(id: &'static str, exe: &'static str) -> Role<'static> {
    Role {
        name: "role",
        id,
        exe,
        profile: wildcard(),
        ui: Ui::MenuBar,
        microphone: Microphone::Unused,
    }
}

#[test]
fn beta_preparation_requires_speech_and_both_public_update_keys() {
    let speech = Some(SPEECH_LIBRARIES);
    assert!(beta_speech(None, 2).is_err());
    assert!(beta_speech(speech, 0).is_err());
    assert!(beta_speech(speech, 1).is_err());
    assert_eq!(beta_speech(speech, 2).unwrap(), SPEECH_LIBRARIES);
}

#[test]
fn beta_preparation_does_not_accept_signing_options() {
    let args = ["--prepare-beta", "--identity", SHA1].map(str::to_owned);
    let error = run(args.into_iter()).unwrap_err();
    assert_eq!(error.to_string(), "--prepare-beta takes no other options");
}

#[test]
fn every_input_is_named_once_and_the_identity_is_an_exact_hash() {
    let lower = SHA1.to_ascii_lowercase();
    let full = [
        "--identity",
        lower.as_str(),
        "--shell-profile",
        "s",
        "--brain-profile",
        "b",
        "--out",
        "o",
    ];
    assert_eq!(
        args(&full).expect("complete"),
        Args {
            mode: Mode::Dev,
            first_light: false,
            key_paste: false,
            speech_leaf_fixture: false,
            speech_libraries: None,
            live_budget: None,
            built: None,
            identity: SHA1.to_owned(),
            shell_profile: "s".into(),
            brain_profile: "b".into(),
            out: "o".into(),
        }
    );
    let refused = |list: &[&str]| args(list).expect_err("refused").to_string();
    assert_eq!(refused(&full[2..]), "mac-bundle needs --identity");
    assert_eq!(refused(&full[..6]), "mac-bundle needs --out");
    assert_eq!(
        refused(&[&full[..], &["--out", "p"]].concat()),
        "--out given twice"
    );
    assert_eq!(refused(&["--out"]), "--out needs a value");
    assert_eq!(
        refused(&[SHA1, "--out", "o"]),
        "mac-bundle doesn't take that argument"
    );
    for identity in [
        &SHA1[1..],
        &format!("{}g", &SHA1[1..]),
        "Apple Development: Someone",
    ] {
        let mut list = full.to_vec();
        list[1] = identity;
        assert_eq!(
            refused(&list),
            "--identity is a 40-digit SHA-1 certificate hash"
        );
    }
}

#[test]
fn only_a_dev_bundle_stages_an_explicit_live_budget_argument() {
    let base = [
        "--identity",
        SHA1,
        "--shell-profile",
        "s",
        "--brain-profile",
        "b",
        "--out",
        "o",
    ];
    let parse = |flags: &[&str]| args(&[&base[..], flags].concat());
    assert_eq!(
        parse(&["--live-budget=1"])
            .expect("capped Dev bundle")
            .live_budget
            .map(live_budget_arg),
        Some("--live-budget=1".to_owned())
    );
    for (flags, why) in [
        (
            &["--beta", "--live-budget=1"][..],
            "--live-budget excludes --beta",
        ),
        (
            &["--live-budget=4294967296"],
            "--live-budget needs a positive u32 count",
        ),
        (
            &["--live-budget=0"],
            "--live-budget needs a positive u32 count",
        ),
        (
            &["--live-budget=1", "--live-budget=2"],
            "--live-budget given twice",
        ),
    ] {
        assert_eq!(parse(flags).expect_err("must refuse").to_string(), why);
    }
}

#[test]
fn only_a_beta_signs_a_build_it_is_given() {
    let base = [
        "--identity",
        SHA1,
        "--shell-profile",
        "s",
        "--brain-profile",
        "b",
        "--out",
        "o",
        "--built",
        "d",
    ];
    assert_eq!(
        args(&base)
            .expect_err("a Dev bundle builds its own")
            .to_string(),
        "--built needs --beta"
    );
    let beta = args(&[&base[..], &["--beta", "--speech-libraries", "l"]].concat());
    assert_eq!(beta.expect("a beta").built, Some("d".into()));
}

#[test]
fn a_current_macos_profile_for_exactly_the_app_and_certificate_passes() {
    let exact = [format!("{TEAM}.{BRAIN}"), format!("{TEAM}.{GROUP}")];
    for groups in [vec![format!("{TEAM}.*")], exact.to_vec()] {
        let groups: Vec<&str> = groups.iter().map(String::as_str).collect();
        check(
            &profile(granted(&groups)),
            BRAIN,
            GROUP,
            SHA1,
            NOW,
            Mode::Dev,
        )
        .expect("allowed");
    }
}

#[test]
fn a_profile_that_doesnt_authorize_the_app_is_refused() {
    let mut expired = wildcard();
    expired.expires = NOW.to_owned();
    assert_eq!(refusal(&expired), "it has expired");
    for text in [
        "2027-11-23 04:40:22Z",
        "2027-11-23T04:40:22",
        "9999-99-99T99:99:99+0",
    ] {
        let mut odd = wildcard();
        odd.expires = text.to_owned();
        assert_eq!(refusal(&odd), "its expiry isn't a UTC time");
    }

    let mut ios = wildcard();
    ios.platforms = vec!["iOS".to_owned()];
    assert_eq!(refusal(&ios), "it isn't a macOS profile");

    for team in ["ABCDE1234", "ABCDE123456", "abcde12345", "ABCDE<1234"] {
        let mut odd = wildcard();
        odd.team = team.to_owned();
        assert_eq!(refusal(&odd), "its team isn't a team identifier");
    }

    let mut other_team = wildcard();
    other_team.entitlements[TEAM_ID] = json!("ZYXWV98765");
    assert_eq!(
        refusal(&other_team),
        "its team doesn't match its entitlements"
    );

    for app in [
        format!("{TEAM}.*"),
        format!("{TEAM}.ai.kumochi.dev.shell"),
        BRAIN.to_owned(),
    ] {
        let mut odd = wildcard();
        odd.entitlements[APP_ID] = json!(app);
        assert_eq!(refusal(&odd), "it isn't for exactly ai.kumochi.dev.brain");
    }

    let mut other_certificate = wildcard();
    other_certificate.certificates.pop();
    assert_eq!(
        refusal(&other_certificate),
        "it doesn't authorize the signing certificate"
    );

    let own_only = format!("{TEAM}.{BRAIN}");
    for (groups, missing) in [
        (vec![own_only.as_str()], GROUP),
        (vec!["ZYXWV98765.*"], BRAIN),
        (vec![], BRAIN),
    ] {
        assert_eq!(
            refusal(&profile(granted(&groups))),
            format!("it doesn't allow the keychain group {missing}")
        );
    }
    let mut no_groups = wildcard();
    no_groups
        .entitlements
        .as_object_mut()
        .expect("an object")
        .remove(GROUPS);
    assert_eq!(
        refusal(&no_groups),
        "it doesn't allow the keychain group ai.kumochi.dev.brain"
    );
}

#[test]
fn each_role_is_signed_for_its_own_group_and_the_shared_one() {
    assert_eq!(
        entitlements(TEAM, TEAM, BRAIN, GROUP, Microphone::Unused),
        json!({
            "com.apple.application-identifier": "ABCDE12345.ai.kumochi.dev.brain",
            "com.apple.developer.team-identifier": "ABCDE12345",
            "keychain-access-groups": [
                "ABCDE12345.ai.kumochi.dev.brain",
                "ABCDE12345.ai.kumochi.dev.instance"
            ],
        })
    );
}

#[test]
fn only_the_brain_is_a_background_app_and_both_plists_read_back() {
    let brain = Role {
        ui: Ui::Background,
        ..role(BRAIN, BRAIN_EXE)
    };
    let shell = role("ai.kumochi.dev.shell", SHELL_EXE);
    let version = env!("CARGO_PKG_VERSION").split(['-', '+']).next().unwrap();
    let base = |id: &str, exe: &str| {
        json!({
            "CFBundleIdentifier": id,
            "CFBundleExecutable": exe,
            "CFBundlePackageType": "APPL",
            "NSHumanReadableCopyright": COPYRIGHT,
            "CFBundleVersion": "1765920000",
            "CFBundleShortVersionString": version,
            "LSMinimumSystemVersion": "14.0",
        })
    };
    let mut background = base(BRAIN, "kumochid");
    background["LSBackgroundOnly"] = json!(true);
    assert_eq!(info(&brain, BUILD).expect("info"), background);
    let mut menu_bar = base("ai.kumochi.dev.shell", "kumochi");
    menu_bar["LSUIElement"] = json!(true);
    menu_bar["CFBundleIconFile"] = json!("AppIcon");
    assert_eq!(info(&shell, BUILD).expect("info"), menu_bar);
    for value in [
        info(&brain, BUILD).expect("info"),
        info(&shell, BUILD).expect("info"),
        entitlements(TEAM, TEAM, BRAIN, "a&b<c>", Microphone::Unused),
        entitlements(TEAM, TEAM, BRAIN, GROUP, Microphone::Reads),
        info(
            &Role {
                microphone: Microphone::Reads,
                ..role("ai.kumochi.dev.shell", SHELL_EXE)
            },
            BUILD,
        )
        .expect("info"),
    ] {
        let text = plist(&value).expect("a plist");
        assert_eq!(to_json(text.as_bytes()).expect("plutil reads it"), value);
    }
    assert_eq!(
        plist(&json!({ "n": 1 })).expect_err("refused").to_string(),
        "a bundle property list holds no number or null"
    );
}

fn here(package: &str) -> String {
    format!("path+file:///Users/a%20b/kumochi/crates/x#{package}@0.1.2")
}

#[test]
fn the_workspace_members_are_cargos_exact_ids() {
    let metadata = json!({
        "workspace_members": [here("kumochi-shell-nsh"), here("kumochi-brain")],
        "packages": [
            { "name": "kumochi-shell-nsh", "id": here("kumochi-shell-nsh") },
            { "name": "kumochi-brain", "id": here("kumochi-brain") },
            { "name": "kumochi-brain", "id": "registry+https://example.invalid#kumochi-brain@9.0.0" },
        ],
    });
    assert_eq!(
        members(&metadata).expect("members"),
        [
            ("kumochi-shell-nsh".to_owned(), here("kumochi-shell-nsh")),
            ("kumochi-brain".to_owned(), here("kumochi-brain")),
        ]
    );
}

#[test]
fn only_each_workspace_binary_artifact_is_taken() {
    let members = [
        ("kumochi-shell-nsh".to_owned(), here("kumochi-shell-nsh")),
        ("kumochi-brain".to_owned(), here("kumochi-brain")),
    ];
    let artifact = |reason: &str, id: &str, name: &str, kind: &str, exe: &str| {
        json!({
            "reason": reason,
            "package_id": id,
            "target": { "name": name, "kind": [kind] },
            "profile": { "debug_assertions": true },
            "executable": exe,
        })
        .to_string()
    };
    let (shell_id, brain_id) = (here("kumochi-shell-nsh"), here("kumochi-brain"));
    let binary = |id: &str, name: &str| {
        artifact("compiler-artifact", id, name, "bin", &format!("/t/{name}"))
    };
    let shell = binary(&shell_id, "kumochi-nsh");
    let brain = binary(&brain_id, "kumochid");
    let picture = binary(&brain_id, "kumochi-picture");
    let lines = |extra: &[String]| {
        [
            &[shell.clone(), "not json".to_owned(), brain.clone()][..],
            extra,
        ]
        .concat()
        .join("\n")
    };
    assert!(artifacts(lines(&[]).as_bytes(), &members, Mode::Dev).is_err());
    let taken = |extra: &[String]| {
        let extra = [std::slice::from_ref(&picture), extra].concat();
        artifacts(lines(&extra).as_bytes(), &members, Mode::Dev)
    };
    assert!(taken(std::slice::from_ref(&picture)).is_err());
    assert_eq!(
        taken(&[]).expect("all three"),
        [
            ("kumochi".to_owned(), PathBuf::from("/t/kumochi-nsh")),
            ("kumochid".to_owned(), PathBuf::from("/t/kumochid")),
            (
                "kumochi-picture".to_owned(),
                PathBuf::from("/t/kumochi-picture")
            ),
        ]
    );
    for decoy in [
        artifact("build-script-executed", &brain_id, "kumochid", "bin", "/x"),
        artifact(
            "compiler-artifact",
            &here("kumochi-brainx"),
            "kumochid",
            "bin",
            "/x",
        ),
        artifact(
            "compiler-artifact",
            "path+file:///elsewhere/crates/brain#kumochi-brain@0.1.2",
            "kumochid",
            "bin",
            "/x",
        ),
        artifact(
            "compiler-artifact",
            "registry+https://example.invalid#kumochi-brain@9.0.0",
            "kumochid",
            "bin",
            "/x",
        ),
        artifact("compiler-artifact", &brain_id, "kumochid", "test", "/x"),
    ] {
        assert_eq!(
            taken(std::slice::from_ref(&decoy)).expect("decoy ignored")[1].1,
            PathBuf::from("/t/kumochid")
        );
    }
    let twice = artifact("compiler-artifact", &brain_id, "kumochid", "bin", "/y");
    assert_eq!(
        taken(&[twice]).expect_err("ambiguous").to_string(),
        "Cargo built more than one kumochid"
    );
    assert_eq!(
        artifacts(shell.as_bytes(), &members, Mode::Dev)
            .expect_err("missing")
            .to_string(),
        "Cargo built no kumochid"
    );
    assert_eq!(
        artifacts(lines(&[]).as_bytes(), &members[..1], Mode::Dev)
            .expect_err("not a member")
            .to_string(),
        "the workspace has no kumochi-brain"
    );
}

#[test]
fn the_bundle_refuses_a_helper_from_the_other_build_edition() {
    let members = [
        ("kumochi-shell-nsh".to_owned(), here("kumochi-shell-nsh")),
        ("kumochi-brain".to_owned(), here("kumochi-brain")),
    ];
    let artifact = |package: &str, exe: &str, debug: Option<bool>| {
        json!({
            "reason": "compiler-artifact",
            "package_id": here(package),
            "target": { "name": exe, "kind": ["bin"] },
            "profile": { "debug_assertions": debug },
            "executable": format!("/t/{exe}"),
        })
    };
    for (mode, debug) in [(Mode::Dev, true), (Mode::Beta, false)] {
        let picked = |shell, brain, picture| {
            let shell = artifact("kumochi-shell-nsh", "kumochi-nsh", shell);
            let brain = artifact("kumochi-brain", "kumochid", brain);
            let picture = artifact("kumochi-brain", PICTURE_EXE, picture);
            artifacts(
                format!("{shell}\n{brain}\n{picture}").as_bytes(),
                &members,
                mode,
            )
        };
        let expected = vec![
            (SHELL_EXE.to_owned(), PathBuf::from("/t/kumochi-nsh")),
            (BRAIN_EXE.to_owned(), PathBuf::from("/t/kumochid")),
            (PICTURE_EXE.to_owned(), PathBuf::from("/t/kumochi-picture")),
        ];
        let shell = artifact(SHELL_PACKAGE, NSH_BIN, Some(debug));
        let brain = artifact(BRAIN_PACKAGE, BRAIN_EXE, Some(debug));
        assert!(artifacts(format!("{shell}\n{brain}").as_bytes(), &members, mode).is_err());
        assert_eq!(
            picked(Some(debug), Some(debug), Some(debug)).expect("matching edition"),
            expected
        );
        for wrong in [None, Some(!debug)] {
            assert!(picked(Some(debug), Some(debug), wrong).is_err());
            assert_eq!(
                picked(Some(debug), wrong, Some(debug))
                    .expect_err("refuse the helper")
                    .to_string(),
                "Cargo didn't build kumochid for the signing mode's edition"
            );
            assert_eq!(
                picked(wrong, Some(debug), Some(debug))
                    .expect_err("refuse the shell")
                    .to_string(),
                "Cargo didn't build kumochi-nsh for the signing mode's edition"
            );
        }
    }
}

#[test]
fn installed_size_counts_nested_files_but_refuses_links() {
    let app = crate::scratch::dir("installed-app");
    let nested = app.join("Contents/Helpers");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(app.join("shell"), b"123").unwrap();
    std::fs::write(nested.join("brain"), b"4567").unwrap();
    assert_eq!(installed_bytes(&app).unwrap(), 7);
    std::os::unix::fs::symlink(app.path(), nested.join("again")).unwrap();
    assert!(installed_bytes(&app).is_err());
}

#[test]
fn packaging_refuses_when_protocol_alone_compiles_the_other_edition() {
    let target = crate::scratch::dir("mac-bundle-protocol-edition");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let check = |mode: Mode, debug: bool, features: &str| {
        let profile = mode.build_profile();
        Command::new(&cargo)
            .current_dir(&root)
            .args([
                "check",
                "--offline",
                "--locked",
                "--quiet",
                "-j1",
                "-p",
                "kumochi-protocol",
            ])
            .args(["--profile", profile, "--features", features])
            .arg("--target-dir")
            .arg(target.path())
            .args([
                "--config",
                &format!("profile.{profile}.package.kumochi-protocol.debug-assertions={debug}"),
            ])
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .output()
            .expect("Cargo checks protocol")
    };
    for (mode, dev) in [(Mode::Dev, true), (Mode::Beta, false)] {
        let wrong = check(mode, !dev, mode.identity_feature());
        let diagnostics = String::from_utf8_lossy(&wrong.stderr);
        assert_eq!(wrong.status.code(), Some(101), "{mode:?}: {diagnostics}");
        assert!(
            diagnostics
                .contains("macOS bundle edition does not match the compiled product identity"),
            "{mode:?}: {diagnostics}"
        );
        let matching = check(mode, dev, mode.identity_feature());
        assert!(
            matching.status.success(),
            "{mode:?}: {}",
            String::from_utf8_lossy(&matching.stderr)
        );
    }
    // The beta's pair compiles exactly when packaging requires it. Without the libraries' feature
    // both sides of the protocol's check are false whatever the runtime admits, so only the pair
    // shows that packaging and the runtime agree.
    #[cfg(target_arch = "aarch64")]
    {
        let features = format!("{MAC_BETA_FEATURE},{SPEECH_LIBRARIES}");
        let paired = check(Mode::Beta, false, &features);
        let diagnostics = String::from_utf8_lossy(&paired.stderr);
        assert_eq!(paired.status.success(), MAC_BETA_SPEECH, "{diagnostics}");
        assert_eq!(
            diagnostics.contains("macOS beta speech libraries do not match speech admission"),
            !MAC_BETA_SPEECH
        );
    }
}

#[test]
fn a_child_tool_runs_bounded_with_large_input_and_output_and_hides_its_errors() {
    let big = vec![b'k'; 300_000];
    assert_eq!(pipe("/bin/cat", &[], &big).expect("echoed"), big);
    let mut noisy = Command::new("/bin/sh");
    noisy.args(["-c", "head -c 200000 /dev/zero >&2; exit 4"]);
    assert_eq!(
        bounded("sh", &mut noisy, None, LAUNCH_WAIT)
            .expect_err("failed")
            .to_string(),
        "sh failed (exit status: 4, 200000 bytes of stderr withheld)"
    );
    let mut stalled = Command::new("/bin/sleep");
    stalled.arg("30");
    let started = Instant::now();
    assert_eq!(
        bounded("sleep", &mut stalled, None, Duration::from_millis(200))
            .expect_err("stalled")
            .to_string(),
        "sleep didn't finish within 200ms"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    let mut forked = Command::new("/bin/sh");
    forked.args(["-c", "/bin/sleep 30 & exit 0"]);
    let started = Instant::now();
    assert_eq!(
        bounded("sh", &mut forked, None, Duration::from_millis(300))
            .expect_err("a helper kept the pipe")
            .to_string(),
        "sh didn't finish within 300ms"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the helper's group was stopped"
    );
    let mut escaped = Command::new("/bin/sh");
    escaped.args([
        "-c",
        "/usr/bin/perl -MPOSIX -e 'POSIX::setsid() > 0 or exit 1; sleep 4' & exit 0",
    ]);
    let started = Instant::now();
    assert_eq!(
        bounded("sh", &mut escaped, None, Duration::from_millis(300))
            .expect_err("a helper outside the group kept the pipe")
            .to_string(),
        "sh's output stayed open after it was stopped"
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the task gave up after the grace, not when the helper exited"
    );
    assert_eq!(
        strings("Platform", br#"{"not":"a list"}"#)
            .expect_err("refused")
            .to_string(),
        "the profile's Platform has the wrong type"
    );
    assert_eq!(
        object("Entitlements", br#""ABCDE12345""#)
            .expect_err("refused")
            .to_string(),
        "the profile's Entitlements has the wrong type"
    );
}

#[test]
fn the_launch_needs_exit_69_in_time_and_always_reaps() {
    let sh = |script: &str| {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    };
    launch(&mut sh("exit 69"), LAUNCH_WAIT).expect("69 in time");
    let refused = |script: &str, wait| {
        launch(&mut sh(script), wait)
            .expect_err("refused")
            .to_string()
    };
    assert_eq!(
        refused("exit 3", LAUNCH_WAIT),
        "the signed brain ended with exit status: 3, not 69"
    );
    assert_eq!(
        refused("kill -9 $$", LAUNCH_WAIT),
        "the signed brain ended with signal: 9 (SIGKILL), not 69"
    );
    let started = Instant::now();
    assert_eq!(
        refused("exec /bin/sleep 30", Duration::from_millis(200)),
        "the signed brain didn't exit within 200ms"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the stalled child was killed, not waited out"
    );
}

const PREFIX: &str = "PFX1234567";

/// A brain profile whose App ID prefix isn't its team, as legacy App IDs have.
fn prefixed() -> Profile {
    Profile {
        prefix: PREFIX.to_owned(),
        ..profile(json!({
            APP_ID: format!("{PREFIX}.{BRAIN}"),
            TEAM_ID: TEAM,
            GROUPS: [format!("{PREFIX}.*")],
        }))
    }
}

const SIGNED_DISPLAY: &str = "Executable=/x/kumochid.app/Contents/MacOS/kumochid
Identifier=ai.kumochi.dev.brain
Format=app bundle with Mach-O thin (arm64)
CodeDirectory v=20500 size=269600 flags=0x10000(runtime) hashes=8414+7 location=embedded
Hash type=sha256 size=32
Hash choices=sha256
Signature size=4783
";

fn audit_refusal(profile: &Profile, signed: &Value, display: &str) -> String {
    audited(
        profile,
        signed,
        display.as_bytes(),
        BRAIN,
        GROUP,
        Microphone::Unused,
    )
    .expect_err("refused")
    .to_string()
}

#[test]
fn staged_bundle_ids_and_signed_helper_match_the_shell_edition() {
    for (mode, other) in [(Mode::Dev, Mode::Beta), (Mode::Beta, Mode::Dev)] {
        let (_, ids) = mode.edition();
        let (_, other) = other.edition();
        let profile_for = |id| {
            let mut profile = wildcard();
            profile.entitlements[APP_ID] = json!(format!("{TEAM}.{id}"));
            profile.all_devices = mode == Mode::Beta;
            profile.devices = (mode == Mode::Dev).then_some(1);
            profile
        };
        let [shell, brain] = roles(&ids, profile_for(ids.shell), profile_for(ids.brain));
        for role in [&shell, &brain] {
            assert_eq!(
                info(role, BUILD).expect("bundle info")["CFBundleIdentifier"],
                role.id
            );
            check(&role.profile, role.id, ids.instance_group, SHA1, NOW, mode)
                .expect("matching profile");
        }
        let wrong = profile_for(other.brain);
        assert_eq!(
            check(&wrong, brain.id, ids.instance_group, SHA1, NOW, mode)
                .expect_err("the other edition's helper does not belong here")
                .to_string(),
            format!("it isn't for exactly {}", ids.brain)
        );
        assert_eq!(
            check(
                &brain.profile,
                brain.id,
                other.instance_group,
                SHA1,
                NOW,
                mode
            )
            .expect_err("the other edition's keychain group does not belong here")
            .to_string(),
            "the App ID and keychain group must belong to the signing mode's edition"
        );
        let signed = entitlements(TEAM, TEAM, brain.id, ids.instance_group, brain.microphone);
        let display = |id: &str| SIGNED_DISPLAY.replace(BRAIN, id);
        let audit = |shown: &str| {
            audited(
                &brain.profile,
                &signed,
                shown.as_bytes(),
                brain.id,
                ids.instance_group,
                brain.microphone,
            )
        };
        audit(&display(brain.id)).expect("matching signed helper");
        for wrong in [
            display(other.brain),
            display(brain.id).replace("Identifier=", "Other="),
        ] {
            assert_eq!(
                audit(&wrong)
                    .expect_err("wrong or missing signed identity")
                    .to_string(),
                format!("its signed bundle identifier isn't {}", ids.brain)
            );
        }
    }
}

#[test]
fn beta_is_a_flag_given_at_most_once() {
    let full = [
        "--identity",
        SHA1,
        "--shell-profile",
        "s",
        "--brain-profile",
        "b",
        "--out",
        "o",
    ];
    let libraries = ["--speech-libraries", "pair"];
    let beta = args(&[&["--beta"][..], &libraries, &full].concat()).expect("beta");
    assert_eq!(beta.mode, Mode::Beta);
    assert_eq!(beta.features(), Some(SPEECH_LIBRARIES));
    assert_eq!(args(&full).expect("dev").mode, Mode::Dev);
    assert_eq!(
        args(&[&full[..], &libraries, &["--beta"]].concat())
            .expect("beta last")
            .identity,
        SHA1
    );
    assert_eq!(
        args(&[&["--beta"][..], &full].concat())
            .expect_err("a beta without the pair")
            .to_string(),
        "the beta must include --speech-libraries exactly when release speech is enabled"
    );
    assert_eq!(
        args(&[&["--beta", "--beta"][..], &full].concat())
            .expect_err("refused")
            .to_string(),
        "--beta given twice"
    );
}

#[test]
fn first_light_is_a_dev_flag_given_at_most_once() {
    let full = [
        "--identity",
        SHA1,
        "--shell-profile",
        "s",
        "--brain-profile",
        "b",
        "--out",
        "o",
    ];
    for list in [
        [&["--first-light"][..], &full].concat(),
        [&full[..], &["--first-light"]].concat(),
    ] {
        let parsed = args(&list).expect("first light");
        assert_eq!((parsed.mode, parsed.first_light), (Mode::Dev, true));
    }
    let refused = |list: &[&str]| args(list).expect_err("refused").to_string();
    for flags in [["--first-light", "--beta"], ["--beta", "--first-light"]] {
        assert_eq!(
            refused(&[&flags[..], &full].concat()),
            "--first-light builds a Dev bundle only, so it can't be given with --beta"
        );
    }
    assert_eq!(
        refused(&[&["--first-light", "--first-light"][..], &full].concat()),
        "--first-light given twice"
    );
}

#[test]
fn key_paste_adds_its_feature_only_to_a_first_light_build_given_at_most_once() {
    let full = [
        "--identity",
        SHA1,
        "--shell-profile",
        "s",
        "--brain-profile",
        "b",
        "--out",
        "o",
    ];
    let first_light = [&["--first-light"][..], &full].concat();
    let no_paste = args(&first_light).expect("first light").features();
    assert_eq!(
        no_paste,
        Some("kumochi-brain/first-light,kumochi-shell-nsh/first-light")
    );
    let plain = args(&full).expect("plain").features();
    assert_eq!(plain, None);
    for list in [
        [&["--first-light", "--key-paste"][..], &full].concat(),
        [&["--key-paste"][..], &full[..], &["--first-light"]].concat(),
    ] {
        let parsed = args(&list).expect("key paste");
        assert_eq!(
            (parsed.mode, parsed.first_light, parsed.key_paste),
            (Mode::Dev, true, true)
        );
        assert_eq!(
            parsed.features(),
            Some(
                "kumochi-brain/first-light,kumochi-shell-nsh/first-light,\
                 kumochi-shell-nsh/key-paste-acceptance"
            )
        );
        assert_eq!(
            build_args(parsed.features(), parsed.mode)[9..],
            [
                "--features",
                "kumochi-brain/first-light,kumochi-shell-nsh/first-light,\
                 kumochi-shell-nsh/key-paste-acceptance",
                "--features",
                "kumochi-protocol/mac-bundle-dev",
                "--features",
                "kumochi-brain/picture-helper",
            ]
        );
    }
    let refused = |list: &[&str]| args(list).expect_err("refused").to_string();
    assert_eq!(
        refused(&[&["--key-paste"][..], &full].concat()),
        "--key-paste needs --first-light"
    );
    assert_eq!(
        refused(&[&["--first-light", "--key-paste", "--key-paste"][..], &full].concat()),
        "--key-paste given twice"
    );
}

#[test]
fn speech_leaf_fixture_build_selects_only_its_feature_and_excludes_other_modes() {
    let required = [
        "--identity",
        "0123456789abcdef0123456789abcdef01234567",
        "--shell-profile",
        "shell.provisionprofile",
        "--brain-profile",
        "brain.provisionprofile",
        "--out",
        "out",
    ];
    let selected = ["--speech-leaf-fixture"];
    let parsed = args(&[required.as_slice(), selected.as_slice()].concat()).unwrap();
    assert_eq!(parsed.mode, Mode::Dev);
    assert_eq!(parsed.features(), Some("kumochi-brain/speech-leaf-fixture"));
    assert!(
        build_args(parsed.features(), parsed.mode)
            .windows(2)
            .any(|args| args == ["--features", "kumochi-brain/speech-leaf-fixture"])
    );
    for incompatible in ["--beta", "--first-light", "--key-paste", "--live-budget=1"] {
        let error = args(&[required.as_slice(), selected.as_slice(), &[incompatible]].concat())
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "--speech-leaf-fixture excludes --beta, --first-light, --key-paste and --live-budget"
        );
    }
    let repeated = args(
        &[
            required.as_slice(),
            selected.as_slice(),
            &["--speech-leaf-fixture"],
        ]
        .concat(),
    )
    .unwrap_err();
    assert_eq!(repeated.to_string(), "--speech-leaf-fixture given twice");
}

#[test]
fn speech_libraries_are_opt_in_for_plain_dev_and_the_speech_fixture() {
    let required = [
        "--identity",
        SHA1,
        "--shell-profile",
        "s",
        "--brain-profile",
        "b",
        "--out",
        "out",
    ];
    let fixture = ["--speech-leaf-fixture"];
    let libraries = ["--speech-libraries", "local"];
    let parse = |flags: &[&str]| args(&[required.as_slice(), flags].concat());
    let selected = [fixture.as_slice(), libraries.as_slice()].concat();
    assert_eq!(
        parse(&selected).unwrap().features(),
        Some("kumochi-brain/speech-leaf-libraries")
    );
    assert!(parse(&[]).unwrap().speech_libraries.is_none());
    let dev = parse(&libraries).unwrap();
    assert_eq!(
        dev.features(),
        Some("kumochi-protocol/mac-speech-libraries")
    );
    assert_eq!(parse(&[]).unwrap().features(), None);
    assert_eq!(dev.speech_libraries.as_deref(), Some(Path::new("local")));
    let beta = parse(&[libraries.as_slice(), &["--beta"]].concat()).unwrap();
    assert_eq!(beta.features(), dev.features());
    assert!(parse(&[selected.as_slice(), &["--beta"]].concat()).is_err());
    for flags in [libraries.as_slice(), selected.as_slice()] {
        assert!(parse(&[flags, &libraries].concat()).is_err());
        for flag in [
            "--first-light",
            "--key-paste",
            "--key-submission",
            "--live-budget=1",
        ] {
            assert!(parse(&[flags, &[flag]].concat()).is_err());
        }
    }
}

#[test]
fn the_bundle_builds_the_shell_and_the_brain_and_first_light_adds_both_features() {
    let dev = [
        "build",
        "--locked",
        "--profile",
        "bundle",
        "--message-format=json-render-diagnostics",
        "-p",
        "kumochi-shell-nsh",
        "-p",
        "kumochi-brain",
        "--features",
        "kumochi-protocol/mac-bundle-dev",
        "--features",
        "kumochi-brain/picture-helper",
    ];
    assert_eq!(build_args(None, Mode::Dev), dev);
    let mut release = dev.to_vec();
    release[3] = "release";
    release[10] = "kumochi-protocol/mac-bundle-release";
    assert_eq!(build_args(None, Mode::Beta), release);
    assert_eq!(
        build_args(Some(FIRST_LIGHT), Mode::Dev),
        [
            &dev[..9],
            &[
                "--features",
                "kumochi-brain/first-light,kumochi-shell-nsh/first-light",
                "--features",
                "kumochi-protocol/mac-bundle-dev",
                "--features",
                "kumochi-brain/picture-helper",
            ],
        ]
        .concat()
    );
}

#[test]
fn the_bundles_profile_is_the_dev_edition_optimized() {
    let manifest: toml::Table =
        toml::from_str(include_str!("../../../Cargo.toml")).expect("a manifest");
    let profile = manifest["profile"][PROFILE]
        .as_table()
        .expect("its profile");
    assert_eq!(profile["inherits"].as_str(), Some("dev"));
    assert_eq!(profile["opt-level"].as_integer(), Some(3));
    assert_eq!(
        profile["debug-assertions"].as_bool(),
        Some(true),
        "the Dev names key on debug assertions"
    );
}

#[test]
fn the_shells_binary_is_the_one_its_manifest_declares() {
    let manifest: toml::Table =
        toml::from_str(include_str!("../../../crates/shell-nsh/Cargo.toml")).expect("a manifest");
    let bins = manifest["bin"].as_array().expect("its binaries");
    assert_eq!(bins.len(), 1);
    assert_eq!(bins[0]["name"].as_str(), Some("kumochi-nsh"));
    assert_eq!(NSH_BIN, "kumochi-nsh");
}

#[test]
fn the_shell_is_a_menu_bar_app_and_its_plist_reads_back() {
    let [shell, brain] = roles(&AppleIds::DEV, wildcard(), wildcard());
    assert_eq!(
        (shell.exe, shell.ui, shell.microphone, brain.ui),
        (SHELL_EXE, Ui::MenuBar, Microphone::Reads, Ui::Background)
    );
    let info = info(&shell, BUILD).expect("info");
    assert_eq!(info["LSUIElement"], json!(true));
    assert_eq!(info["CFBundleIconFile"], json!("AppIcon"));
    assert!(info.get("LSBackgroundOnly").is_none());
    let text = plist(&info).expect("a plist");
    assert_eq!(to_json(text.as_bytes()).expect("plutil reads it"), info);
}

#[test]
fn a_stalled_build_and_its_helper_are_stopped() {
    let mut stalled = Command::new("/bin/sh");
    stalled.args(["-c", "/bin/sleep 30 & /bin/sleep 30"]);
    let started = Instant::now();
    assert_eq!(
        bounded(
            "cargo build",
            &mut stalled,
            None,
            Duration::from_millis(200)
        )
        .expect_err("stalled")
        .to_string(),
        "cargo build didn't finish within 200ms"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the build and its helper were stopped, not waited out"
    );
}

#[test]
fn each_mode_takes_only_its_own_kind_of_profile() {
    let mut developer_id = wildcard();
    developer_id.all_devices = true;
    developer_id.devices = None;
    let release = AppleIds::RELEASE;
    developer_id.entitlements[APP_ID] = json!(format!("{TEAM}.{}", release.brain));
    check(
        &developer_id,
        release.brain,
        release.instance_group,
        SHA1,
        NOW,
        Mode::Beta,
    )
    .expect("beta takes Release Developer ID");
    assert_eq!(
        check(&developer_id, BRAIN, GROUP, SHA1, NOW, Mode::Beta)
            .expect_err("Developer ID is not a Dev signing mode")
            .to_string(),
        "the App ID and keychain group must belong to the signing mode's edition"
    );
    let mut both = wildcard();
    both.all_devices = true;
    both.devices = Some(2);
    assert_eq!(
        check(&both, BRAIN, GROUP, SHA1, NOW, Mode::Beta)
            .expect_err("refused")
            .to_string(),
        "it isn't a Developer ID profile"
    );
    for devices in [None, Some(0)] {
        let mut deviceless = wildcard();
        deviceless.devices = devices;
        assert_eq!(
            refusal(&deviceless),
            "it isn't a development profile: it lists no devices"
        );
    }
    assert_eq!(
        check(&wildcard(), BRAIN, GROUP, SHA1, NOW, Mode::Beta)
            .expect_err("refused")
            .to_string(),
        "it isn't a Developer ID profile"
    );
    assert_eq!(
        refusal(&developer_id),
        "it's a Developer ID profile, which needs --beta"
    );
}

#[test]
fn the_app_id_and_groups_follow_the_profiles_prefix_not_its_team() {
    check(&prefixed(), BRAIN, GROUP, SHA1, NOW, Mode::Dev).expect("prefix, not team");
    assert_eq!(
        entitlements(PREFIX, TEAM, BRAIN, GROUP, Microphone::Unused),
        json!({
            "com.apple.application-identifier": "PFX1234567.ai.kumochi.dev.brain",
            "com.apple.developer.team-identifier": "ABCDE12345",
            "keychain-access-groups": [
                "PFX1234567.ai.kumochi.dev.brain",
                "PFX1234567.ai.kumochi.dev.instance"
            ],
        })
    );
    let mut team_app = prefixed();
    team_app.entitlements[APP_ID] = json!(format!("{TEAM}.{BRAIN}"));
    assert_eq!(
        refusal(&team_app),
        "it isn't for exactly ai.kumochi.dev.brain"
    );
    let mut team_groups = prefixed();
    team_groups.entitlements[GROUPS] = json!([format!("{TEAM}.*")]);
    assert_eq!(
        refusal(&team_groups),
        "it doesn't allow the keychain group ai.kumochi.dev.brain"
    );
    for odd in ["PFX123456", "pfx1234567", "PFX12345678", "PFX.234567"] {
        let mut profile = prefixed();
        profile.prefix = odd.to_owned();
        assert_eq!(refusal(&profile), "its App ID prefix isn't one");
    }
}

/// A decoded profile as `security cms -D` prints one, with a certificate whose bytes are "abc".
fn fixture(all_devices: &str, prefixes: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>AppIDName</key><string>Kumochi Dev Brain</string>
<key>ApplicationIdentifierPrefix</key><array>{prefixes}</array>
<key>DeveloperCertificates</key><array><data>YWJj</data></array>
<key>Entitlements</key><dict>
<key>com.apple.application-identifier</key><string>PFX1234567.ai.kumochi.dev.brain</string>
<key>com.apple.developer.team-identifier</key><string>ABCDE12345</string>
<key>keychain-access-groups</key><array><string>PFX1234567.*</string></array>
</dict>
<key>ExpirationDate</key><date>2027-11-23T04:40:22Z</date>
<key>Platform</key><array><string>OSX</string></array>
{all_devices}
<key>TeamIdentifier</key><array><string>ABCDE12345</string></array>
</dict></plist>
"#
    )
}

#[test]
fn a_decoded_profile_reads_into_exact_fields() {
    let one = "<string>PFX1234567</string>";
    let text = fixture("<key>ProvisionsAllDevices</key><true/>", one);
    let read = read_profile(b"signed".to_vec(), text.as_bytes()).expect("read");
    assert_eq!(read.bytes, b"signed");
    assert_eq!(read.team, "ABCDE12345");
    assert_eq!(read.prefix, "PFX1234567");
    assert!(read.all_devices);
    assert_eq!(read.devices, None);
    assert_eq!(read.expires, "2027-11-23T04:40:22Z");
    assert_eq!(read.platforms, ["OSX"]);
    // SHA-1 of "abc", from FIPS 180-1's own example.
    assert_eq!(
        read.certificates,
        ["A9993E364706816ABA3E25717850C26C9CD0D89D"]
    );
    assert_eq!(
        read.entitlements,
        json!({
            APP_ID: "PFX1234567.ai.kumochi.dev.brain",
            TEAM_ID: "ABCDE12345",
            GROUPS: ["PFX1234567.*"],
        })
    );
    let devices = "<key>ProvisionedDevices</key><array><string>00008103-0001</string></array>";
    let development = read_profile(Vec::new(), fixture(devices, one).as_bytes()).expect("read");
    assert!(!development.all_devices);
    assert_eq!(development.devices, Some(1));
    let listless = "<key>ProvisionedDevices</key><string>00008103-0001</string>";
    assert_eq!(
        read_profile(Vec::new(), fixture(listless, one).as_bytes())
            .map(drop)
            .expect_err("refused")
            .to_string(),
        "the profile's ProvisionedDevices has the wrong type"
    );
    let no_all = "<key>ProvisionsAllDevices</key><false/>";
    assert!(
        !read_profile(Vec::new(), fixture(no_all, one).as_bytes())
            .expect("read")
            .all_devices
    );
    let mistyped = "<key>ProvisionsAllDevices</key><string>true</string>";
    assert_eq!(
        read_profile(Vec::new(), fixture(mistyped, one).as_bytes())
            .map(drop)
            .expect_err("refused")
            .to_string(),
        "the profile's ProvisionsAllDevices has the wrong type"
    );
    for prefixes in ["", "<string>PFX1234567</string><string>ABCDE12345</string>"] {
        assert_eq!(
            read_profile(Vec::new(), fixture("", prefixes).as_bytes())
                .map(drop)
                .expect_err("refused")
                .to_string(),
            "the profile names one App ID prefix"
        );
    }
}

#[test]
fn a_signed_app_passes_only_without_a_debugger_with_the_runtime_and_its_profiles_ids() {
    let profile = prefixed();
    let signed = entitlements(PREFIX, TEAM, BRAIN, GROUP, Microphone::Unused);
    audited(
        &profile,
        &signed,
        SIGNED_DISPLAY.as_bytes(),
        BRAIN,
        GROUP,
        Microphone::Unused,
    )
    .expect("shippable");

    for value in [json!(true), json!(false)] {
        let mut planted = signed.clone();
        planted[GET_TASK_ALLOW] = value;
        assert_eq!(
            audit_refusal(&profile, &planted, SIGNED_DISPLAY),
            "it's signed with get-task-allow"
        );
    }

    let mut team_prefixed = signed.clone();
    team_prefixed[APP_ID] = json!(format!("{TEAM}.{BRAIN}"));
    assert_eq!(
        audit_refusal(&profile, &team_prefixed, SIGNED_DISPLAY),
        "its App ID isn't its profile's prefix and ai.kumochi.dev.brain"
    );
    let mut other_team = signed.clone();
    other_team[TEAM_ID] = json!("ZYXWV98765");
    assert_eq!(
        audit_refusal(&profile, &other_team, SIGNED_DISPLAY),
        "its team isn't its profile's"
    );
    for groups in [
        json!([format!("{TEAM}.{BRAIN}"), format!("{TEAM}.{GROUP}")]),
        json!([format!("{PREFIX}.{BRAIN}")]),
        json!([format!("{PREFIX}.{GROUP}"), format!("{PREFIX}.{BRAIN}")]),
        json!([
            format!("{PREFIX}.{BRAIN}"),
            format!("{PREFIX}.{GROUP}"),
            format!("{PREFIX}.x")
        ]),
    ] {
        let mut mismatched = signed.clone();
        mismatched[GROUPS] = groups;
        assert_eq!(
            audit_refusal(&profile, &mismatched, SIGNED_DISPLAY),
            "its keychain groups aren't its profile's"
        );
    }
    let mut narrow = profile_with_groups(&[&format!("{PREFIX}.{BRAIN}")]);
    narrow.prefix = PREFIX.to_owned();
    assert_eq!(
        audit_refusal(&narrow, &signed, SIGNED_DISPLAY),
        "its keychain groups aren't its profile's"
    );
    let mut extra = signed.clone();
    extra["com.apple.security.cs.disable-library-validation"] = json!(true);
    assert_eq!(
        audit_refusal(&profile, &extra, SIGNED_DISPLAY),
        "it carries entitlements beyond its App ID, team and groups"
    );

    let unhardened = SIGNED_DISPLAY.replace("flags=0x10000(runtime)", "flags=0x0(none)");
    assert_eq!(
        audit_refusal(&profile, &signed, &unhardened),
        "it isn't signed with the hardened runtime"
    );
}

fn profile_with_groups(groups: &[&str]) -> Profile {
    profile(json!({
        APP_ID: format!("{PREFIX}.{BRAIN}"),
        TEAM_ID: TEAM,
        GROUPS: groups,
    }))
}

#[test]
fn the_runtime_flag_is_read_from_exactly_one_code_directory() {
    let line = |flags: &str| {
        format!("CodeDirectory v=20500 size=1 flags={flags} hashes=1+7 location=embedded\n")
    };
    for (display, expected) in [
        (line("0x10000(runtime)"), true),
        (line("0x10002(adhoc,runtime)"), true),
        (line("0x0(none)"), false),
        (line("0x2(adhoc)"), false),
        (
            [line("0x10000(runtime)"), line("0x0(none)")].concat(),
            false,
        ),
        (
            [line("0x10000(runtime)"), line("0x10000(runtime)")].concat(),
            false,
        ),
        (line("10000(runtime)"), false),
        (line("0xzz(runtime)"), false),
        ("Identifier=ai.kumochi.dev.brain\n".to_owned(), false),
        (String::new(), false),
    ] {
        assert_eq!(hardened(display.as_bytes()), expected, "{display:?}");
    }
}

#[test]
fn a_planted_debugger_entitlement_and_a_missing_runtime_are_read_from_a_real_signature() {
    let root = crate::scratch::dir("mac-bundle-signature");
    let app = root.join("Probe.app");
    let contents = app.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS")).expect("layout");
    // The test binary itself: a thin Mach-O, as the bundle's binaries are.
    let exe = std::env::current_exe().expect("this test binary");
    std::fs::copy(exe, contents.join("MacOS/probe")).expect("executable");
    let info = json!({
        "CFBundleIdentifier": BRAIN,
        "CFBundleExecutable": "probe",
        "CFBundlePackageType": "APPL",
    });
    std::fs::write(contents.join("Info.plist"), plist(&info).expect("info")).expect("info");
    let mut planted = entitlements(PREFIX, TEAM, BRAIN, GROUP, Microphone::Unused);
    planted[GET_TASK_ALLOW] = json!(true);
    let file = root.join("planted.entitlements");
    std::fs::write(&file, plist(&planted).expect("entitlements")).expect("entitlements");
    let file = file.to_str().expect("a text path");
    // Ad-hoc, so no identity, keychain or network is involved, and nothing is launched.
    let adhoc = |runtime: bool| {
        let mut args = vec![
            "--digest-algorithm=sha256",
            "--force",
            "--sign",
            "-",
            "--timestamp=none",
            "--entitlements",
            file,
        ];
        if runtime {
            args.extend(["--options", "runtime"]);
        }
        command("/usr/bin/codesign", &args, &app).expect("ad-hoc signed");
        signature(&app).expect("read back")
    };
    let (signed, display) = adhoc(true);
    assert_eq!(signed, planted);
    assert!(thin(&display));
    assert!(hardened(&display));
    assert_eq!(
        audited(
            &prefixed(),
            &signed,
            &display,
            BRAIN,
            GROUP,
            Microphone::Unused
        )
        .expect_err("refused")
        .to_string(),
        "it's signed with get-task-allow"
    );
    assert!(one_digest(&display));
    let (_, display) = adhoc(false);
    assert!(!hardened(&display));
}

#[test]
fn only_a_single_architecture_signature_counts_as_checked() {
    let thin_line = "Format=app bundle with Mach-O thin (arm64)\n";
    let universal = "Format=app bundle with Mach-O universal (x86_64 arm64)\n";
    assert!(thin(thin_line.as_bytes()));
    assert!(thin(SIGNED_DISPLAY.as_bytes()));
    for display in [
        universal.to_owned(),
        String::new(),
        [thin_line, thin_line].concat(),
    ] {
        assert!(!thin(display.as_bytes()), "{display:?}");
    }
    let widened = SIGNED_DISPLAY.replace("Mach-O thin (arm64)", "Mach-O universal (x86_64 arm64)");
    assert_eq!(
        audit_refusal(
            &prefixed(),
            &entitlements(PREFIX, TEAM, BRAIN, GROUP, Microphone::Unused),
            &widened
        ),
        "it isn't a single-architecture app"
    );
}

#[test]
fn another_roles_profile_embedded_with_the_same_team_prefix_and_groups_is_refused() {
    let shell = "ai.kumochi.dev.shell";
    let signed = entitlements(PREFIX, TEAM, shell, GROUP, Microphone::Unused);
    assert_eq!(
        audited(
            &prefixed(),
            &signed,
            SIGNED_DISPLAY.as_bytes(),
            shell,
            GROUP,
            Microphone::Unused
        )
        .expect_err("refused")
        .to_string(),
        "its embedded profile isn't for ai.kumochi.dev.shell"
    );
    let mut teamless = prefixed();
    teamless.entitlements[TEAM_ID] = json!("ZYXWV98765");
    assert_eq!(
        audit_refusal(
            &teamless,
            &entitlements(PREFIX, TEAM, BRAIN, GROUP, Microphone::Unused),
            SIGNED_DISPLAY
        ),
        "its team isn't its profile's"
    );
}

#[test]
fn a_slice_signed_with_alternate_digests_is_refused() {
    for (choices, expected) in [
        ("Hash choices=sha256\n", true),
        ("Hash choices=sha1,sha256\n", false),
        ("Hash choices=\n", false),
        ("Hash choices=sha256\nHash choices=sha256\n", false),
        ("", false),
    ] {
        assert_eq!(one_digest(choices.as_bytes()), expected, "{choices:?}");
    }
    let doubled = SIGNED_DISPLAY.replace("Hash choices=sha256", "Hash choices=sha1,sha256");
    assert_eq!(
        audit_refusal(
            &prefixed(),
            &entitlements(PREFIX, TEAM, BRAIN, GROUP, Microphone::Unused),
            &doubled
        ),
        "it isn't signed with exactly one code directory"
    );

    let root = crate::scratch::dir("mac-bundle-digests");
    let exe = root.join("probe");
    std::fs::copy(std::env::current_exe().expect("this test binary"), &exe).expect("copy");
    let file = root.join("probe.entitlements");
    let granted = entitlements(PREFIX, TEAM, BRAIN, GROUP, Microphone::Unused);
    std::fs::write(&file, plist(&granted).expect("entitlements")).expect("entitlements");
    let file = file.to_str().expect("a text path");
    let sign = |digests: &str| {
        command(
            "/usr/bin/codesign",
            &[
                "--force",
                "--sign",
                "-",
                "--timestamp=none",
                "--entitlements",
                file,
                digests,
            ],
            &exe,
        )
        .expect("ad-hoc signed");
        signature(&exe).expect("read back").1
    };
    assert!(one_digest(&sign("--digest-algorithm=sha256")));
    let both = sign("--digest-algorithm=sha1,sha256");
    assert!(thin(&both));
    assert!(!one_digest(&both));
}

#[test]
fn only_top_level_keys_mark_a_profiles_kind() {
    let one = "<string>PFX1234567</string>";
    let nested = fixture("", one).replace(
        "<key>keychain-access-groups</key>",
        "<key>ProvisionedDevices</key><array><string>z</string></array><key>ProvisionsAllDevices</key><true/><key>keychain-access-groups</key>",
    );
    let read = read_profile(Vec::new(), nested.as_bytes()).expect("read");
    assert_eq!(read.devices, None);
    assert!(!read.all_devices);
}

#[test]
fn only_a_microphone_role_carries_the_audio_input_exception_and_the_catalogs_prompt() {
    let shell = "ai.kumochi.dev.shell";
    assert_eq!(
        entitlements(TEAM, TEAM, shell, GROUP, Microphone::Reads),
        json!({
            "com.apple.application-identifier": "ABCDE12345.ai.kumochi.dev.shell",
            "com.apple.developer.team-identifier": "ABCDE12345",
            "keychain-access-groups": [
                "ABCDE12345.ai.kumochi.dev.shell",
                "ABCDE12345.ai.kumochi.dev.instance"
            ],
            "com.apple.security.device.audio-input": true,
        })
    );
    let listening = Role {
        microphone: Microphone::Reads,
        ..role(shell, SHELL_EXE)
    };
    assert_eq!(
        info(&listening, BUILD).expect("info")["NSMicrophoneUsageDescription"],
        "Kumo uses your microphone when you check it or hold to talk."
    );
    assert!(
        info(&role(shell, SHELL_EXE), BUILD)
            .expect("info")
            .get("NSMicrophoneUsageDescription")
            .is_none()
    );
}

#[test]
fn the_audit_holds_the_audio_input_exception_to_the_role_that_asks_for_it() {
    let mut profile = prefixed();
    let shell = "ai.kumochi.dev.shell";
    profile.entitlements[APP_ID] = json!(format!("{PREFIX}.{shell}"));
    let listening = entitlements(PREFIX, TEAM, shell, GROUP, Microphone::Reads);
    let display = SIGNED_DISPLAY.replace(BRAIN, shell);
    let audit = |signed: &Value, microphone| {
        audited(
            &profile,
            signed,
            display.as_bytes(),
            shell,
            GROUP,
            microphone,
        )
        .map_err(|error| error.to_string())
    };
    assert_eq!(audit(&listening, Microphone::Reads), Ok(()));
    let beyond = Err("it carries entitlements beyond its App ID, team and groups".to_owned());
    assert_eq!(audit(&listening, Microphone::Unused), beyond);
    assert_eq!(
        audit(
            &entitlements(PREFIX, TEAM, shell, GROUP, Microphone::Unused),
            Microphone::Reads
        ),
        beyond
    );
    let mut refused = listening;
    refused[AUDIO_INPUT] = json!(false);
    assert_eq!(audit(&refused, Microphone::Reads), beyond);
}

#[test]
fn a_catalog_line_is_one_exact_plain_message() {
    for catalog in [
        "mac-microphone-usage-long = Not this one.\nmac-microphone-usage = Hold to talk.\nnext = Next\n",
        "mac-microphone-usage =   Hold to talk.  \r\n\r\n# A comment\n",
    ] {
        assert_eq!(
            catalog_line(catalog, "mac-microphone-usage").expect("found"),
            "Hold to talk."
        );
    }
    for (catalog, refusal) in [
        (
            "other = Text\n",
            "the shell catalog has no mac-microphone-usage",
        ),
        (
            "mac-microphone-usage = Hi { $app }\n",
            "the shell catalog's mac-microphone-usage isn't one plain line",
        ),
        (
            "mac-microphone-usage = Hold\n    to talk.\n",
            "the shell catalog's mac-microphone-usage isn't one plain line",
        ),
        (
            "mac-microphone-usage = Hold\n\n    to talk.\n",
            "the shell catalog's mac-microphone-usage isn't one plain line",
        ),
        (
            "mac-microphone-usage = \n",
            "the shell catalog's mac-microphone-usage isn't one plain line",
        ),
        (
            "mac-microphone-usage =    \n",
            "the shell catalog's mac-microphone-usage isn't one plain line",
        ),
    ] {
        assert_eq!(
            catalog_line(catalog, "mac-microphone-usage")
                .expect_err("refused")
                .to_string(),
            refusal
        );
    }
}

#[test]
fn the_shell_alone_reads_the_microphone_and_asks_for_it_in_its_plist() {
    let [shell, brain] = roles(&AppleIds::DEV, wildcard(), wildcard());
    assert_eq!(
        (shell.exe, shell.ui, shell.microphone),
        (SHELL_EXE, Ui::MenuBar, Microphone::Reads)
    );
    assert_eq!(
        (brain.exe, brain.ui, brain.microphone),
        (BRAIN_EXE, Ui::Background, Microphone::Unused)
    );
    assert_eq!(
        info(&shell, BUILD).expect("info")["NSMicrophoneUsageDescription"],
        "Kumo uses your microphone when you check it or hold to talk."
    );
    assert!(
        info(&brain, BUILD)
            .expect("info")
            .get("NSMicrophoneUsageDescription")
            .is_none()
    );
}

#[test]
fn submission_is_no_longer_a_bundle_option() {
    let full = [
        "--identity",
        SHA1,
        "--shell-profile",
        "s",
        "--brain-profile",
        "b",
        "--out",
        "o",
        "--key-submission",
    ];
    let first_light = [&full[..], &["--first-light"]].concat();
    assert!(args(&first_light).is_err());
    assert!(!USAGE.contains("--key-submission"));
    assert!(USAGE.contains("--key-paste"));
    assert!(!USAGE.contains("API-key paste"));
    assert!(args(&full).is_err());
    for other in [
        "--beta",
        "--key-paste",
        "--key-submission",
        "--speech-leaf-fixture",
    ] {
        assert!(args(&[&[other][..], &first_light].concat()).is_err());
    }
}

#[test]
fn every_first_light_feature_is_one_its_package_declares() {
    for feature in FIRST_LIGHT
        .split(',')
        .chain(FIRST_LIGHT_KEY_PASTE.split(','))
    {
        let (package, name) = feature.split_once('/').expect("a package's feature");
        let manifest = match package {
            "kumochi-brain" => include_str!("../../../crates/brain/Cargo.toml"),
            "kumochi-shell-nsh" => include_str!("../../../crates/shell-nsh/Cargo.toml"),
            other => panic!("no manifest listed for {other}"),
        };
        let manifest: toml::Table = toml::from_str(manifest).expect("a manifest");
        assert!(
            manifest["features"]
                .as_table()
                .is_some_and(|features| features.contains_key(name)),
            "{feature} isn't declared"
        );
    }
}

#[test]
fn only_a_notarized_beta_is_signed_with_a_secure_timestamp() {
    // The Dev bundle's arguments are exactly those it was signed with before notarization
    // existed, so its designated requirement, TCC grants and keychain items still match.
    assert_eq!(
        sign_args("e.plist", SHA1, Mode::Dev),
        [
            "--force",
            "--timestamp=none",
            "--options",
            "runtime",
            "--entitlements",
            "e.plist",
            "--sign",
            SHA1,
        ]
    );
    assert_eq!(
        sign_args("e.plist", SHA1, Mode::Beta),
        [
            "--force",
            "--timestamp",
            "--options",
            "runtime",
            "--entitlements",
            "e.plist",
            "--sign",
            SHA1,
        ]
    );
}

#[test]
fn the_nested_dev_picture_app_has_only_the_sandbox() {
    let out = crate::scratch::dir("mac-picture-bundle");
    let shell = out.join("Shell.app");
    let built = [(PICTURE_EXE.to_owned(), std::env::current_exe().unwrap())];
    let id = AppleIds::DEV.picture;
    let (app, grants) = stage_picture(&shell, &built, BUILD, &out, id).unwrap();
    assert_eq!(app, shell.join("Contents/Helpers/kumochi-picture.app"));
    sign(&app, &grants, "-", Mode::Dev, None).unwrap();
    let contents = app.join("Contents");
    assert!(contents.join("MacOS/kumochi-picture").is_file());
    assert!(!contents.join("embedded.provisionprofile").exists());
    assert!(!contents.join("Resources").exists());
    let info = to_json(&std::fs::read(contents.join("Info.plist")).unwrap()).unwrap();
    assert_eq!(info["CFBundleIdentifier"], AppleIds::DEV.picture);
    assert_eq!(info["NSHumanReadableCopyright"], COPYRIGHT);
    assert_eq!(info["CFBundleExecutable"], PICTURE_EXE);
    assert_eq!(info["LSMinimumSystemVersion"], "14.0");
    assert_eq!(info["LSBackgroundOnly"], true);
    assert!(info.get("NSMicrophoneUsageDescription").is_none());
    let (signed, display) = signature(&app).unwrap();
    check_identifier(&display, id).unwrap();
    check_runtime(&display).unwrap();
    assert!(hardened(&display));
    assert_eq!(signed, json!({"com.apple.security.app-sandbox": true}));
    assert!(verify_signer(&app, Mode::Dev, TEAM, id, SHA1).is_err());
}

#[test]
fn a_beta_needs_the_release_picture_app_even_without_a_picture_request() {
    let out = crate::scratch::dir("mac-picture-beta");
    let shell = out.join("Shell.app");
    let id = AppleIds::RELEASE.picture;
    assert!(stage_picture(&shell, &[], BUILD, &out, id).is_err());
    let built = [(PICTURE_EXE.to_owned(), std::env::current_exe().unwrap())];
    let (app, grants) = stage_picture(&shell, &built, BUILD, &out, id).unwrap();
    let info = to_json(&std::fs::read(app.join("Contents/Info.plist")).unwrap()).unwrap();
    assert_eq!(info["CFBundleIdentifier"], id);
    assert_eq!(info["NSHumanReadableCopyright"], COPYRIGHT);
    assert_eq!(info["CFBundleExecutable"], PICTURE_EXE);
    assert_eq!(info["LSBackgroundOnly"], true);
    assert!(!app.join("Contents/embedded.provisionprofile").exists());
    assert_eq!(
        to_json(&std::fs::read(grants).unwrap()).unwrap(),
        json!({"com.apple.security.app-sandbox": true})
    );
    assert!(verify_signer(&app, Mode::Beta, TEAM, id, SHA1).is_err());
}

#[test]
fn the_signed_picture_must_pass_the_live_editions_id_runtime_and_grants() {
    let sandbox = json!({"com.apple.security.app-sandbox": true});
    for (mode, signer, other) in [
        (Mode::Dev, AppleSigner::Development, AppleIds::RELEASE),
        (
            Mode::Beta,
            AppleSigner::DeveloperIdApplication,
            AppleIds::DEV,
        ),
    ] {
        assert_eq!(mode.signer(), signer);
        let id = mode.edition().1.picture;
        let display = SIGNED_DISPLAY.replace(BRAIN, id);
        let audit = |signed: &Value, text: &str| audit_picture(signed, text.as_bytes(), id);
        audit(&sandbox, &display).unwrap();
        for wrong in [
            display.replace(id, other.picture),
            display.replace(id, BRAIN),
            display.replace("0x10000", "0x0"),
            display.replace("0x10000", "0x10002"),
            display.replace("thin", "universal"),
            display.replace("Hash choices=sha256", "Hash choices=sha1,sha256"),
        ] {
            assert!(audit(&sandbox, &wrong).is_err());
        }
        for wrong in [
            json!({}),
            json!({"com.apple.security.app-sandbox": false}),
            json!({"com.apple.security.app-sandbox": true, "com.apple.security.inherit": true}),
        ] {
            assert!(audit(&wrong, &display).is_err());
        }
    }
}

#[test]
fn only_the_shell_is_staged_with_the_app_icon() {
    let root = crate::scratch::dir("mac-bundle-icon-stage");
    let exe = root.join("built");
    std::fs::write(&exe, b"exe").expect("a built binary");
    let built = [
        (SHELL_EXE.to_owned(), exe.clone()),
        (BRAIN_EXE.to_owned(), exe),
    ];
    let [shell, brain] = roles(&AppleIds::DEV, wildcard(), wildcard());
    let shell_app = root.join("Shell.app");
    let brain_app = shell_app.join("Contents/Helpers/Brain.app");
    stage(&shell, &shell_app, &built, BUILD).expect("the shell staged");
    stage(&brain, &brain_app, &built, BUILD).expect("the brain staged");
    assert_eq!(
        std::fs::read(shell_app.join("Contents/Resources/AppIcon.icns")).expect("the icon"),
        icon::app_icon().expect("the app icon")
    );
    assert!(!brain_app.join("Contents/Resources").exists());
    let shell_info = to_json(&std::fs::read(shell_app.join("Contents/Info.plist")).expect("plist"))
        .expect("plutil reads it");
    assert_eq!(shell_info["CFBundleIconFile"], json!("AppIcon"));
    let brain_info = to_json(&std::fs::read(brain_app.join("Contents/Info.plist")).expect("plist"))
        .expect("plutil reads it");
    assert!(brain_info.get("CFBundleIconFile").is_none());
}

#[test]
fn the_shell_asks_for_the_microphone_in_each_language_it_has() {
    let root = crate::scratch::dir("mac-bundle-languages");
    let exe = root.join("built");
    std::fs::write(&exe, b"exe").expect("a built binary");
    let built = [
        (SHELL_EXE.to_owned(), exe.clone()),
        (BRAIN_EXE.to_owned(), exe),
    ];
    let [shell, brain] = roles(&AppleIds::DEV, wildcard(), wildcard());
    let app = root.join("Shell.app");
    let helper = app.join("Contents/Helpers/Brain.app");
    stage(&shell, &app, &built, BUILD).expect("the shell staged");
    stage(&brain, &helper, &built, BUILD).expect("the brain staged");
    let read =
        |path: PathBuf| to_json(&std::fs::read(path).expect("staged")).expect("plutil reads it");
    for (language, usage, files) in [
        (
            "en",
            "Kumo uses your microphone when you check it or hold to talk.",
            "Kumochi Dev reads files here only when you name or choose one.",
        ),
        (
            "es",
            "Kumo usa tu micrófono cuando lo pruebas o cuando mantienes el atajo para hablar.",
            "Kumochi Dev lee archivos de aquí solo cuando nombras o eliges uno.",
        ),
    ] {
        let file = format!("Contents/Resources/{language}.lproj/InfoPlist.strings");
        assert_eq!(
            read(app.join(file)),
            json!({
                "NSMicrophoneUsageDescription": usage,
                "NSDesktopFolderUsageDescription": files,
                "NSDocumentsFolderUsageDescription": files,
                "NSDownloadsFolderUsageDescription": files,
            })
        );
    }
    let info = read(app.join("Contents/Info.plist"));
    assert_eq!(info["CFBundleDevelopmentRegion"], json!("en"));
    let [release, _] = roles(&AppleIds::RELEASE, wildcard(), wildcard());
    let beta = super::info(&release, BUILD).unwrap();
    for key in [
        "NSDesktopFolderUsageDescription",
        "NSDocumentsFolderUsageDescription",
        "NSDownloadsFolderUsageDescription",
    ] {
        assert_eq!(
            info[key],
            "Kumochi Dev reads files here only when you name or choose one."
        );
        assert_eq!(
            beta[key],
            "Kumochi reads files here only when you name or choose one."
        );
    }
    assert!(!helper.join("Contents/Resources").exists());
}

#[test]
fn the_shell_bundle_carries_the_existing_license_and_notices() {
    let root = crate::scratch::dir("mac-bundle-documents");
    let exe = root.join("built");
    std::fs::write(&exe, b"exe").expect("a built binary");
    let built = [(SHELL_EXE.to_owned(), exe)];
    let [shell, _] = roles(&AppleIds::DEV, wildcard(), wildcard());
    let app = root.join("Shell.app");
    stage(&shell, &app, &built, BUILD).expect("the shell staged");
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for (source, name) in DOCUMENTS {
        assert_eq!(
            std::fs::read(app.join("Contents/Resources").join(name)).expect(name),
            std::fs::read(workspace.join(source)).expect(source),
        );
    }
}

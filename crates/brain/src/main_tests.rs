use std::{fs, io};

use kumochi_brain::ipc::IpcError;

use kumochi_brain::{Install, ParentBoundError, Scope};

use super::{
    BrainError, DevCheck, Route, StartMode, constants, detached_exit, log_brain_stopped,
    log_scene_start_failed, logging, parent_bound_exit, route,
};

#[path = "../../../tests/support/scratch.rs"]
mod scratch;

#[path = "platform/test_args.rs"]
mod test_args;

#[test]
fn scoped_gate_requires_one_canonical_shell_pid_and_no_other_mode() {
    let parse = |args: &[&str]| super::gate_shell(args.iter().map(Into::into));
    for bad in ["", "0", "+1", "01", "-1", "4294967296", "1x"] {
        assert_eq!(
            parse(&[constants::PARENT_BOUND, &format!("--gate-shell={bad}")]),
            None
        );
    }
    let args = [constants::PARENT_BOUND, "--gate-shell=4294967295"];
    assert_eq!(parse(&args).unwrap().get(), u32::MAX);
    assert!(matches!(
        route(args.into_iter().map(Into::into)),
        Route::BadArguments
    ));
    for bad in [
        &[][..],
        &args[..1],
        &args[1..],
        &[args[0], args[1], args[1]],
        &[args[0], args[1], constants::DRAW_REPLAY_ARG],
    ] {
        assert_eq!(parse(bad), None);
    }
}

#[test]
fn a_scoped_gate_brain_runs_only_its_shell_or_that_shells_contained_workers() {
    let parse = |args: &[&str]| {
        let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
        super::gated(&args)
    };
    let pid = std::num::NonZeroU32::new(7).unwrap();
    assert_eq!(
        parse(&[constants::PARENT_BOUND, "--gate-shell=7"]),
        Some(super::Gated::Shell(pid))
    );
    assert_eq!(
        parse(&[constants::SEAL_WORKER_ARG]),
        Some(super::Gated::Picture(super::Picture::Seal))
    );
    assert_eq!(
        parse(&[constants::SVG_WORKER_ARG]),
        Some(super::Gated::Picture(super::Picture::Svg))
    );
    assert_eq!(
        parse(&[constants::FORGET_CONTAINERS_ARG]),
        Some(super::Gated::ForgetContainers)
    );
    for bad in [
        &[][..],
        &[constants::SEAL_WORKER_ARG, constants::SEAL_WORKER_ARG],
        &[constants::SEAL_WORKER_ARG, "--gate-shell=7"],
        &[constants::SVG_WORKER_ARG, constants::SEAL_WORKER_ARG],
        &[constants::FORGET_CONTAINERS_ARG, "--gate-shell=7"],
        &[super::VOICE_WORKER],
        &[super::SCREEN_WORKER],
    ] {
        assert_eq!(parse(bad), None, "{bad:?}");
    }
}

#[test]
fn the_speech_leaf_takes_no_other_argument() {
    use super::SpeechMode::{Leaf, Off, Replies};
    for on in [Replies, Leaf] {
        assert!(super::speech_route(on, std::iter::empty()) == Route::Speech);
        assert!(super::speech_route(on, ["extra".into()].into_iter()) == Route::BadArguments);
    }
    assert!(super::speech_route(Off, ["extra".into()].into_iter()) == Route::Speech);
}

#[test]
fn only_the_first_flag_selects_a_route() {
    const LAUNCH: &str = "0123456789abcdef0123456789abcdef";
    let diagnostics = [
        ("--image-check", DevCheck::Image),
        ("--image-diagnostic", DevCheck::ImageDiagnostic),
        ("--draw-check", DevCheck::Draw),
        ("--catalog-provenance", DevCheck::CatalogProvenance),
        ("--voice-fetch-check", DevCheck::VoiceFetch),
    ];
    for (args, expected) in [
        (&[][..], Route::Detached),
        (&["--unknown", "--parent-bound"], Route::Detached),
        (&["--screen"], Route::Screen),
        (&["--screen", "--parent-bound"], Route::Screen),
        (&["--speech"], Route::Speech),
        (
            &["--speech", "--parent-bound"],
            if super::platform::speech_entry_mode() == super::SpeechMode::Off {
                Route::Speech
            } else {
                Route::BadArguments
            },
        ),
        (&["--voice"], Route::Voice),
        (&["--claude-guard"], Route::ClaudeGuard),
        (&["--claude-guard", "--parent-bound"], Route::BadArguments),
        (&["--seal-worker"], Route::Picture(super::Picture::Seal)),
        (&["--seal-worker", "--parent-bound"], Route::BadArguments),
        (&["--svg-worker"], Route::Picture(super::Picture::Svg)),
        (&["--svg-worker", "a.svg"], Route::BadArguments),
        (&["--forget-containers"], Route::ForgetContainers),
        (&["--forget-containers", "Other"], Route::BadArguments),
        (
            &["--uninstall", "keep"],
            Route::Uninstall(Scope::Connections),
        ),
        (
            &["--uninstall", "delete"],
            Route::Uninstall(Scope::Everything),
        ),
        (&["--uninstall"], Route::BadArguments),
        (&["--uninstall", "Other"], Route::BadArguments),
        (&["--uninstall", "delete", "Other"], Route::BadArguments),
        (&["--install-update"], Route::InstallUpdate(Install::Start)),
        (
            &["--install-update", "now"],
            Route::InstallUpdate(Install::Pressed),
        ),
        (&["--install-update", "later"], Route::BadArguments),
        (&["--check"], Route::Check),
        (&["--check", "Other"], Route::BadArguments),
        (&["--install-update", "now", "Other"], Route::BadArguments),
        (&["--mcp-bridge"], Route::Bridge(String::new())),
        (
            &["--mcp-bridge", "--parent-bound"],
            Route::Bridge("--parent-bound".to_owned()),
        ),
        (&["--mcp-bridge", LAUNCH], Route::Bridge(LAUNCH.to_owned())),
        (
            &["--mcp-bridge", LAUNCH, "--parent-bound"],
            Route::Bridge(LAUNCH.to_owned()),
        ),
        (
            &["--parent-bound"],
            Route::ParentBound(StartMode::Normal.into()),
        ),
        (&["--parent-bound", ""], Route::BadArguments),
        (&["--parent-bound", "--screen"], Route::BadArguments),
    ] {
        assert!(route(args.iter().map(Into::into)) == expected, "{args:?}");
    }
    for (flag, diagnostic) in diagnostics {
        let expected = Route::Diagnostic(diagnostic);
        for args in [&[flag][..], &[flag, "--parent-bound"]] {
            let selected = route(args.iter().map(Into::into));
            assert!(selected == expected, "{args:?}");
            #[cfg(not(debug_assertions))]
            if let Route::Diagnostic(kind) = selected {
                assert_eq!(
                    super::run_diagnostic(kind),
                    std::process::ExitCode::from(10)
                );
            }
        }
    }
}

#[test]
fn only_a_mac_first_light_debug_brain_takes_the_draw_replay_argument() {
    let draw = if cfg!(all(target_os = "macos", draw_replay)) {
        Route::ParentBound(StartMode::Draw.into())
    } else {
        Route::BadArguments
    };
    for (args, expected) in [
        (&["--parent-bound", "--draw-replay"][..], draw),
        (
            &["--parent-bound", "--draw-replay", ""],
            Route::BadArguments,
        ),
        (
            &["--parent-bound", "--draw-replay", "--draw-replay"],
            Route::BadArguments,
        ),
        (&["--parent-bound", "--draw-replay "], Route::BadArguments),
        (&["--parent-bound", "draw"], Route::BadArguments),
        (&["--draw-replay", "--parent-bound"], Route::Detached),
        (&["--draw-replay"], Route::Detached),
    ] {
        assert!(route(args.iter().map(Into::into)) == expected, "{args:?}");
    }
}

#[test]
fn only_a_debug_owned_brain_takes_one_valid_live_budget() {
    // Acceptance is exercised only by a Mac Dev debug build; elsewhere this tests refusal.
    let parse = |args: &[&str]| route(args.iter().map(Into::into));
    for (arg, count) in [
        ("--live-budget=1", 1),
        ("--live-budget=4294967295", u32::MAX),
    ] {
        let expected = if cfg!(debug_assertions)
            && super::admits_parent_bound(constants::ProductIdentity::ACTIVE)
        {
            Route::ParentBound(constants::ParentBoundStart {
                mode: StartMode::Normal,
                live_budget: Some(count),
            })
        } else {
            Route::BadArguments
        };
        assert!(parse(&["--parent-bound", arg]) == expected, "{arg}");
    }
    for extra in [
        &["--live-budget="][..],
        &["--live-budget=0"],
        &["--live-budget=-1"],
        &["--live-budget=4294967296"],
        &["--live-budget=1", "--live-budget=2"],
        &["--live-budget=1", "--draw-replay"],
    ] {
        let mut args = vec!["--parent-bound"];
        args.extend_from_slice(extra);
        assert!(parse(&args) == Route::BadArguments, "{extra:?}");
    }
}

#[test]
fn marks_and_screen_focus_have_distinct_diagnostic_arguments() {
    for (args, want) in [
        (&["--marks-check"][..], Route::Diagnostic(DevCheck::Marks)),
        (
            &["--marks-check", "screen-focus", "0"],
            Route::Diagnostic(DevCheck::ScreenFocus(0)),
        ),
        (
            &["--marks-check", "screen-focus", "30"],
            Route::Diagnostic(DevCheck::ScreenFocus(30)),
        ),
        (&["--marks-check", "screen-focus"], Route::BadArguments),
        (
            &["--marks-check", "screen-focus", "bad"],
            Route::BadArguments,
        ),
        (
            &["--marks-check", "screen-focus", "0", "tail"],
            Route::BadArguments,
        ),
        (&["--marks-check", "--parent-bound"], Route::BadArguments),
    ] {
        assert!(route(args.iter().map(Into::into)) == want, "{args:?}");
    }
}

#[test]
fn non_unicode_arguments_follow_the_same_position_rules_without_panicking() {
    use test_args::non_unicode as invalid;

    assert!(invalid().to_str().is_none());
    let launch = "0123456789abcdef0123456789abcdef";
    for (index, (args, expected)) in [
        (vec![invalid(), "--parent-bound".into()], Route::Detached),
        (
            vec!["--parent-bound".into(), invalid()],
            Route::BadArguments,
        ),
        (
            vec!["--mcp-bridge".into(), invalid(), launch.into()],
            Route::Bridge(String::new()),
        ),
        (
            vec!["--mcp-bridge".into(), launch.into(), invalid()],
            Route::Bridge(launch.to_owned()),
        ),
        (vec!["--screen".into(), invalid()], Route::Screen),
        (vec!["--seal-worker".into(), invalid()], Route::BadArguments),
        (vec!["--svg-worker".into(), invalid()], Route::BadArguments),
        (
            vec!["--speech".into(), invalid()],
            if super::platform::speech_entry_mode() == super::SpeechMode::Off {
                Route::Speech
            } else {
                Route::BadArguments
            },
        ),
        (
            vec!["--image-check".into(), invalid()],
            Route::Diagnostic(DevCheck::Image),
        ),
        (vec!["--unknown".into(), invalid()], Route::Detached),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(route(args.into_iter()) == expected, "routing case {index}");
    }
}

#[test]
fn brain_failure_log_keeps_only_the_kind_and_optional_os_code() {
    const SENTINEL: &str = "d0-foreign-error-sentinel";
    let dir = scratch::dir("brain-failure-log");
    let byte_list = format!("{:?}", SENTINEL.as_bytes());
    let foreign = io::Error::other(format!("{SENTINEL} {byte_list}"));
    let native = io::Error::from_raw_os_error(5);
    let subscriber = logging::file_subscriber(&dir, constants::BRAIN_LOG).unwrap();
    tracing::subscriber::with_default(subscriber, || {
        for error in [foreign, native] {
            log_brain_stopped(&BrainError::Ipc(IpcError::Accept(error)));
        }
    });

    let log: String = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(
        !log.contains(SENTINEL),
        "foreign error text reached the log"
    );
    assert!(
        !log.contains(&byte_list),
        "foreign error bytes reached the log"
    );
    assert!(
        log.lines()
            .any(|line| line.contains("ERROR")
                && line.ends_with("brain stopped kind=\"ipc_accept\""))
    );
    assert!(log.lines().any(|line| {
        line.contains("ERROR") && line.ends_with("brain stopped kind=\"ipc_accept\" os_code=5")
    }));
}

#[test]
fn scene_start_log_excludes_error_text() {
    check_startup_log(
        "can't start scene destruction",
        "scene_thread",
        log_scene_start_failed,
    );
}

fn check_startup_log(message: &str, kind: &str, emit: fn(&io::Error)) {
    const SENTINEL: &str = "private-startup-error";
    let bytes = format!("{:?}", SENTINEL.as_bytes());
    let dir = scratch::dir("brain-startup-log");
    let subscriber = logging::file_subscriber(&dir, constants::BRAIN_LOG).unwrap();
    tracing::subscriber::with_default(subscriber, || {
        emit(&io::Error::other(format!("{SENTINEL} {bytes}")));
        emit(&io::Error::from_raw_os_error(5));
    });

    let log: String = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(
        !log.contains(SENTINEL),
        "{message} logged private error text"
    );
    assert!(
        !log.contains(&bytes),
        "{message} logged private error bytes"
    );
    let diagnostic = format!("{message} kind={kind:?}");
    for suffix in [&diagnostic, &format!("{diagnostic} os_code=5")] {
        assert!(
            log.lines()
                .any(|line| line.contains("ERROR") && line.ends_with(suffix)),
            "missing ERROR diagnostic: {suffix}"
        );
    }
}

/// A data folder custody refused exits with its own code, not the refusal's 76, so the shell can
/// say why. Mutation: fold it into `REFUSED`.
#[test]
fn each_parent_bound_end_exits_with_its_own_code() {
    for (ran, code) in [
        (Ok(()), 0),
        (Err(ParentBoundError::Unsupported), 69),
        (Err(ParentBoundError::Incomplete), 70),
        (Err(ParentBoundError::Busy), 75),
        (Err(ParentBoundError::Refused), 76),
        (Err(ParentBoundError::Untrusted), 78),
        (Err(ParentBoundError::Retired), 79),
        (Err(ParentBoundError::EraseOwed), 80),
    ] {
        assert_eq!(parent_bound_exit(ran), code, "{ran:?}");
    }
}

#[test]
fn only_a_full_credential_store_exits_with_its_own_code() {
    assert_eq!(detached_exit(Ok(None)), 0);
    assert_eq!(
        detached_exit(Err(BrainError::ProfileBusy)),
        constants::BRAIN_EXIT_BUSY
    );
    assert_eq!(
        detached_exit(Err(BrainError::CredentialStoreFull)),
        constants::BRAIN_EXIT_STORE_FULL
    );
    assert_eq!(detached_exit(Err(BrainError::Authority)), 1);
}

/// The shell names the folder only when the brain says the chain refused (OSC-2124: it exited
/// with 1, like any failure). Mutation: exit with 1.
#[test]
fn an_untrusted_folder_chain_exits_with_its_own_code() {
    assert_eq!(
        detached_exit(Err(BrainError::FolderUntrusted)),
        constants::BRAIN_EXIT_FOLDER_UNTRUSTED
    );
}

#[cfg(windows)]
#[test]
fn a_publish_refused_with_os_8_exits_store_full_and_logs_only_its_kind() {
    use kumochi_brain::credential::CredentialError;

    let refused = |code| {
        CredentialError::from(keyring::Error::PlatformFailure(Box::new(
            keyring::windows::Error(code),
        )))
    };
    let dir = scratch::dir("brain-store-full-log");
    let subscriber = logging::file_subscriber(&dir, constants::BRAIN_LOG).unwrap();
    let codes = tracing::subscriber::with_default(subscriber, || {
        [8, 5].map(|code| detached_exit(Err(BrainError::publish_refused(refused(code)))))
    });

    assert_eq!(codes, [constants::BRAIN_EXIT_STORE_FULL, 1]);
    assert!(matches!(
        BrainError::publish_refused(refused(8)),
        BrainError::CredentialStoreFull
    ));
    let log: String = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(log.lines().any(|line| line.contains("ERROR")
        && line.ends_with("brain stopped kind=\"credential_store_full\"")));
    assert!(log.lines().any(|line| line.contains("ERROR")
        && line.ends_with("brain stopped kind=\"credential\" os_code=5")));
}

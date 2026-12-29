use super::*;
use std::collections::BTreeSet;
use std::path::Path;

#[test]
fn executable_names_resolve_only_the_native_sibling() {
    #[cfg(not(windows))]
    let (shell, brain, shell_path, brain_path) =
        ("kumochi", "kumochid", "/app/kumochi", "/app/kumochid");
    #[cfg(windows)]
    let (shell, brain, shell_path, brain_path) = (
        "kumochi.exe",
        "kumochid.exe",
        "C:/app/kumochi.exe",
        "C:/app/kumochid.exe",
    );
    assert_eq!(SHELL_EXE, shell);
    assert_eq!(BRAIN_EXE, brain);
    assert_eq!(
        Path::new(shell_path).with_file_name(BRAIN_EXE),
        Path::new(brain_path)
    );
    assert_eq!(
        Path::new(brain_path).with_file_name(SHELL_EXE),
        Path::new(shell_path)
    );
}

#[test]
fn identities_preserve_stored_names_and_profile_aliases() {
    let release = ProductIdentity::RELEASE;
    let dev = ProductIdentity::DEV;
    assert_eq!(
        [
            release.data_dir,
            release.credential_service,
            release.instance_service,
            release.object_prefix,
            release.shell_lock
        ],
        [
            "Kumochi",
            "Kumochi",
            "Kumochi instance",
            "kumochi",
            "kumochi-shell"
        ]
    );
    assert_eq!(
        [
            dev.data_dir,
            dev.credential_service,
            dev.instance_service,
            dev.object_prefix,
            dev.shell_lock
        ],
        [
            "Kumochi Dev",
            "Kumochi Dev",
            "Kumochi Dev instance",
            "kumochi-dev",
            "kumochi-dev-shell"
        ]
    );
    let expected = match (cfg!(feature = "gate-identity"), cfg!(debug_assertions)) {
        (true, _) => ProductIdentity::GATE,
        (false, true) => dev,
        (false, false) => release,
    };
    assert_eq!(ProductIdentity::ACTIVE, expected);
    assert_eq!(
        [
            release.display_name,
            dev.display_name,
            ProductIdentity::GATE.display_name
        ],
        ["Kumochi", "Kumochi Dev", "Kumochi Gate"]
    );
    assert_eq!(DATA_DIR, expected.data_dir);
    assert_eq!(CREDENTIAL_SERVICE, expected.credential_service);
    assert_eq!(INSTANCE_SERVICE, expected.instance_service);
    assert_eq!(OBJECT_PREFIX, expected.object_prefix);
    assert_eq!(SHELL_LOCK, expected.shell_lock);
    assert_eq!(SHELL_APP_ID, expected.shell_app_id);
    assert_eq!(VOICE_CONTAINER, expected.voice_container);
    assert_eq!(SEAL_CONTAINER, expected.seal_container);
    assert_eq!(SVG_CONTAINER, expected.svg_container);
}

#[test]
fn the_gate_identity_shares_no_stored_name_with_the_real_ones() {
    let gate = ProductIdentity::GATE;
    assert_eq!(
        [
            gate.data_dir,
            gate.credential_service,
            gate.instance_service,
            gate.object_prefix,
            gate.shell_lock
        ],
        [
            "Kumochi Gate",
            "Kumochi Gate",
            "Kumochi Gate instance",
            "kumochi-gate",
            "kumochi-gate-shell"
        ]
    );
    assert_eq!(
        instance_target(gate.instance_service, 7),
        "capability-7.Kumochi Gate instance"
    );
    assert_eq!(
        generation_target(gate.credential_service, "host", "00ff", 0),
        "Kumochi Gate/gen/host/00ff/0"
    );
    let targets: BTreeSet<_> = account_targets(gate.credential_service).collect();
    assert_eq!(targets.len(), 262);
    for real in [ProductIdentity::RELEASE, ProductIdentity::DEV] {
        assert!(targets.is_disjoint(&account_targets(real.credential_service).collect()));
    }
}

#[test]
fn host_anchors_are_separate_from_every_edition_folder() {
    let identities = [
        ProductIdentity::RELEASE,
        ProductIdentity::DEV,
        ProductIdentity::GATE,
    ];
    assert_eq!(
        identities.map(|identity| identity.host_anchor_dir),
        [
            "Kumochi Host Anchor",
            "Kumochi Dev Host Anchor",
            "Kumochi Gate Host Anchor",
        ]
    );
    let folders: BTreeSet<_> = identities
        .into_iter()
        .flat_map(|identity| [identity.data_dir, identity.host_anchor_dir])
        .map(str::to_ascii_lowercase)
        .collect();
    assert_eq!(folders.len(), 6);
    assert_eq!(HOST_ANCHOR_DIR, ProductIdentity::ACTIVE.host_anchor_dir);
}

#[test]
fn each_edition_has_its_own_shell_app_id() {
    assert_eq!(
        [
            ProductIdentity::RELEASE.shell_app_id,
            ProductIdentity::DEV.shell_app_id,
            ProductIdentity::GATE.shell_app_id,
        ],
        [
            "ai.kumochi.shell",
            "ai.kumochi.dev.shell",
            "ai.kumochi.gate.shell"
        ]
    );
}

#[test]
fn mac_packaging_names_are_pinned_and_do_not_overlap() {
    let names = |ids: AppleIds| {
        [
            ids.shell,
            ids.brain,
            ids.picture,
            ids.app_group,
            ids.instance_group,
        ]
    };
    let dev = names(AppleIds::DEV);
    let release = names(AppleIds::RELEASE);
    assert_eq!(
        dev,
        [
            "ai.kumochi.dev.shell",
            "ai.kumochi.dev.brain",
            "ai.kumochi.dev.picture",
            "ai.kumochi.dev.shared",
            "ai.kumochi.dev.instance",
        ]
    );
    assert_eq!(
        release,
        [
            "ai.kumochi.shell",
            "ai.kumochi.brain",
            "ai.kumochi.picture",
            "ai.kumochi.shared",
            "ai.kumochi.instance",
        ]
    );
    assert_eq!(
        dev.into_iter()
            .chain(release)
            .collect::<BTreeSet<_>>()
            .len(),
        10
    );
}

#[test]
fn the_mac_admits_dev_and_release_as_themselves_and_never_gate() {
    assert_eq!(
        AppleIds::admitted(ProductIdentity::DEV),
        Some(AppleIds::DEV)
    );
    assert_eq!(
        AppleIds::admitted(ProductIdentity::RELEASE),
        Some(AppleIds::RELEASE)
    );
    assert_eq!(AppleIds::admitted(ProductIdentity::GATE), None);
}

/// The Mac's speech workers belong in two arm64 builds only: a debug build of Dev, and Release's
/// bundle made with the speech libraries. A bundle of either edition made without them neither
/// starts the workers nor offers speech input, since its install would download a model nothing
/// in it can load. Nor does an ordinary optimized build, or Gate. That is why `mac-bundle --beta`
/// requires `--speech-libraries`.
#[test]
fn mac_speech_runs_in_an_arm64_debug_dev_build_and_a_release_bundle_with_the_libraries() {
    let arm64 = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let libraries = cfg!(feature = "mac-speech-libraries");
    let bundle = cfg!(any(
        feature = "mac-bundle-dev",
        feature = "mac-bundle-release"
    ));
    let dev = arm64 && cfg!(debug_assertions) && (!bundle || libraries);
    let release = arm64 && cfg!(feature = "mac-bundle-release") && libraries;
    assert_eq!(ProductIdentity::DEV.mac_speech(), dev);
    assert_eq!(ProductIdentity::RELEASE.mac_speech(), release);
    assert!(!(dev && release), "one build hears as one edition");
    assert!(!ProductIdentity::GATE.mac_speech());
}

#[test]
fn each_edition_has_its_own_voice_container() {
    assert_eq!(
        [
            ProductIdentity::RELEASE.voice_container,
            ProductIdentity::DEV.voice_container,
            ProductIdentity::GATE.voice_container,
        ],
        ["Kumochi.Voice", "KumochiDev.Voice", "KumochiGate.Voice"]
    );
}

#[test]
fn each_edition_has_its_own_seal_container() {
    assert_eq!(
        [
            ProductIdentity::RELEASE.seal_container,
            ProductIdentity::DEV.seal_container,
            ProductIdentity::GATE.seal_container,
        ],
        ["Kumochi.Seal", "KumochiDev.Seal", "KumochiGate.Seal"]
    );
}

#[test]
fn each_edition_has_its_own_svg_container() {
    assert_eq!(
        [
            ProductIdentity::RELEASE.svg_container,
            ProductIdentity::DEV.svg_container,
            ProductIdentity::GATE.svg_container,
        ],
        ["Kumochi.Svg", "KumochiDev.Svg", "KumochiGate.Svg"]
    );
}

#[test]
fn account_inventory_is_exact_bounded_and_disjoint() {
    let inventory = |service: &str| {
        let actual: Vec<_> = account_targets(service).collect();
        let set: BTreeSet<_> = actual.iter().cloned().collect();
        let mut expected: BTreeSet<_> = ["host", "signout", "chatgpt", "revoke"]
            .map(|name| format!("{service}/{name}"))
            .into_iter()
            .collect();
        for record in ["chatgpt", "revoke"] {
            for slot in 0..2 {
                for index in 0..64 {
                    expected.insert(format!("{service}/{record}/{slot}/{index}"));
                }
            }
        }
        expected.insert(format!("anthropic-key.{service}"));
        expected.insert(format!("anthropic-key-staged.{service}"));
        assert_eq!(actual.len(), 262);
        assert_eq!(set, expected);
        set
    };
    let release = inventory("Kumochi");
    let dev = inventory("Kumochi Dev");
    assert!(release.is_disjoint(&dev));
    assert_eq!(anthropic_key_target("Kumochi"), "anthropic-key.Kumochi");
    assert_eq!(
        anthropic_staging_target("Kumochi"),
        "anthropic-key-staged.Kumochi"
    );
    assert_eq!(
        anthropic_key_target("Kumochi Dev"),
        "anthropic-key.Kumochi Dev"
    );
    assert_eq!(
        anthropic_staging_target("Kumochi Dev"),
        "anthropic-key-staged.Kumochi Dev"
    );
}

#[test]
fn instance_accounts_and_windows_targets_keep_their_spelling() {
    for (session, account) in [
        (0, "capability-0"),
        (1, "capability-1"),
        (u32::MAX, "capability-4294967295"),
    ] {
        assert_eq!(instance_entry(session), account);
    }
    assert_eq!(
        instance_target(ProductIdentity::RELEASE.instance_service, 7),
        "capability-7.Kumochi instance"
    );
    assert_eq!(
        instance_target(ProductIdentity::DEV.instance_service, 7),
        "capability-7.Kumochi Dev instance"
    );
    let run = "0123456789abcdef0123456789abcdef";
    assert!(is_run_id(run));
    for bad in [
        "",
        &run[..31],
        &format!("{run}0"),
        &run.to_uppercase(),
        "g123456789abcdef0123456789abcdef",
    ] {
        assert!(!is_run_id(bad), "{bad:?}");
    }
    assert_eq!(run_instance_entry(run), format!("capability-run-{run}"));
    assert_eq!(
        run_instance_target(ProductIdentity::GATE.instance_service, run),
        format!("capability-run-{run}.Kumochi Gate instance")
    );
    assert_ne!(
        run_instance_target(ProductIdentity::GATE.instance_service, run),
        instance_target(ProductIdentity::GATE.instance_service, 7)
    );
}

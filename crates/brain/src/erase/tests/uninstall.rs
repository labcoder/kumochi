//! Uninstalling on the same real held folder: what goes with the box empty and ticked, and what a
//! running shell, a stuck connection or a crash leaves.

use kumochi_protocol::constants::{HOST_ANCHOR_DIR, INSTANCE_SERVICE, STORE_FILE};

use super::super::uninstall::{Scope, Stopped, run as uninstall};
use super::*;

fn remove(fixture: &Fixture, scope: Scope) -> Result<u32, Stopped> {
    uninstall(
        &fixture.lock,
        &fixture.profile,
        scope,
        || Ok((fixture.store.clone(), PasteStage::Shared)),
        SERVICE,
        || Ok(()),
    )
}

fn plant(store: &FakeStore, target: &str) {
    store
        .set(
            target,
            &kumochi_protocol::Secret::new(zeroize::Zeroizing::new(vec![1])),
        )
        .expect("planted entry");
}

/// Every file under `dir` with its bytes, but the files uninstalling is about.
fn kept(dir: &Path, found: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in fs::read_dir(dir).expect("folder") {
        let path = entry.expect("entry").path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("name");
        if name.starts_with(AUTHORITY_FILE) || name.starts_with(CLAUDE_CODE_DIR) {
            continue;
        }
        if path.is_dir() {
            kept(&path, found);
        } else if name != SESSION_LOCK && !name.starts_with(SHELL_LOCK) {
            let bytes = fs::read(&path).expect("file");
            found.push((path, bytes));
        }
    }
}

fn data(fixture: &Fixture) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    kept(&fixture.local, &mut found);
    kept(fixture.roaming(), &mut found);
    found.sort();
    found
}

#[test]
fn an_empty_box_removes_the_connections_and_keeps_every_other_byte() {
    let fixture = profile_in_use("uninstall-keep");
    let capability = format!("capability-3.{INSTANCE_SERVICE}");
    let foreign = "capability-3.Another edition instance";
    plant(&fixture.store, &capability);
    plant(&fixture.store, foreign);
    let before = data(&fixture);
    assert!(before.len() > 4, "the profile has data to keep");

    assert_eq!(remove(&fixture, Scope::Connections), Ok(0));

    assert_eq!(fixture.store.names(), [foreign]);
    assert!(!fixture.local.join(CLAUDE_CODE_DIR).exists());
    assert!(!fixture.local.join(CLAUDE_CODE_DELETING).exists());
    assert_eq!(data(&fixture), before);
    // The next install opens the same profile, signed out, and can save a key again.
    let mut vault = Vault::with_lock(
        fixture.store.clone(),
        PasteStage::Shared,
        SERVICE,
        Arc::clone(&fixture.lock),
        authority::Missing::Refuse,
    )
    .expect("the kept profile opens");
    vault.save_anthropic_key(b"another-key").expect("a new key");
    assert!(credentials(&fixture.store) > 0);
}

#[test]
fn a_ticked_box_leaves_no_folder_and_no_anchor() {
    let fixture = profile_in_use("uninstall-everything");
    let anchor = fixture.local.with_file_name(HOST_ANCHOR_DIR);
    private_dirs(&anchor).expect("anchor folder");
    fs::write(anchor.join("host.anchor"), [7; 32]).expect("anchor");
    whole_part(&fixture.local.join(MODELS_DIR), VoicePart::ALL[0]);

    assert_eq!(remove(&fixture, Scope::Everything), Ok(0));

    assert_eq!(credentials(&fixture.store), 0);
    assert!(!fixture.roaming().exists(), "the settings folder");
    assert!(!anchor.exists(), "the anchor");
    assert!(!fixture.local.exists(), "the local folder");
}

#[test]
fn a_running_shell_stops_it_before_anything_is_deleted() {
    let fixture = profile_in_use("uninstall-open");
    let shell = File::create(fixture.local.join(format!("{SHELL_LOCK}-3.lock"))).expect("lock");
    shell.try_lock().expect("the shell's lock");
    let before = (data(&fixture).len(), fixture.store.names());

    assert_eq!(remove(&fixture, Scope::Everything), Err(Stopped::Open));

    assert_eq!((data(&fixture).len(), fixture.store.names()), before);
    assert!(fixture.local.join(CLAUDE_CODE_DIR).exists());
    drop(shell);
    assert_eq!(remove(&fixture, Scope::Everything), Ok(0));
}

#[test]
fn a_connection_that_stays_leaves_chats_and_settings_alone() {
    let fixture = profile_in_use("uninstall-stuck");
    let before = data(&fixture);
    fixture.store.0.lock().expect("fake lock").refuse_deletes = true;

    assert_eq!(
        remove(&fixture, Scope::Everything),
        Err(Stopped::Left(only(&[Category::Connections])))
    );

    assert_eq!(data(&fixture), before);
    assert_eq!(owed(&fixture.local), Ok(None), "nothing more is owed");
    fixture.store.0.lock().expect("fake lock").refuse_deletes = false;
    assert_eq!(remove(&fixture, Scope::Everything), Ok(0), "Retry finishes");
}

#[test]
fn a_running_claude_code_keeps_its_folder_and_is_named() {
    let fixture = profile_in_use("uninstall-claude");
    let running = File::create(fixture.local.join(CLAUDE_CODE_LOCK)).expect("lock");
    running.try_lock().expect("another brain's lock");

    assert_eq!(
        remove(&fixture, Scope::Everything),
        Err(Stopped::Left(only(&[Category::ClaudeSignIn])))
    );

    assert!(fixture.local.join(CLAUDE_CODE_DIR).exists());
    assert!(fixture.local.join(STORE_FILE).exists());
}

#[test]
fn a_crash_after_the_box_was_ticked_is_finished_by_a_start_or_another_uninstall() {
    for again in [true, false] {
        let fixture = profile_in_use(&format!("uninstall-crash-{again}"));
        let crashed = panic::catch_unwind(AssertUnwindSafe(|| {
            uninstall(
                &fixture.lock,
                &fixture.profile,
                Scope::Everything,
                || Ok((fixture.store.clone(), PasteStage::Shared)),
                SERVICE,
                || panic!("the process ended"),
            )
        }));
        assert!(crashed.is_err(), "the erase stopped halfway");
        assert!(matches!(owed(&fixture.local), Ok(Some(_))), "it stays owed");

        if again {
            assert_eq!(remove(&fixture, Scope::Everything), Ok(0));
            assert!(!fixture.local.exists());
        } else {
            assert_eq!(erase(&fixture), Remaining::default());
            assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
        }
        assert_eq!(credentials(&fixture.store), 0);
    }
}

#[test]
fn another_profiles_connections_stay_with_their_anchor_and_are_counted() {
    let fixture = profile_in_use("uninstall-others");
    let anchor = fixture.local.with_file_name(HOST_ANCHOR_DIR);
    private_dirs(&anchor).expect("anchor folder");
    let theirs =
        kumochi_protocol::constants::generation_target(SERVICE, "github", &"ab".repeat(16), 0);
    plant(&fixture.store, &theirs);

    assert_eq!(remove(&fixture, Scope::Everything), Ok(1));

    assert_eq!(fixture.store.names(), [theirs]);
    assert!(anchor.exists());
}

/// The uninstaller's own start, on a key saved in the real Credential Manager.
#[cfg(windows)]
#[test]
#[ignore = "writes Kumochi Gate's entries in Credential Manager; run only by the hosted command in windows-installer.yml"]
fn the_uninstaller_removes_a_key_from_the_real_credential_manager() {
    use kumochi_protocol::constants::{CREDENTIAL_SERVICE, ProductIdentity, instance_target};

    use crate::platform::credential::{NativeCredentialStore, admitted_stage};

    assert_eq!(ProductIdentity::ACTIVE, ProductIdentity::GATE);
    let path = crate::store::default_path().expect("the Gate profile's place");
    let local = path.parent().expect("product folder");
    let saved = || {
        let found = NativeCredentialStore.owned(&format!("{CREDENTIAL_SERVICE}/gen/"));
        found.expect("Credential Manager lists its names").len()
    };
    assert_eq!(saved(), 0, "a computer without this profile");
    let lock = crate::profile_lock(&path.with_file_name(SESSION_LOCK)).expect("profile lock");
    let mut vault = Vault::with_lock(
        NativeCredentialStore,
        admitted_stage(),
        CREDENTIAL_SERVICE,
        lock,
        authority::Missing::Create,
    )
    .expect("vault");
    vault.save_anthropic_key(b"made-up-key").expect("saved");
    drop(vault);
    let capability = instance_target(INSTANCE_SERVICE, 77);
    let secret = kumochi_protocol::Secret::new(zeroize::Zeroizing::new(vec![1]));
    NativeCredentialStore
        .set(&capability, &secret)
        .expect("a leftover capability");
    assert!(saved() > 0);

    assert_eq!(crate::startup::uninstall(Scope::Connections), 0);

    assert_eq!(saved(), 0);
    let left = NativeCredentialStore.get(&capability).expect("a read");
    assert!(left.is_none(), "the leftover capability");
    assert!(local.join(AUTHORITY_FILE).exists(), "the profile stays");
    assert_eq!(crate::startup::uninstall(Scope::Everything), 0);
    assert!(!local.exists());
}

#[test]
fn a_profile_that_was_never_opened_leaves_no_folder_behind() {
    let scratch = Scratch::trusted("uninstall-unused");
    let local = scratch.dir().join("local");
    private_dirs(&local).expect("product folder");
    let fixture = Fixture {
        profile: Profile {
            settings: Settings::Apart(scratch.dir().join("roaming")),
            claude: local.clone(),
        },
        lock: Arc::new(SessionLock::try_acquire(&local.join(SESSION_LOCK)).expect("profile lock")),
        store: FakeStore::default(),
        local,
        scratch,
    };

    assert_eq!(remove(&fixture, Scope::Connections), Ok(0));

    assert!(!fixture.local.exists());
}

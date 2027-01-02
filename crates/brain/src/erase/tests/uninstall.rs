//! Uninstalling on the same real held folder: what goes with the box empty and ticked, and what a
//! running shell, a stuck connection or a crash leaves.

use kumochi_protocol::constants::{HOST_ANCHOR_DIR, INSTANCE_SERVICE, STORE_FILE};

use super::super::uninstall::{Left, Scope, Stopped, run as uninstall};
use super::*;

/// Everything asked for is gone.
fn gone() -> Left {
    Left::default()
}

fn stays(categories: &[Category]) -> Left {
    Left {
        remaining: only(categories),
        ..Left::default()
    }
}

fn remove(fixture: &Fixture, scope: Scope) -> Result<Left, Stopped> {
    uninstall(
        &fixture.lock,
        &fixture.profile,
        scope,
        || Ok((fixture.store.clone(), PasteStage::Shared)),
        SERVICE,
        || Ok(()),
    )
}

#[cfg(windows)]
#[test]
fn no_shader_or_abandoned_save_survives_delete_or_either_uninstall() {
    for scope in [None, Some(Scope::Connections), Some(Scope::Everything)] {
        let fixture = profile_in_use("shader-erase");
        let folder = fixture.local.join(kumochi_storage::SHADER_CACHE_DIR);
        private_dirs(&folder).expect("shader folder");
        for name in ["fxc.bin", "fxc.part"] {
            fs::write(folder.join(name), [1; 9]).expect("entry");
        }
        if let Some(scope) = scope {
            assert_eq!(remove(&fixture, scope), Ok(gone()));
        } else {
            mark(&fixture.local, Models::Remove).expect("owed");
            assert!(erase(&fixture).is_empty());
        }
        assert!(!folder.exists(), "cache survived {scope:?}");
    }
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
        } else if ![SESSION_LOCK, crate::update::LOCK].contains(&name)
            && !name.starts_with(SHELL_LOCK)
        {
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
    crate::update::keep_reviews(
        &fixture.local,
        1,
        crate::update::tests::reviews(1, &[]).as_bytes(),
    )
    .expect("the signed review cache");
    let capability = format!("capability-3.{INSTANCE_SERVICE}");
    let foreign = "capability-3.Another edition instance";
    plant(&fixture.store, &capability);
    plant(&fixture.store, foreign);
    let before = data(&fixture);
    assert!(before.len() > 4, "the profile has data to keep");

    assert_eq!(remove(&fixture, Scope::Connections), Ok(gone()));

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
    crate::update::keep_reviews(
        &fixture.local,
        1,
        crate::update::tests::reviews(1, &[]).as_bytes(),
    )
    .expect("the signed review cache");
    let anchor = fixture.local.with_file_name(HOST_ANCHOR_DIR);
    private_dirs(&anchor).expect("anchor folder");
    fs::write(anchor.join("host.anchor"), [7; 32]).expect("anchor");
    whole_part(&fixture.local.join(MODELS_DIR), VoicePart::ALL[0]);

    assert_eq!(remove(&fixture, Scope::Everything), Ok(gone()));

    assert_eq!(credentials(&fixture.store), 0);
    assert!(!fixture.roaming().exists(), "the settings folder");
    assert!(!anchor.exists(), "the anchor");
    assert!(!fixture.local.exists(), "the local folder");
}

#[test]
fn a_running_shell_stops_it_before_anything_is_deleted() {
    let fixture = profile_in_use("uninstall-open");
    let shell = File::create(fixture.local.join(format!("{SHELL_LOCK}-3.lock"))).expect("lock");
    // As the shell holds it: a child another test starts must not keep it past the drop.
    let shell = platform::UnlockOnDrop(shell);
    shell.0.try_lock().expect("the shell's lock");
    let before = (data(&fixture).len(), fixture.store.names());

    assert_eq!(remove(&fixture, Scope::Everything), Err(Stopped::Open));

    assert_eq!((data(&fixture).len(), fixture.store.names()), before);
    assert!(fixture.local.join(CLAUDE_CODE_DIR).exists());
    drop(shell);
    assert_eq!(remove(&fixture, Scope::Everything), Ok(gone()));
}

/// Setup holds an update's lock while it replaces the programs. An uninstall asked for then
/// would remove what Setup is putting in place, so it stops as for an open Kumochi.
#[test]
fn an_update_being_installed_stops_it_before_anything_is_deleted() {
    let fixture = profile_in_use("uninstall-updating");
    let updates = fixture.local.join(crate::update::FOLDER);
    private_dirs(&updates).expect("the downloads' folder");
    let setup = platform::open_alone(&updates.join(crate::update::LOCK)).expect("the lock");
    // Setup's end leaves no copy of its lock. A child another test starts would, past the drop.
    let setup = platform::UnlockOnDrop(setup);
    let before = (data(&fixture).len(), fixture.store.names());

    assert_eq!(remove(&fixture, Scope::Everything), Err(Stopped::Open));

    assert_eq!((data(&fixture).len(), fixture.store.names()), before);
    assert!(fixture.local.join(CLAUDE_CODE_DIR).exists());
    drop(setup);
    assert_eq!(remove(&fixture, Scope::Everything), Ok(gone()));
}

/// Whoever locked it may have written to it, or let no one else open it.
#[cfg(windows)]
#[test]
fn a_shell_lock_that_cannot_be_judged_counts_as_open() {
    let fixture = profile_in_use("uninstall-unread-lock");
    let before = (data(&fixture).len(), fixture.store.names());
    let path = fixture.local.join(format!("{SHELL_LOCK}-3.lock"));
    for shared in [0, 7] {
        let shell = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(shared)
            .open(&path)
            .expect("lock");
        shell.set_len(1).expect("a byte in it");
        shell.try_lock().expect("the shell's lock");

        assert_eq!(remove(&fixture, Scope::Everything), Err(Stopped::Open));

        drop(shell);
        assert_eq!((data(&fixture).len(), fixture.store.names()), before);
    }
}

#[test]
fn a_profile_it_cannot_look_at_is_unknown_and_untouched() {
    let mut fixture = profile_in_use("uninstall-unknown");
    let before = (data(&fixture), fixture.store.names());
    fixture.profile.claude = fixture.scratch.dir().join("elsewhere");

    assert_eq!(remove(&fixture, Scope::Everything), Err(Stopped::Unknown));

    assert_eq!((data(&fixture), fixture.store.names()), before);
}

/// Claude Code's folder holds the only key to the log each leftover launch left under the real
/// home. Delete everything and both uninstalls deleted the folder and left that log for good.
/// Each now deletes the log first, and keeps the folder while the log can't go.
#[cfg(target_os = "macos")]
#[test]
fn a_leftover_launchs_log_goes_before_claude_codes_folder() {
    use std::os::unix::fs::PermissionsExt as _;

    use crate::engines::claude_code::policy::question_log;

    for scope in [None, Some(Scope::Connections), Some(Scope::Everything)] {
        let mut fixture = one_folder("erase-claude-log");
        let home = fixture.scratch.dir().join("home");
        let claude = fixture.local.join(CLAUDE_CODE_DIR);
        let left = claude.join(ENGINE_DIR).join("left");
        private_dirs(left.join("work")).expect("a leftover launch");
        let log = question_log(&home, &left.join("work")).expect("a nameable path");
        fs::create_dir_all(log.join("mcp-logs-kumochi")).expect("its log");
        fixture.profile.home = Ok(Some(home));
        if scope.is_none() {
            mark(&fixture.local, Models::Remove).expect("owed");
        }
        let run = || match scope {
            Some(scope) => remove(&fixture, scope).map(|left| left.remaining),
            None => Ok(erase(&fixture)),
        };

        // Writable by its group, the folder the logs are in is one the deletion won't hold.
        let logs = log.parent().expect("the logs folder");
        fs::set_permissions(logs, fs::Permissions::from_mode(0o775)).expect("mode");
        assert_eq!(run(), Ok(only(&[Category::ClaudeSignIn])), "{scope:?}");
        assert!(left.exists() && log.exists(), "{scope:?}");

        fs::set_permissions(logs, fs::Permissions::from_mode(0o755)).expect("mode");
        assert_eq!(run(), Ok(Remaining::default()), "{scope:?}");
        assert!(
            !claude.exists() && !log.exists() && logs.exists(),
            "{scope:?}"
        );
    }
}

/// On the Mac Claude Code's sign-in is in the keychain, which deleting its folder doesn't touch.
/// Delete everything and both uninstalls delete both entries named after this profile's config
/// folder, and no other, whether or not the folder is still there. A keychain that gives no
/// answer is reported, and keeps the folder and the marker of a Disconnect that didn't finish,
/// while either is there. With neither, nothing says a sign-in was kept, and the refusal holds
/// nothing up.
#[cfg(target_os = "macos")]
#[test]
fn claude_codes_keychain_entries_go_with_its_folder() {
    use std::sync::{Arc, Mutex};

    use crate::engines::claude_code::policy::keychain_names;
    use crate::platform::claude::FakeKeychain;

    let others = [
        "Claude Code-credentials",
        "Claude Code-credentials-00000000",
    ];
    let scopes = [None, Some(Scope::Connections), Some(Scope::Everything)];
    let cases = [(true, true), (false, true), (false, false)]
        .into_iter()
        .flat_map(|there| [(there, true), (there, false)]);
    for (scope, ((folder, marker), locked)) in scopes
        .into_iter()
        .flat_map(|scope| cases.clone().map(move |case| (scope, case)))
    {
        let mut fixture = one_folder("erase-claude-entries");
        let claude = fixture.local.join(CLAUDE_CODE_DIR);
        let deleting = fixture.local.join(CLAUDE_CODE_DELETING);
        let own = keychain_names(&claude.join("config")).expect("an ASCII path");
        let names = own.iter().map(|name| name.as_str().to_owned());
        let fake = Arc::new(Mutex::new(FakeKeychain {
            names: names.chain(others.map(Into::into)).collect(),
            locked,
        }));
        fixture.profile.keychain = Some(Arc::<Mutex<FakeKeychain>>::clone(&fake));
        if !folder {
            fs::remove_dir_all(&claude).expect("no folder");
        }
        if !marker {
            fs::remove_file(&deleting).expect("no marker");
        }
        if scope.is_none() {
            mark(&fixture.local, Models::Remove).expect("owed");
        }
        let left = match scope {
            Some(scope) => remove(&fixture, scope).map(|left| left.remaining),
            None => Ok(erase(&fixture)),
        };
        let case = format!("{scope:?}, folder {folder}, marker {marker}, locked {locked}");
        let kept = fake.lock().expect("the stand-in").names.clone();

        if locked && marker {
            assert_eq!(left, Ok(only(&[Category::ClaudeSignIn])), "{case}");
            assert_eq!(
                (claude.exists(), deleting.exists()),
                (folder, true),
                "{case}"
            );
            assert_eq!(kept.len(), 4, "{case}");
        } else {
            assert_eq!(left, Ok(Remaining::default()), "{case}");
            assert!(!claude.exists() && !deleting.exists(), "{case}");
            assert_eq!(kept.len(), if locked { 4 } else { 2 }, "{case}");
            assert!(locked || kept == others, "{case}");
        }
    }
}

/// Only the folder is Claude Code's. What has its marker's name must be that marker to go.
#[test]
fn a_folder_with_the_markers_name_is_left_alone() {
    let fixture = profile_in_use("uninstall-marker");
    let marker = fixture.local.join(CLAUDE_CODE_DELETING);
    fs::remove_file(&marker).expect("no marker");
    private_dirs(&marker).expect("a folder in its place");
    fs::write(marker.join("mine.txt"), b"mine").expect("someone's file");

    assert_eq!(
        remove(&fixture, Scope::Connections),
        Ok(stays(&[Category::ClaudeSignIn]))
    );

    assert_eq!(fs::read(marker.join("mine.txt")).expect("kept"), b"mine");
    assert!(!fixture.local.join(CLAUDE_CODE_DIR).exists());
}

/// A brain that another session starts from here may hold Claude Code's lock, and a lock file with
/// something in it isn't only a lock.
#[test]
fn only_empty_locks_nobody_holds_are_tidied_away() {
    for held in [true, false] {
        let fixture = never_opened(&format!("uninstall-tidy-{held}"));
        let path = fixture.local.join(format!("{SHELL_LOCK}-3.lock"));
        let taken = std::cell::RefCell::new(None);
        let started = || {
            let lock = File::create(&path).expect("lock");
            if held {
                lock.try_lock().expect("a shell that just started");
                *taken.borrow_mut() = Some(lock);
            } else {
                fs::write(&path, b"mine").expect("something in it");
            }
        };
        let left = uninstall(
            &fixture.lock,
            &fixture.profile,
            Scope::Connections,
            || {
                started();
                Ok((fixture.store.clone(), PasteStage::Shared))
            },
            SERVICE,
            || Ok(()),
        );

        assert_eq!(left, Ok(gone()));
        assert!(path.exists(), "held: {held}");
        assert!(fixture.local.join(SESSION_LOCK).exists());
    }
}

/// Removing the link would lose the way to the folder behind it.
#[cfg(windows)]
#[test]
fn a_linked_settings_folder_stays_linked() {
    let fixture = never_opened("uninstall-link");
    let target = fixture.scratch.dir().join("target");
    private_dirs(&target).expect("the folder behind it");
    private_dirs(fixture.roaming()).expect("settings folder");
    platform::sherpa::tests::set_junction(fixture.roaming(), &target).expect("a junction");

    assert_eq!(remove(&fixture, Scope::Connections), Ok(gone()));

    assert!(fs::symlink_metadata(fixture.roaming()).is_ok());
}

/// Names only a session can have are this edition's, and a deletion that says it worked is checked.
#[test]
fn only_exact_capabilities_go_and_one_that_stays_stops_the_rest() {
    let fixture = profile_in_use("uninstall-capability");
    let lookalikes = ["backup", "03", "+3", "4294967296"]
        .map(|session| format!("capability-{session}.{INSTANCE_SERVICE}"));
    for name in &lookalikes {
        plant(&fixture.store, name);
    }
    let own = format!("capability-3.{INSTANCE_SERVICE}");
    plant(&fixture.store, &own);
    let before = data(&fixture);
    fixture.store.0.lock().expect("fake lock").sticky_deletes = 1;

    assert_eq!(
        remove(&fixture, Scope::Everything),
        Ok(stays(&[Category::Connections]))
    );
    assert!(fixture.store.names().contains(&own), "it stayed");
    assert_eq!(data(&fixture), before);

    assert_eq!(remove(&fixture, Scope::Everything), Ok(gone()));
    let mut kept = lookalikes.to_vec();
    kept.sort();
    assert_eq!(fixture.store.names(), kept);
}

#[test]
fn a_connection_that_stays_leaves_chats_and_settings_alone() {
    let fixture = profile_in_use("uninstall-stuck");
    let before = data(&fixture);
    fixture.store.0.lock().expect("fake lock").refuse_deletes = true;

    assert_eq!(
        remove(&fixture, Scope::Everything),
        Ok(stays(&[Category::Connections]))
    );

    assert_eq!(data(&fixture), before);
    assert_eq!(owed(&fixture.local), Ok(None), "nothing more is owed");
    fixture.store.0.lock().expect("fake lock").refuse_deletes = false;
    assert_eq!(
        remove(&fixture, Scope::Everything),
        Ok(gone()),
        "Retry finishes"
    );
}

#[test]
fn a_running_claude_code_keeps_its_folder_and_is_named() {
    let fixture = profile_in_use("uninstall-claude");
    let running = File::create(fixture.local.join(CLAUDE_CODE_LOCK)).expect("lock");
    running.try_lock().expect("another brain's lock");
    plant(&fixture.store, &unrecorded());

    assert_eq!(
        remove(&fixture, Scope::Everything),
        Ok(Left {
            remaining: only(&[Category::ClaudeSignIn]),
            others: 1,
            owed: false,
        }),
        "the sign-ins it has no record of are still told"
    );

    assert!(fixture.local.join(CLAUDE_CODE_DIR).exists());
    assert!(fixture.local.join(STORE_FILE).exists());
}

/// The process ends once the erase is recorded, before it deletes anything but the connections.
fn cut_short(fixture: &Fixture) {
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
}

#[test]
fn a_crash_after_the_box_was_ticked_is_finished_by_a_start_or_another_uninstall() {
    for again in [true, false] {
        let fixture = profile_in_use(&format!("uninstall-crash-{again}"));
        cut_short(&fixture);

        if again {
            assert_eq!(remove(&fixture, Scope::Everything), Ok(gone()));
            assert!(!fixture.local.exists());
        } else {
            assert_eq!(erase(&fixture), Remaining::default());
            assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
        }
        assert_eq!(credentials(&fixture.store), 0);
    }
}

/// The next start finishes it, and the person who left the box empty is told so.
#[test]
fn an_empty_box_leaves_an_owed_erase_owed_and_says_so() {
    let fixture = profile_in_use("uninstall-owed");
    cut_short(&fixture);
    let before = (data(&fixture), owed(&fixture.local));

    assert_eq!(
        remove(&fixture, Scope::Connections),
        Ok(Left {
            owed: true,
            ..Left::default()
        })
    );

    assert_eq!((data(&fixture), owed(&fixture.local)), before);
    assert_eq!(erase(&fixture), Remaining::default());
    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
}

/// The store brings a deleted key back after an uninstall that proved it gone was cut short.
#[test]
fn a_key_that_came_back_after_the_proof_is_checked_again() {
    for recorded in [true, false] {
        let fixture = profile_in_use(&format!("uninstall-back-{recorded}"));
        let anchor = fixture.local.with_file_name(HOST_ANCHOR_DIR);
        private_dirs(&anchor).expect("anchor folder");
        fs::write(anchor.join("host.anchor"), [7; 32]).expect("anchor");
        let snapshot = fixture.store.0.lock().expect("fake lock").values.clone();
        let mine = fixture.store.names();
        cut_short(&fixture);
        fixture.store.rollback(&snapshot, &mine);
        if !recorded {
            fs::remove_file(fixture.local.join(AUTHORITY_FILE)).expect("its record is gone");
        }
        let before = data(&fixture);

        let left = remove(&fixture, Scope::Everything);

        if recorded {
            assert_eq!(left, Ok(gone()));
            assert_eq!(credentials(&fixture.store), 0);
            assert!(!fixture.local.exists());
        } else {
            assert_eq!(left, Ok(stays(&[Category::Connections])));
            assert_eq!(fixture.store.names(), mine, "whose they are isn't guessed");
            assert_eq!(data(&fixture), before);
            assert!(anchor.join("host.anchor").exists());
        }
    }
}

/// A key comes back and won't go while Claude Code's folder is being deleted. Its record and the
/// chats must outlast it.
#[test]
#[cfg(windows)]
fn chats_never_go_while_a_connection_is_reported_left() {
    let fixture = profile_in_use("uninstall-back-meanwhile");
    let before = data(&fixture);
    let mine = fixture.store.names();
    let snapshot = fixture.store.0.lock().expect("fake lock").values.clone();
    let (store, names) = (fixture.store.clone(), mine.clone());
    platform::pause_after_check(
        fixture.local.join(CLAUDE_CODE_DIR),
        Box::new(move || {
            store.rollback(&snapshot, &names);
            store.0.lock().expect("fake lock").refuse_deletes = true;
        }),
    );

    assert_eq!(
        remove(&fixture, Scope::Everything),
        Ok(stays(&[Category::Connections]))
    );

    assert!(!fixture.local.join(CLAUDE_CODE_DIR).exists());
    assert_eq!(fixture.store.names(), mine);
    assert!(fixture.local.join(AUTHORITY_FILE).exists());
    assert_eq!(data(&fixture), before);
}

/// The anchor's folder holds only what its owner put there, until someone else adds to it.
#[test]
fn only_the_anchors_own_files_leave_its_folder() {
    let fixture = profile_in_use("uninstall-anchor");
    let anchor = fixture.local.with_file_name(HOST_ANCHOR_DIR);
    private_dirs(anchor.join("theirs")).expect("someone's folder");
    let stage = format!("{}.part", "0a".repeat(16));
    for name in ["host.anchor", &stage, "notes.part"] {
        fs::write(anchor.join(name), [7; 32]).expect("a file");
    }

    assert_eq!(remove(&fixture, Scope::Everything), Ok(gone()));

    assert_eq!(names(&anchor), ["notes.part", "theirs"]);
}

/// A generation name this profile's records don't have.
fn unrecorded() -> String {
    kumochi_protocol::constants::generation_target(SERVICE, "github", &"ab".repeat(16), 0)
}

#[test]
fn another_profiles_connections_stay_with_their_anchor_and_are_counted() {
    let fixture = profile_in_use("uninstall-others");
    let anchor = fixture.local.with_file_name(HOST_ANCHOR_DIR);
    private_dirs(&anchor).expect("anchor folder");
    let theirs = unrecorded();
    plant(&fixture.store, &theirs);

    assert_eq!(
        remove(&fixture, Scope::Everything),
        Ok(Left {
            others: 1,
            ..Left::default()
        })
    );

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

    let done = Some(kumochi_protocol::constants::UNINSTALL_DONE);
    assert_eq!(crate::startup::uninstall(Scope::Connections), done);

    assert_eq!(saved(), 0);
    let left = NativeCredentialStore.get(&capability).expect("a read");
    assert!(left.is_none(), "the leftover capability");
    assert!(local.join(AUTHORITY_FILE).exists(), "the profile stays");
    assert_eq!(crate::startup::uninstall(Scope::Everything), done);
    assert!(!local.exists());
}

/// A profile with nothing in it but its lock.
fn never_opened(name: &str) -> Fixture {
    let scratch = Scratch::trusted(name);
    let local = scratch.dir().join("local");
    private_dirs(&local).expect("product folder");
    Fixture {
        profile: Profile {
            settings: Settings::Apart(scratch.dir().join("roaming")),
            claude: local.clone(),
            home: Ok(None),
            keychain: None,
        },
        lock: Arc::new(SessionLock::try_acquire(&local.join(SESSION_LOCK)).expect("profile lock")),
        store: FakeStore::default(),
        local,
        scratch,
    }
}

#[test]
fn a_profile_that_was_never_opened_leaves_no_folder_behind() {
    let fixture = never_opened("uninstall-unused");

    assert_eq!(remove(&fixture, Scope::Connections), Ok(gone()));

    assert!(!fixture.local.exists());
}

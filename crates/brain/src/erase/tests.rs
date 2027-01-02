//! Erase at a maintenance start, on a real held folder: what goes, what a lock keeps, and that a
//! cut-short or blocked erase leaves its marker for the next start.

use std::fs::{self, File, OpenOptions};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt as _;
use std::panic::{self, AssertUnwindSafe};

use kumochi_protocol::constants::{CLAUDE_CODE_DELETING, SHELL_LOCK};

use super::*;
use crate::connections::authority;
use crate::connections::vault::fake::{FakeStore, Fault};
use crate::test_support::Scratch;

mod uninstall;

const SERVICE: &str = "kumochi-erase-test";

fn run<S: CredentialStore>(
    lock: &Arc<SessionLock>,
    profile: &Profile,
    models: Models,
    credentials: S,
    stage: PasteStage,
    service: &str,
    forget_container: impl FnOnce() -> std::io::Result<()>,
) -> Result<u32, Remaining> {
    super::run(
        lock,
        profile,
        models,
        credentials,
        stage,
        service,
        forget_container,
        &mut Finalization::default(),
    )
}

struct Fixture {
    scratch: Scratch,
    local: PathBuf,
    profile: Profile,
    lock: Arc<SessionLock>,
    store: FakeStore,
}

/// Folders as the product makes them: the Mac's storage admits only private ones.
fn private_dirs(path: impl AsRef<Path>) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

impl Fixture {
    /// The folder that holds the settings.
    fn roaming(&self) -> &Path {
        self.profile.settings.dir(&self.local)
    }
}

/// A profile in use: history with a purge's copy, a signed-in vault, Claude Code's folder and an
/// unfinished Disconnect's marker, logs, settings and a file nothing names.
fn profile_in_use(name: &str) -> Fixture {
    let scratch = Scratch::trusted(name);
    let local = scratch.dir().join("local");
    let roaming = scratch.dir().join("roaming");
    for dir in [&local, &roaming] {
        private_dirs(dir).expect("product folder");
    }
    let lock = Arc::new(SessionLock::try_acquire(&local.join(SESSION_LOCK)).expect("profile lock"));
    let store = FakeStore::default();
    let mut vault = Vault::with_lock(
        store.clone(),
        PasteStage::Shared,
        SERVICE,
        Arc::clone(&lock),
        authority::Missing::Create,
    )
    .expect("custody-bound vault");
    vault
        .save_anthropic_key(b"key-fixture")
        .expect("one-chunk key");
    drop(vault);
    // A real store at the current schema, task attention included, closed before the erase.
    drop(crate::store::Store::open(&local.join(STORE_FILE)).expect("store"));
    for file in [
        "kumochi.db-wal",
        "kumochi.db.purge-old",
        "stray.bin",
        CLAUDE_CODE_DELETING,
    ] {
        fs::write(local.join(file), b"sentinel").expect("planted file");
    }
    let config = local.join(CLAUDE_CODE_DIR).join("config");
    private_dirs(&config).expect("claude folder");
    fs::write(config.join(".credentials.json"), b"x").expect("sign-in file");
    private_dirs(local.join(LOGS_DIR)).expect("logs");
    fs::write(
        local.join(LOGS_DIR).join("kumochi-brain.2026-12-03.log"),
        b"line",
    )
    .expect("log");
    fs::write(roaming.join(CONFIG_FILE), "assistant_name = \"Sentinel\"\n").expect("settings");
    Fixture {
        scratch,
        profile: Profile {
            settings: Settings::Apart(roaming),
            claude: local.clone(),
            home: Ok(None),
            keychain: None,
        },
        local,
        lock,
        store,
    }
}

/// The same profile with its settings in the local folder, as the Mac keeps them.
fn one_folder(name: &str) -> Fixture {
    let mut fixture = profile_in_use(name);
    let roaming = fixture.roaming().to_owned();
    fs::rename(roaming.join(CONFIG_FILE), fixture.local.join(CONFIG_FILE)).expect("settings");
    fs::remove_dir(&roaming).expect("no roaming folder");
    fixture.profile.settings = Settings::Local;
    fixture
}

fn erase(fixture: &Fixture) -> Remaining {
    run(
        &fixture.lock,
        &fixture.profile,
        Models::Keep,
        fixture.store.clone(),
        PasteStage::Shared,
        SERVICE,
        || Ok(()),
    )
    .err()
    .unwrap_or_default()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir).map_or_default(|entries| {
        entries
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .into_string()
                    .expect("name")
            })
            .collect()
    });
    names.sort();
    names
}

fn credentials(store: &FakeStore) -> usize {
    store
        .names()
        .iter()
        .filter(|name| name.starts_with(SERVICE))
        .count()
}

fn only(categories: &[Category]) -> Remaining {
    let mut remaining = Remaining::default();
    for &category in categories {
        remaining.add(category);
    }
    remaining
}

/// A part with every manifest file at its size, as an install leaves it.
fn whole_part(models: &Path, part: VoicePart) -> PathBuf {
    let dir = models.join(part.dir());
    private_dirs(&dir).expect("part folder");
    let pins = part
        .files()
        .map(|file| (file.name, file.bytes))
        .chain(part.natives().iter().map(|file| (file.name, file.bytes)));
    for (name, bytes) in pins {
        let file = dir.join(name);
        File::create(&file)
            .and_then(|created| created.set_len(bytes))
            .expect("model file");
        // The Mac's model storage opens only finals sealed read-only.
        #[cfg(unix)]
        fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o400))
            .expect("sealed");
    }
    dir
}

#[test]
fn retry_flushes_an_already_swept_profile_if_the_last_unlink_lost_its_marker() {
    let fixture = profile_in_use("erase-last-unlink");
    let proof = fixture.local.join(REMOVE_PROVED);
    platform::mark_len(&proof, 8).expect("durable proof");
    let mut finalization = Finalization(Some((Models::Remove, 7)));
    let result = finalization.finish(|name| {
        if name == REMOVE_PROVED {
            fs::remove_file(&proof).expect("the unlink succeeded");
            return Err(Untrusted::Io);
        }
        Ok(())
    });
    assert_eq!(result, Err(only(&[Category::Other])));
    assert_eq!(owed(&fixture.local), Ok(None));
    assert_eq!(
        Finalization::default().resume(&fixture.lock, Models::Keep),
        None
    );
    assert_eq!(
        finalization.resume(&fixture.lock, Models::Keep),
        Some(Ok(7))
    );
    assert_eq!(finalization.resume(&fixture.lock, Models::Keep), None);
}

#[test]
#[cfg(any(windows, target_os = "macos"))]
fn remove_finalization_retries_only_with_a_checked_parent_chain() {
    let scratch = Scratch::trusted("erase-retry-parent");
    let parent = scratch.dir();
    let local = parent.join("local");
    private_dirs(&local).expect("profile folder");
    let lock = SessionLock::try_acquire(&local.join(SESSION_LOCK)).expect("held profile lock");
    let proof = local.join(REMOVE_PROVED);
    let held = platform::hold_chain(&local).expect("the original chain is admitted");
    platform::mark_len(&proof, 8).expect("durable erase proof");
    let mut finalization = Finalization(Some((Models::Remove, 7)));

    #[cfg(windows)]
    let (chain, leaf) = {
        platform::set_dacl(parent, |user| {
            format!("D:P(A;OICI;FA;;;{user})(A;;FA;;;WD)")
        });
        let chain = platform::hold_chain(&local).err();
        let leaf =
            platform::marker(&proof).and_then(|marker| marker.map(|file| file.len()).transpose());
        (chain, leaf)
    };
    drop(held);
    #[cfg(target_os = "macos")]
    let moved = {
        let moved = parent.join("moved");
        fs::rename(&local, &moved).expect("the local name no longer gives the held folder");
        moved
    };
    let refused = finalization.resume(&lock, Models::Keep);
    #[cfg(windows)]
    platform::set_dacl(parent, |user| format!("D:P(A;OICI;FA;;;{user})"));
    #[cfg(target_os = "macos")]
    fs::rename(&moved, &local).expect("restore the original name");

    #[cfg(windows)]
    {
        assert_eq!(chain, Some(platform::Untrusted::Unsafe));
        assert_eq!(leaf, Ok(Some(8)), "the proof itself is still admitted");
    }
    assert_eq!(refused, Some(Err(only(&[Category::Other]))));
    assert_eq!(fs::metadata(&proof).expect("proof retained").len(), 8);
    assert_eq!(finalization.resume(&lock, Models::Keep), Some(Ok(7)));
    assert!(!proof.exists());
}

#[test]
fn a_remove_retry_after_the_last_unlink_sweeps_the_previously_kept_models() {
    let fixture = one_folder("erase-final-choice");
    let files = EraseFiles(&fixture.lock);
    let models = fixture.local.join(MODELS_DIR);
    let part = VoicePart::SpokenReplies;
    whole_part(&models, part);
    fs::write(fixture.local.join(CONFIG_FILE), listing(&[part])).expect("the model listing");
    mark(&fixture.local, Models::Keep).expect("keep");
    assert_eq!(erase(&fixture), Remaining::default());
    assert!(models.is_dir());
    files
        .mark_len(REMOVE_PROOF_STAGE, 1)
        .expect("a leftover before proof publication");
    assert_eq!(owed_profile(&fixture.lock), Ok(None));

    let mut finalization = Finalization(Some((Models::Keep, 0)));
    assert_eq!(
        finalization.resume(&fixture.lock, Models::Remove),
        None,
        "the Remove request must get another sweep, not completion of Keep"
    );
    assert_eq!(
        owed_profile(&fixture.lock),
        Ok(Some(Owed {
            models: Models::Remove,
            proved: Some(0)
        }))
    );
    assert_eq!(erase(&fixture), Remaining::default());
    assert!(files.absent(&models));
    assert!(files.absent(&fixture.local.join(CONFIG_FILE)));
    assert!(files.absent(&fixture.local.join(REMOVE_PROOF_STAGE)));
}

#[test]
#[cfg(target_os = "macos")]
fn maintenance_removes_a_plain_file_named_logs() {
    let scratch = Scratch::trusted("erase-plain-logs");
    private_dirs(scratch.dir()).expect("a private Support fixture");
    let custody = crate::startup::custody::SessionCustody::bootstrap_at(scratch.dir())
        .expect("a real fixture custody lock");
    let profile = custody.lend_fixture().expect("the borrowed product");
    let files = EraseFiles(&profile);
    let logs = profile.data_dir().join(LOGS_DIR);
    fs::write(&logs, b"fixture").expect("a plain file where the logs directory would be");
    let mut pass = Pass::default();
    sweep_logs(&files, &logs, &mut pass);
    assert_eq!(pass.remaining, Remaining::default());
    assert!(pass.attempted);
    assert!(files.absent(&logs));
}

/// Under the Mac's custody the launch folders are listed through the held product. Claude
/// Code's folder with no launch folder in it, as after a sign-in alone, or with a file at their
/// name, has no log to delete and must not stop the erase, even when the home couldn't be read:
/// only a launch's log needs the home. With a leftover launch, its log goes.
#[test]
#[cfg(target_os = "macos")]
fn a_held_erase_deletes_a_leftover_launchs_log_and_needs_no_launch_folder() {
    use crate::engines::claude_code::policy::question_log;

    let scratch = Scratch::trusted("erase-held-claude-log");
    private_dirs(scratch.dir()).expect("a private Support fixture");
    let custody = crate::startup::custody::SessionCustody::bootstrap_at(scratch.dir())
        .expect("a real fixture custody lock");
    let profile = custody.lend_fixture().expect("the borrowed product");
    let files = EraseFiles(&profile);
    let home = scratch.dir().join("home");
    let told = Ok(Some(home.clone()));
    let claude = profile.data_dir().join(CLAUDE_CODE_DIR);
    let engine = claude.join(ENGINE_DIR);
    private_dirs(claude.join("config")).expect("a signed-in folder");
    assert_eq!(
        forget_outside(&files, &told, None),
        Ok(()),
        "no launch folders"
    );
    let unread = || Err(io::ErrorKind::NotFound.into());
    assert_eq!(forget_outside(&files, &unread(), None), Ok(()), "no home");
    fs::write(&engine, []).expect("a file at their name");
    assert_eq!(
        forget_outside(&files, &told, None),
        Ok(()),
        "a file at their name"
    );
    fs::remove_file(&engine).expect("the file gone");

    let left = engine.join("left");
    private_dirs(left.join("work")).expect("a leftover launch");
    let log = question_log(&home, &left.join("work")).expect("a nameable path");
    fs::create_dir_all(log.join("mcp-logs-kumochi")).expect("its log");
    assert_eq!(forget_outside(&files, &unread(), None), Err(Untrusted::Io));
    assert_eq!(forget_outside(&files, &told, None), Ok(()));
    assert!(!log.exists() && left.exists());
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires a private case-sensitive APFS STORAGE_ADMISSION_FIXTURE_PARENT; run cargo test -p kumochi-brain --lib keep_removes_distinct_case_variants -- --ignored"]
fn keep_removes_distinct_case_variants() {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

    let scratch = Scratch::trusted("erase-distinct-models");
    private_dirs(scratch.dir()).expect("private fixture Support");
    let custody = crate::startup::custody::SessionCustody::bootstrap_at(scratch.dir())
        .expect("fixture custody");
    let lock = custody.lend_fixture().expect("held product");
    let local = lock.data_dir();
    let models = local.join(MODELS_DIR);
    let part = VoicePart::SpeechInput;
    let model = whole_part(&models, part);
    let stray = [
        local.join(MODELS_DIR.to_ascii_uppercase()),
        models.join(part.dir().to_ascii_uppercase()),
        model.join("TOKENS.TXT"),
    ];
    for dir in &stray {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .expect("a separate entry on the case-sensitive fixture");
        let file = dir.join("not-a-model");
        fs::write(&file, b"fixture").expect("stray data");
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).expect("private stray file");
    }
    resume_held_keep(&lock, part);
    for dir in stray {
        assert!(
            matches!(fs::symlink_metadata(dir), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        );
    }
    let files = EraseFiles(&lock);
    assert!(
        crate::runtime::voice::whole_with(&models, part, |dir, names| files
            .model_files(dir, names))
        .expect("read kept files")
    );
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires a private case-insensitive APFS STORAGE_ADMISSION_FIXTURE_PARENT; run cargo test -p kumochi-brain --lib keep_preserves_a_normalized_model_name -- --ignored"]
fn keep_preserves_a_normalized_model_name() {
    let scratch = Scratch::trusted("erase-normalized-model");
    private_dirs(scratch.dir()).expect("private fixture Support");
    let custody = crate::startup::custody::SessionCustody::bootstrap_at(scratch.dir())
        .expect("fixture custody");
    let lock = custody.lend_fixture().expect("held product");
    let models = lock.data_dir().join(MODELS_DIR);
    let part = VoicePart::SpeechInput;
    let dir = whole_part(&models, part);
    let normalized = dir.join("to\u{212a}ens.txt");
    let spare = dir.join("rename.tmp");
    fs::rename(dir.join("tokens.txt"), &spare).expect("move out of the original name");
    fs::rename(spare, normalized).expect("install the normalization variant");
    let whole = || {
        crate::runtime::voice::whole_with(&models, part, |dir, names| {
            EraseFiles(&lock).model_files(dir, names)
        })
        .expect("read model files")
    };
    assert!(whole(), "the volume resolves the canonical name");
    resume_held_keep(&lock, part);
    assert!(whole(), "Keep preserves the model the filesystem resolved");
}

#[cfg(target_os = "macos")]
fn resume_held_keep(lock: &Arc<SessionLock>, part: VoicePart) {
    let local = lock.data_dir();
    let files = EraseFiles(lock);
    files
        .replace_settings(&local.join(CONFIG_FILE), listing(&[part]).as_bytes())
        .expect("private model listing");
    files.mark_len(KEEP_PROVED, 1).expect("fixture erase proof");
    assert_eq!(
        run(
            &Arc::clone(lock).for_erase().expect("exclusive erase loan"),
            &Profile {
                settings: Settings::Local,
                claude: local.to_owned(),
                home: Ok(None),
                keychain: None,
            },
            Models::Keep,
            FakeStore::default(),
            PasteStage::Shared,
            SERVICE,
            || Ok(()),
        ),
        Ok(0),
        "a held model with its listing does not prevent completion"
    );
    assert_eq!(
        owed_profile(lock),
        Ok(None),
        "the completed keep clears its proof"
    );
}

#[test]
#[cfg(target_os = "macos")]
fn a_product_move_mid_sweep_leaves_the_replacement_untouched_and_erase_owed() {
    let scratch = Scratch::trusted("erase-move-mid-sweep");
    private_dirs(scratch.dir()).expect("a private Support fixture");
    let custody = crate::startup::custody::SessionCustody::bootstrap_at(scratch.dir())
        .expect("a real fixture custody lock");
    let profile = custody.lend_fixture().expect("the borrowed product");
    let local = profile.data_dir().to_owned();
    let moved = scratch.dir().join("moved");
    let removed = local.join("erase-first");
    fs::write(&removed, b"erase this").expect("one admitted removal");
    mark_profile(&profile, Models::Remove).expect("record the erase");
    platform::pause_after_check(
        removed.clone(),
        Box::new({
            let local = local.clone();
            let moved = moved.clone();
            move || {
                assert!(!removed.exists(), "the first unlink ran");
                fs::rename(&local, moved).expect("move the product during the pass");
                private_dirs(&local).expect("a private replacement");
                fs::write(local.join("sentinel"), b"replacement").expect("replacement contents");
            }
        }),
    );
    let result = super::run(
        &profile.for_erase().unwrap(),
        &Profile {
            settings: Settings::Local,
            claude: local.clone(),
            home: Ok(None),
            keychain: None,
        },
        Models::Keep,
        FakeStore::default(),
        PasteStage::Shared,
        "erase-move-mid-sweep",
        || Ok(()),
        &mut Finalization::default(),
    );
    assert_eq!(result, Err(left(Category::Other)));
    assert_eq!(names(&local), ["sentinel"]);
    assert_eq!(
        fs::read(local.join("sentinel")).expect("kept"),
        b"replacement"
    );
    assert!(matches!(owed(&moved), Ok(Some(o)) if o.models == Models::Remove));
}

#[test]
#[cfg(target_os = "macos")]
fn the_picture_lock_guards_even_marker_only_retries_and_rejects_replacement() {
    use kumochi_protocol::constants::DATA_DIR;
    use std::os::unix::fs::{MetadataExt as _, symlink};

    let scratch = Scratch::trusted("erase-pictures");
    let support = scratch.dir();
    private_dirs(support).unwrap();
    let custody = crate::startup::custody::SessionCustody::bootstrap_at(support).unwrap();
    let profile = custody.lend_fixture().unwrap();
    EraseFiles(&profile).mark_len(REMOVE_PROVED, 8).unwrap();
    assert!(EraseFiles(&profile).unmark(REMOVE_PROVED).is_err());
    let mut finalization = Finalization(Some((Models::Remove, 7)));
    let anchor = kumochi_storage::admit_support(support).unwrap();
    let share = || anchor.share_pictures(DATA_DIR);
    let first = share().unwrap();
    let held = share().unwrap().try_clone().unwrap();
    assert_eq!(first.metadata().unwrap().mode() & 0o777, 0o600);
    assert!(std::io::Write::write(&mut &first, b"x").is_err());
    drop(first);
    assert!(Arc::clone(&profile).for_erase().is_err());
    drop(held);
    let path = support.join(format!("{DATA_DIR}.pictures.lock"));
    let moved = support.join("moved");
    let attempt = Arc::clone(&profile).for_erase().unwrap();
    assert!(share().is_err());
    fs::rename(&path, &moved).unwrap();
    drop(share().unwrap());
    assert_eq!(
        finalization.resume(&attempt, Models::Keep),
        Some(Err(left(Category::Other)))
    );
    assert_eq!(EraseFiles(&profile).marker_len(REMOVE_PROVED), Ok(Some(8)));
    drop(attempt);
    fs::remove_file(&path).unwrap();
    symlink(&moved, &path).unwrap();
    assert!(share().is_err() && Arc::clone(&profile).for_erase().is_err());
    fs::rename(&moved, &path).unwrap();
    fs::write(&path, b"not empty").unwrap();
    assert!(share().is_err() && Arc::clone(&profile).for_erase().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"not empty");
    fs::write(&path, b"").unwrap();
    let retry = profile.for_erase().unwrap();
    assert_eq!(finalization.resume(&retry, Models::Keep), Some(Ok(7)));
}

#[test]
#[cfg(target_os = "macos")]
fn maintenance_never_completes_with_content_in_its_held_session_lock() {
    use std::os::unix::fs::OpenOptionsExt as _;

    let scratch = Scratch::trusted("erase-session-lock-content");
    private_dirs(scratch.dir()).expect("a private Support fixture");
    let custody = crate::startup::custody::SessionCustody::bootstrap_at(scratch.dir())
        .expect("a real fixture custody lock");
    let profile = custody.lend_fixture().expect("the borrowed product");
    let local = profile.data_dir();
    let lock = local.join(SESSION_LOCK);
    fs::write(&lock, b"unremoved data").expect("the held lock is not empty");
    mark_profile(&profile, Models::Remove).expect("record the erase");
    assert_eq!(
        super::run(
            &Arc::clone(&profile).for_erase().unwrap(),
            &Profile {
                settings: Settings::Local,
                claude: local.to_owned(),
                home: Ok(None),
                keychain: None,
            },
            Models::Keep,
            FakeStore::default(),
            PasteStage::Shared,
            "erase-session-lock-content",
            || Ok(()),
            &mut Finalization::default(),
        ),
        Err(left(Category::Other))
    );
    assert_eq!(
        fs::read(&lock).expect("live lock preserved"),
        b"unremoved data"
    );
    assert!(matches!(owed_profile(&profile), Ok(Some(_))));

    fs::write(&lock, b"").expect("owner clears the held lock");
    let upper = local.join(SESSION_LOCK.to_ascii_uppercase());
    let alias = match fs::File::options()
        .write(true)
        .create_new(true)
        .open(&upper)
    {
        Ok(_) => {
            fs::write(&upper, b"distinct entry").expect("case-sensitive fixture");
            false
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => true,
        Err(error) => panic!("case-variant fixture: {error}"),
    };
    let files = EraseFiles(&profile);
    let rules = Rules {
        proved: true,
        claude: true,
        home: &Ok(None),
        keychain: None,
        empty_claude_lock: false,
        kept: Some(&[]),
        settings: &Settings::Local,
        logs: Logs::Empty,
    };
    let mut pass = Pass::default();
    sweep_local(&files, &rules, &mut pass);
    assert_eq!(pass.remaining, Remaining::default());
    assert_eq!(fs::read(&lock).expect("empty live lock"), b"");
    assert_eq!(upper.is_file(), alias);

    for suffix in [".lock", ".LoCk"] {
        let shell = local.join(format!("{SHELL_LOCK}{suffix}"));
        let shell_lock = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&shell)
            .expect("shell lock");
        shell_lock
            .try_lock()
            .expect("a running shell owns the lock");
        fs::write(&shell, b"unremoved shell data").expect("nonempty shell lock");
        let mut pass = Pass::default();
        sweep_local(&files, &rules, &mut pass);
        assert_eq!(pass.remaining, left(Category::Other), "{suffix}");
        assert_eq!(
            fs::read(&shell).expect("shell lock preserved"),
            b"unremoved shell data"
        );
        drop(shell_lock);
        fs::remove_file(&shell).expect("fixture lock released");
    }
}

#[test]
#[cfg(target_os = "macos")]
fn the_maintenance_sweep_empties_logs_without_invalidating_shell_admission() {
    use kumochi_protocol::constants::DATA_DIR;

    let scratch = Scratch::trusted("erase-held-shell-logs");
    private_dirs(scratch.dir()).expect("a private Support fixture");
    let custody = crate::startup::custody::SessionCustody::bootstrap_at(scratch.dir())
        .expect("a real fixture custody lock");
    let profile = custody.lend_fixture().expect("the borrowed product");
    let local = profile.data_dir();
    let storage = kumochi_storage::open_shell_storage(scratch.dir(), DATA_DIR)
        .expect("first touch's storage");
    let shell_lock = storage
        .open_instance_lock(&format!("{SHELL_LOCK}.lock"))
        .expect("first touch's lock");
    shell_lock.try_lock().expect("the shell holds its lock");
    let logs = local.join(LOGS_DIR);
    fs::write(logs.join("old.log"), b"fixture").expect("an old log");
    let files = EraseFiles(&profile);
    let rules = Rules {
        proved: true,
        claude: true,
        home: &Ok(None),
        keychain: None,
        empty_claude_lock: false,
        kept: Some(&[]),
        settings: &Settings::Local,
        logs: Logs::Empty,
    };
    let mut pass = Pass::default();
    sweep_local(&files, &rules, &mut pass);
    assert_eq!(pass.remaining, Remaining::default());
    shell_lock.check().expect("the next READY still passes");
    assert!(logs.is_dir(), "the admitted directory is still named");
    assert_eq!(names(&logs), Vec::<String>::new(), "no old log survives");
    let name = "erase-racing-shell.2000-01-01.log";
    let shell_log = storage.append_log(name).unwrap();
    let swept = logs.join(name);
    kumochi_storage::pause_after_check(
        name.into(),
        Box::new(move || fs::remove_file(swept).unwrap()),
    );
    assert!(
        shell_log
            .save_panic(kumochi_storage::PanicFile::Shell, b"record")
            .is_err()
    );
    assert_eq!(
        names(&logs),
        Vec::<String>::new(),
        "no staged record survives"
    );
    let fresh_log = shell_lock
        .open_logs()
        .expect("the new brain's log namespace")
        .append_log("brain.2000-01-01.log")
        .expect("a fresh named log");
    assert_eq!(names(&logs), ["brain.2000-01-01.log"]);
    drop(fresh_log);
    fs::rename(local, scratch.dir().join("moved")).expect("move the held product between passes");
    let replacement = kumochi_storage::open_shell_storage(scratch.dir(), DATA_DIR)
        .expect("a distinct private product");
    let _replacement = replacement
        .open_instance_lock(&format!("{SHELL_LOCK}.lock"))
        .expect("replacement shell storage");
    assert!(
        shell_lock.check().is_err(),
        "retaining logs never allows a replacement product"
    );
    let sentinel = local.join("sentinel");
    fs::write(&sentinel, b"replacement").expect("a file in the replacement");
    let mut second = Pass::default();
    sweep_local(&files, &rules, &mut second);
    assert_eq!(second.remaining, only(&[Category::Other]));
    assert_eq!(
        fs::read(sentinel).expect("replacement intact"),
        b"replacement"
    );
}

#[test]
fn a_complete_erase_leaves_only_the_held_locks() {
    let fixture = profile_in_use("erase-complete");
    crate::update::keep_reviews(
        &fixture.local,
        1,
        crate::update::tests::reviews(1, &[]).as_bytes(),
    )
    .expect("the signed review cache");
    for name in ["shell-panic.txt", "brain-panic.txt", "brain-panic.tmp"] {
        fs::write(fixture.local.join(LOGS_DIR).join(name), b"record").expect("panic file");
    }
    let roaming = fixture.roaming();
    let _parent = platform::hold_chain(fixture.scratch.dir()).expect("checked ancestor chain");
    #[cfg_attr(
        not(windows),
        expect(
            unused_variables,
            reason = "only Windows can name a held folder's path"
        )
    )]
    let roaming_custody = platform::owner_only_dir(roaming).expect("the product root is held");
    let shell_lock = format!("{SHELL_LOCK}-7.lock");
    let shell = File::create(fixture.local.join(&shell_lock)).expect("shell lock");
    shell.lock().expect("the shell holds its lock");
    // An unheld lock of the same shape is just a file.
    fs::write(fixture.local.join(format!("{SHELL_LOCK}-8.lock")), b"").expect("stale lock");
    // The shell still writes its log, as it does after a cold launch.
    let log = OpenOptions::new()
        .append(true)
        .open(
            fixture
                .local
                .join(LOGS_DIR)
                .join("kumochi-brain.2026-12-03.log"),
        )
        .expect("held log");
    mark(&fixture.local, Models::Remove).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());

    assert_eq!(
        names(&fixture.local),
        [
            CLAUDE_CODE_LOCK.to_owned(),
            shell_lock,
            SESSION_LOCK.to_owned()
        ]
    );
    #[cfg(windows)]
    assert_eq!(
        kumochi_storage::checked::same_final_path(&roaming_custody, roaming),
        Ok(true),
        "the same held root is still named"
    );
    assert_eq!(
        fs::read_dir(roaming)
            .expect("the held root remains readable")
            .count(),
        0
    );
    assert_eq!(credentials(&fixture.store), 0);
    assert_eq!(owed(&fixture.local), Ok(None), "the markers went last");
    drop((log, shell));
}

#[test]
fn a_one_folder_profile_erases_its_settings_with_everything_else() {
    let fixture = one_folder("erase-one-folder");
    fs::write(fixture.local.join(format!("{CONFIG_FILE}.tmp")), b"x").expect("a cut-short save");
    mark(&fixture.local, Models::Remove).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());

    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
    assert_eq!(credentials(&fixture.store), 0);
    assert_eq!(owed(&fixture.local), Ok(None));
}

#[test]
fn a_one_folder_profile_keeps_only_the_scrubbed_listing_beside_kept_models() {
    let fixture = one_folder("erase-one-folder-keep");
    let models = fixture.local.join(MODELS_DIR);
    let part = VoicePart::SpokenReplies;
    whole_part(&models, part);
    let config = fixture.local.join(CONFIG_FILE);
    fs::write(
        &config,
        "user_name = \"Sentinel\"\n[voice]\ninstalled = [\"spoken-replies\"]\n",
    )
    .expect("settings");
    mark(&fixture.local, Models::Keep).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());

    let mut left = vec![CLAUDE_CODE_LOCK, CONFIG_FILE, MODELS_DIR, SESSION_LOCK];
    left.sort_unstable();
    assert_eq!(names(&fixture.local), left);
    assert_eq!(names(&models), [part.dir()]);
    assert_eq!(
        fs::read_to_string(&config).expect("listing"),
        "[voice]\ninstalled = [\"spoken-replies\"]\n",
        "no name or preference survives"
    );
}

#[test]
#[cfg(windows)]
fn keep_preserves_real_case_insensitive_model_aliases() {
    let fixture = profile_in_use("erase-model-aliases");
    let part = VoicePart::SpeechInput;
    let models = fixture.local.join(MODELS_DIR);
    let dir = whole_part(&models, part);
    let rename = |path: &Path, name: &str| {
        let temporary = path.with_extension("rename");
        let target = path.with_file_name(name);
        fs::rename(path, &temporary).expect("rename through a different spelling");
        fs::rename(temporary, target).expect("install the case variant");
    };
    rename(&dir.join("tokens.txt"), "TOKENS.TXT");
    rename(&dir, &part.dir().to_ascii_uppercase());
    rename(&models, &MODELS_DIR.to_ascii_uppercase());
    fs::write(dir.join("stray.bin"), b"not a model")
        .expect("stray data through canonical spelling");
    fs::write(fixture.roaming().join(CONFIG_FILE), listing(&[part])).expect("settings");
    mark(&fixture.local, Models::Keep).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());
    assert_eq!(owed(&fixture.local), Ok(None));
    assert_eq!(names(&models), [part.dir().to_ascii_uppercase()]);
    assert!(names(&dir).iter().any(|name| name == "TOKENS.TXT"));
    assert!(
        crate::runtime::voice::whole_with(&models, part, |dir, names| {
            EraseFiles(&fixture.lock).model_files(dir, names)
        })
        .expect("read kept files")
    );
    assert!(!dir.join("stray.bin").exists());
}

#[test]
#[cfg(windows)]
fn a_file_held_without_delete_sharing_remains_and_the_erase_stays_owed() {
    let fixture = profile_in_use("erase-locked");
    mark(&fixture.local, Models::Remove).expect("owed");
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(fixture.local.join(STORE_FILE))
        .expect("a reader that shares nothing");

    assert_eq!(erase(&fixture), only(&[Category::History]));

    assert_eq!(
        names(&fixture.local),
        [
            CLAUDE_CODE_LOCK,
            REMOVE_PENDING,
            REMOVE_PROVED,
            STORE_FILE,
            SESSION_LOCK
        ]
    );
    assert_eq!(
        owed(&fixture.local),
        Ok(Some(Owed {
            models: Models::Remove,
            proved: Some(0)
        }))
    );
    drop(held);
    assert_eq!(erase(&fixture), Remaining::default());
    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
}

#[test]
fn a_crash_mid_erase_resumes_at_the_next_start() {
    let fixture = profile_in_use("erase-crash");
    mark(&fixture.local, Models::Remove).expect("owed");
    fixture.store.arm(0, Fault::CrashAfter);

    let crashed = panic::catch_unwind(AssertUnwindSafe(|| erase(&fixture)));

    assert!(
        crashed.is_err(),
        "the fake store ended the process mid-sweep"
    );
    assert_eq!(
        owed(&fixture.local),
        Ok(Some(Owed {
            models: Models::Remove,
            proved: None
        }))
    );
    assert!(
        fixture.local.join(AUTHORITY_FILE).exists(),
        "its record outlives the crash"
    );
    assert_eq!(erase(&fixture), Remaining::default());
    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
    assert_eq!(credentials(&fixture.store), 0);
}

#[test]
fn a_crash_after_the_proof_finishes_without_judging_other_names() {
    let fixture = profile_in_use("erase-proved");
    mark(&fixture.local, Models::Remove).expect("owed");
    // The proof was made, counting two other profiles' names, and the authority deleted; then
    // the process ended. The profile's own name is still listed, as one brought back would be.
    platform::mark_len(&fixture.local.join(REMOVE_PROVED), 3).expect("proof");
    platform::remove_tree(&fixture.local.join(AUTHORITY_FILE)).expect("authority gone");
    let before = fixture.store.names();

    assert_eq!(
        run(
            &fixture.lock,
            &fixture.profile,
            Models::Keep,
            fixture.store.clone(),
            PasteStage::Shared,
            SERVICE,
            || Ok(())
        ),
        Ok(2),
        "the proof's own count, never one taken after it"
    );

    assert_eq!(
        fixture.store.names(),
        before,
        "a proved erase never asks the store again"
    );
    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
}

#[test]
fn an_empty_proof_from_a_stop_before_its_length_proves_nothing() {
    let fixture = profile_in_use("erase-empty-proof");
    mark(&fixture.local, Models::Remove).expect("owed");
    let theirs =
        kumochi_protocol::constants::generation_target(SERVICE, "github", &"ab".repeat(16), 0);
    fixture
        .store
        .set(
            &theirs,
            &kumochi_protocol::Secret::new(zeroize::Zeroizing::new(vec![1])),
        )
        .expect("a name another profile wrote");
    platform::mark(&fixture.local.join(REMOVE_PROVED)).expect("a proof stopped before its length");
    assert_eq!(
        owed(&fixture.local),
        Ok(Some(Owed {
            models: Models::Remove,
            proved: None
        }))
    );

    assert_eq!(
        run(
            &fixture.lock,
            &fixture.profile,
            Models::Keep,
            fixture.store.clone(),
            PasteStage::Shared,
            SERVICE,
            || Ok(())
        ),
        Ok(1),
        "the erase verified again and counted"
    );
    assert_eq!(fixture.store.names(), [theirs]);
}

#[test]
#[cfg(windows)]
fn a_proof_keeps_its_count_when_the_erase_resumes() {
    let fixture = profile_in_use("erase-resumed");
    mark(&fixture.local, Models::Remove).expect("owed");
    let mine = fixture.store.names();
    let theirs =
        kumochi_protocol::constants::generation_target(SERVICE, "github", &"ef".repeat(16), 0);
    let bytes = || kumochi_protocol::Secret::new(zeroize::Zeroizing::new(vec![1]));
    fixture
        .store
        .set(&theirs, &bytes())
        .expect("a name another profile wrote");
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(fixture.local.join(STORE_FILE))
        .expect("a reader that shares nothing");
    let resumed = || {
        run(
            &fixture.lock,
            &fixture.profile,
            Models::Keep,
            fixture.store.clone(),
            PasteStage::Shared,
            SERVICE,
            || Ok(()),
        )
    };

    assert_eq!(resumed(), Err(only(&[Category::History])));
    assert_eq!(
        owed(&fixture.local),
        Ok(Some(Owed {
            models: Models::Remove,
            proved: Some(1)
        }))
    );
    drop(held);
    for name in &mine {
        fixture.store.set(name, &bytes()).expect("brought back");
    }
    assert_eq!(
        resumed(),
        Ok(1),
        "a name brought back after the proof isn't counted as another profile's"
    );
}

#[test]
fn credentials_that_wont_go_keep_their_authority() {
    let fixture = profile_in_use("erase-sticky");
    mark(&fixture.local, Models::Remove).expect("owed");
    fixture.store.0.lock().expect("fake lock").refuse_deletes = true;

    assert_eq!(erase(&fixture), only(&[Category::Connections]));

    assert!(names(&fixture.local).contains(&AUTHORITY_FILE.to_owned()));
    assert_eq!(credentials(&fixture.store), 1);
    fixture.store.0.lock().expect("fake lock").refuse_deletes = false;
    assert_eq!(erase(&fixture), Remaining::default());
    assert_eq!(credentials(&fixture.store), 0);
}

#[test]
fn a_complete_erase_counts_another_profiles_credential_and_leaves_it() {
    let fixture = profile_in_use("erase-others");
    mark(&fixture.local, Models::Remove).expect("owed");
    let theirs =
        kumochi_protocol::constants::generation_target(SERVICE, "chatgpt", &"cd".repeat(16), 0);
    fixture
        .store
        .set(
            &theirs,
            &kumochi_protocol::Secret::new(zeroize::Zeroizing::new(vec![1])),
        )
        .expect("a name another profile wrote");

    assert_eq!(
        run(
            &fixture.lock,
            &fixture.profile,
            Models::Keep,
            fixture.store.clone(),
            PasteStage::Shared,
            SERVICE,
            || Ok(())
        ),
        Ok(1)
    );
    assert_eq!(fixture.store.names(), [theirs], "it's never touched");
    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
}

#[test]
fn an_unprovable_credential_keeps_the_erase_owed_even_with_no_authority_file() {
    let fixture = profile_in_use("erase-unprovable");
    mark(&fixture.local, Models::Remove).expect("owed");
    platform::remove_tree(&fixture.local.join(AUTHORITY_FILE)).expect("authority gone");
    fixture
        .store
        .set(
            &kumochi_protocol::constants::generation_target(SERVICE, "host", &"ab".repeat(16), 0),
            &kumochi_protocol::Secret::new(zeroize::Zeroizing::new(vec![1])),
        )
        .expect("an unstamped name nobody can place");

    assert_eq!(erase(&fixture), only(&[Category::Connections]));
    assert_eq!(
        owed(&fixture.local),
        Ok(Some(Owed {
            models: Models::Remove,
            proved: None
        }))
    );
}

#[test]
fn a_container_that_stays_keeps_the_erase_owed() {
    let fixture = profile_in_use("erase-container");
    mark(&fixture.local, Models::Remove).expect("owed");

    let remaining = run(
        &fixture.lock,
        &fixture.profile,
        Models::Keep,
        fixture.store.clone(),
        PasteStage::Shared,
        SERVICE,
        || Err(std::io::Error::other("refused")),
    );

    assert_eq!(remaining, Err(only(&[Category::Logs])));
    assert!(owed(&fixture.local).is_ok_and(|owed| owed.is_some()));
}

#[test]
fn keeping_models_with_no_settings_file_lists_nothing_and_finishes() {
    let fixture = profile_in_use("erase-keep-none");
    whole_part(&fixture.local.join(MODELS_DIR), VoicePart::SpokenReplies);
    fs::remove_file(fixture.roaming().join(CONFIG_FILE)).expect("no settings");
    mark(&fixture.local, Models::Keep).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());
    assert_eq!(
        names(&fixture.local),
        [CLAUDE_CODE_LOCK, SESSION_LOCK],
        "nothing listed, nothing kept"
    );
}

/// A roaming folder that was never made, or whose parent is gone, has no settings to erase: the
/// erase finishes and makes neither, where a held root is emptied in place.
#[test]
fn a_roaming_folder_that_isnt_there_has_no_settings_and_makes_none() {
    for (name, parent_gone) in [
        ("erase-roaming-never", false),
        ("erase-roaming-parent-gone", true),
    ] {
        let mut fixture = profile_in_use(name);
        fs::remove_dir_all(fixture.roaming()).expect("no roaming folder");
        if parent_gone {
            fixture.profile.settings =
                Settings::Apart(fixture.scratch.dir().join("gone").join("roaming"));
        }
        mark(&fixture.local, Models::Remove).expect("owed");
        assert_eq!(erase(&fixture), Remaining::default(), "{name}");
        assert!(
            !fixture.roaming().exists(),
            "{name}: the erase makes no settings folder"
        );
        assert_eq!(
            fixture.roaming().parent().expect("a parent").exists(),
            !parent_gone,
            "{name}: nor the folder above it"
        );
    }
}

#[test]
#[cfg(windows)]
fn a_mixed_case_marker_survives_an_incomplete_erase() {
    let fixture = profile_in_use("erase-case");
    let marker = REMOVE_PENDING.to_ascii_uppercase();
    platform::mark(&fixture.local.join(&marker)).expect("owed");
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(fixture.local.join(STORE_FILE))
        .expect("a reader that shares nothing");

    assert!(erase(&fixture).contains(Category::History));

    assert!(
        names(&fixture.local).contains(&marker),
        "the owed erase stays owed"
    );
    drop(held);
}

#[test]
fn a_file_named_logs_or_models_goes_as_a_file() {
    let fixture = profile_in_use("erase-named-files");
    fs::remove_dir_all(fixture.local.join(LOGS_DIR)).expect("the fixture's logs folder");
    for name in [LOGS_DIR, MODELS_DIR] {
        fs::write(fixture.local.join(name), b"not a folder").expect("planted file");
    }
    mark(&fixture.local, Models::Remove).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());
    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
}

#[test]
fn kept_models_keep_their_files_and_their_listing_alone() {
    let fixture = profile_in_use("erase-keep");
    let models = fixture.local.join(MODELS_DIR);
    let part = VoicePart::SpokenReplies;
    let dir = whole_part(&models, part);
    fs::write(dir.join("left.part"), b"partial").expect("partial download");
    // Each kind where the other is expected: a folder in a kept part, a file beside the parts.
    private_dirs(dir.join("unpacked")).expect("leftover folder");
    fs::write(dir.join("unpacked").join("a.dll"), b"library").expect("leftover file");
    fs::write(models.join("orphan.bin"), b"orphan").expect("stray model file");
    // Listed but incomplete, and whole but never listed: neither is kept.
    private_dirs(models.join(VoicePart::SpeechInput.dir())).expect("incomplete part");
    whole_part(&models, VoicePart::SpokenRepliesGpu);
    let roaming = fixture.roaming();
    let _parent = platform::hold_chain(fixture.scratch.dir()).expect("checked ancestor chain");
    #[cfg_attr(
        not(windows),
        expect(
            unused_variables,
            reason = "only Windows can name a held folder's path"
        )
    )]
    let roaming_custody = platform::owner_only_dir(roaming).expect("the product root is held");
    fs::write(
        roaming.join(CONFIG_FILE),
        "user_name = \"Sentinel\"\n[voice]\ninstalled = [\"spoken-replies\", \"speech-input\"]\ntalk_back = true\n",
    )
    .expect("settings");
    mark(&fixture.local, Models::Keep).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());

    assert_eq!(
        names(&fixture.local),
        [CLAUDE_CODE_LOCK, MODELS_DIR, SESSION_LOCK]
    );
    assert_eq!(names(&models), [part.dir()]);
    let mut manifest: Vec<String> = part
        .files()
        .map(|file| file.name.to_owned())
        .chain(part.natives().iter().map(|file| file.name.to_owned()))
        .collect();
    manifest.sort();
    assert_eq!(names(&dir), manifest);
    #[cfg(windows)]
    assert_eq!(
        kumochi_storage::checked::same_final_path(&roaming_custody, roaming),
        Ok(true),
        "the same held root still contains the listing"
    );
    assert_eq!(names(roaming), [CONFIG_FILE]);
    assert_eq!(
        fs::read_to_string(roaming.join(CONFIG_FILE)).expect("listing"),
        "[voice]\ninstalled = [\"spoken-replies\"]\n",
        "no name, preference or unlisted part survives"
    );
}

#[test]
#[cfg(windows)]
fn a_kept_listing_outlives_a_settings_folder_that_wont_empty() {
    let fixture = profile_in_use("erase-keep-retry");
    let models = fixture.local.join(MODELS_DIR);
    let part = VoicePart::SpokenReplies;
    whole_part(&models, part);
    let roaming = fixture.roaming();
    fs::write(
        roaming.join(CONFIG_FILE),
        "user_name = \"Sentinel\"\n[voice]\ninstalled = [\"spoken-replies\"]\n",
    )
    .expect("settings");
    fs::write(roaming.join("held.tmp"), b"x").expect("sibling");
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(roaming.join("held.tmp"))
        .expect("a reader that shares nothing");
    mark(&fixture.local, Models::Keep).expect("owed");

    assert_eq!(erase(&fixture), only(&[Category::Settings]));
    drop(held);
    assert_eq!(
        erase(&fixture),
        Remaining::default(),
        "the retry still knows the listing"
    );

    assert_eq!(names(&models), [part.dir()]);
    assert_eq!(names(roaming), [CONFIG_FILE]);
}

#[test]
fn settings_with_a_second_name_are_never_believed_or_followed() {
    let fixture = profile_in_use("erase-linked-settings");
    let models = fixture.local.join(MODELS_DIR);
    whole_part(&models, VoicePart::SpokenReplies);
    let outside = fixture.scratch.dir().join("outside.toml");
    let text = "[voice]\ninstalled = [\"spoken-replies\"]\n";
    fs::write(&outside, text).expect("a file outside the profile");
    let config = fixture.roaming().join(CONFIG_FILE);
    fs::remove_file(&config).expect("old settings");
    fs::hard_link(&outside, &config).expect("a second name");
    mark(&fixture.local, Models::Keep).expect("owed");

    let remaining = erase(&fixture);

    assert_eq!(remaining, only(&[Category::Models, Category::Settings]));
    assert_eq!(
        names(&models),
        [VoicePart::SpokenReplies.dir()],
        "unsure, so kept"
    );
    assert_eq!(fs::read_to_string(&outside).expect("outside"), text);
    assert!(owed(&fixture.local).is_ok_and(|owed| owed.is_some()));
}

#[test]
fn a_roaming_folder_inside_the_local_one_is_refused_before_anything_goes() {
    let mut fixture = profile_in_use("erase-overlap");
    fixture.profile.settings = Settings::Apart(fixture.local.join("ROAMING"));
    private_dirs(fixture.roaming()).expect("nested roaming");
    mark(&fixture.local, Models::Remove).expect("owed");
    let before = names(&fixture.local);

    assert_eq!(erase(&fixture), only(&[Category::Other]));
    assert_eq!(names(&fixture.local), before);
    assert_eq!(credentials(&fixture.store), 1);
}

const UNREADABLE: &[u8] = b"[voice\ninstalled = ";

/// What the live request checks before it records keeping the models: with no models folder
/// there's nothing to keep, whatever the settings hold; with one, settings that don't parse can't
/// say what to keep, and settings that list a whole part keep exactly it.
#[test]
fn models_can_be_kept_only_while_the_settings_say_which() {
    let fixture = profile_in_use("erase-can-keep");
    let (local, roaming) = (&fixture.local, fixture.roaming());
    let files = EraseFiles(&fixture.lock);
    let config = roaming.join(CONFIG_FILE);
    fs::write(&config, UNREADABLE).expect("settings");
    assert_eq!(
        kept_parts(&files, roaming),
        Some(Vec::new()),
        "no models folder"
    );
    assert!(can_keep_models(&fixture.lock, roaming));

    let part = VoicePart::SpokenReplies;
    whole_part(&local.join(MODELS_DIR), part);
    assert!(
        !can_keep_models(&fixture.lock, roaming),
        "settings that don't parse"
    );

    let listed = format!("[voice]\ninstalled = [\"{}\"]\n", part.dir());
    fs::write(&config, listed).expect("settings that list the part");
    assert_eq!(kept_parts(&files, roaming), Some(vec![part]));
    assert!(can_keep_models(&fixture.lock, roaming));
}

/// With no models folder, an erase recorded as keeping the models finishes over settings that
/// don't parse: there's nothing to keep, so they're never read.
#[test]
fn keeping_no_models_finishes_over_unreadable_settings() {
    let fixture = profile_in_use("erase-keep-nothing-unreadable");
    fs::write(fixture.roaming().join(CONFIG_FILE), UNREADABLE).expect("settings");
    mark(&fixture.local, Models::Keep).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());
    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
    assert_eq!(names(fixture.roaming()), Vec::<String>::new());
    assert_eq!(owed(&fixture.local), Ok(None));
}

/// An erase already recorded as keeping the models, over settings that don't parse, leaves the
/// models and the settings untouched and stays owed; a Try again that removes the models changes
/// the record and finishes.
#[test]
fn a_recorded_keep_over_unreadable_settings_finishes_once_try_again_removes_the_models() {
    let fixture = profile_in_use("erase-unreadable-keep");
    whole_part(&fixture.local.join(MODELS_DIR), VoicePart::SpokenReplies);
    let config = fixture.roaming().join(CONFIG_FILE);
    fs::write(&config, UNREADABLE).expect("settings");
    mark(&fixture.local, Models::Keep).expect("owed");

    assert_eq!(
        erase(&fixture),
        only(&[Category::Settings, Category::Models])
    );
    assert_eq!(fs::read(&config).expect("the settings stay"), UNREADABLE);
    assert!(fixture.local.join(MODELS_DIR).exists(), "the models stay");
    assert_eq!(
        owed(&fixture.local),
        Ok(Some(Owed {
            models: Models::Keep,
            proved: Some(0)
        })),
        "still owed, with the credentials' proof"
    );

    let retried = run(
        &fixture.lock,
        &fixture.profile,
        Models::Remove,
        fixture.store.clone(),
        PasteStage::Shared,
        SERVICE,
        || Ok(()),
    );

    assert_eq!(retried, Ok(0));
    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
    assert_eq!(names(fixture.roaming()), Vec::<String>::new());
    assert_eq!(owed(&fixture.local), Ok(None));
}

/// A Try again that removes the models but can't change the record leaves the erase as it was,
/// with the models still reported left, so the shell goes on offering the choice.
#[test]
#[cfg(windows)]
fn a_failed_choice_of_removal_still_reports_the_models_left() {
    let fixture = profile_in_use("erase-choice-failed");
    whole_part(&fixture.local.join(MODELS_DIR), VoicePart::SpokenReplies);
    fs::write(fixture.roaming().join(CONFIG_FILE), UNREADABLE).expect("settings");
    mark(&fixture.local, Models::Keep).expect("owed");
    assert_eq!(
        erase(&fixture),
        only(&[Category::Settings, Category::Models])
    );

    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(fixture.local.join(KEEP_PROVED))
        .expect("a marker that can't be renamed");
    let retried = run(
        &fixture.lock,
        &fixture.profile,
        Models::Remove,
        fixture.store.clone(),
        PasteStage::Shared,
        SERVICE,
        || Ok(()),
    );
    drop(held);

    assert_eq!(retried, Err(only(&[Category::Other, Category::Models])));
    assert_eq!(
        owed(&fixture.local),
        Ok(Some(Owed {
            models: Models::Keep,
            proved: Some(0)
        })),
        "still owed as kept"
    );
}

/// Choosing removal renames one marker: a proof keeps its count, its pending marker goes, and a
/// recorded removal is never turned back into keeping.
#[test]
fn choosing_removal_leaves_one_choice_with_the_proof_s_count() {
    let fixture = profile_in_use("erase-choose-removal");
    mark(&fixture.local, Models::Keep).expect("owed");
    platform::mark_len(&fixture.local.join(KEEP_PROVED), 3).expect("a proof that found two");

    choose_removal(&EraseFiles(&fixture.lock)).expect("chosen");
    choose_removal(&EraseFiles(&fixture.lock)).expect("already chosen");

    assert_eq!(
        owed(&fixture.local),
        Ok(Some(Owed {
            models: Models::Remove,
            proved: Some(2)
        }))
    );
    let markers: Vec<String> = names(&fixture.local)
        .into_iter()
        .filter(|name| name.starts_with("erase-"))
        .collect();
    assert_eq!(markers, [REMOVE_PROVED]);
}

#[test]
#[cfg(windows)]
fn a_legacy_remote_marker_is_removed_even_when_history_still_owes_a_retry() {
    let fixture = profile_in_use("erase-legacy-remote-marker");
    mark(&fixture.local, Models::Remove).expect("owed");
    let legacy = fixture.local.join("erase-remote.confirmed");
    fs::write(&legacy, []).expect("an earlier build's confirmation");
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(fixture.local.join(STORE_FILE))
        .expect("a reader that shares nothing");

    assert!(erase(&fixture).contains(Category::History));
    assert!(!legacy.exists(), "the old marker is ordinary profile data");
    assert!(matches!(owed(&fixture.local), Ok(Some(owed)) if owed.models == Models::Remove));

    drop(held);
    assert_eq!(erase(&fixture), Remaining::default());
    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
}

#[test]
fn a_marker_for_both_choices_is_refused_not_ignored() {
    let fixture = profile_in_use("erase-both");
    mark(&fixture.local, Models::Keep).expect("keep");
    mark(&fixture.local, Models::Remove).expect("remove");
    assert_eq!(owed(&fixture.local), Err(Untrusted::Unsafe));
    fs::remove_file(fixture.local.join(KEEP_PENDING)).expect("one choice left");
    fs::create_dir(fixture.local.join(KEEP_PENDING)).expect("a folder at its name");
    assert!(owed(&fixture.local).is_err(), "a folder isn't a marker");
}

#[test]
fn claude_codes_lock_file_stays_released_and_unreported() {
    let fixture = profile_in_use("erase-claude-lock");
    let lock = fixture.local.join(CLAUDE_CODE_LOCK);
    fs::write(&lock, b"").expect("a lane's lock file");
    mark(&fixture.local, Models::Remove).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());

    assert_eq!(names(&fixture.local), [CLAUDE_CODE_LOCK, SESSION_LOCK]);
    drop(SessionLock::try_acquire(&lock).expect("released"));
}

#[test]
#[cfg(target_os = "macos")]
fn erase_waits_until_the_last_copy_of_the_lane_lock_is_closed() {
    let fixture = one_folder("erase-claude-inherited");
    let path = fixture.local.join(CLAUDE_CODE_LOCK);
    let lane = platform::claude::lock(&path).unwrap();
    let inherited = lane.try_clone().unwrap();
    drop(lane);
    mark(&fixture.local, Models::Remove).unwrap();

    assert!(platform::claude::lock(&path).is_none());
    assert_eq!(erase(&fixture), only(&[Category::ClaudeSignIn]));
    assert!(fixture.local.join(CLAUDE_CODE_DIR).exists());

    drop(inherited);
    assert_eq!(erase(&fixture), Remaining::default());
    assert!(!fixture.local.join(CLAUDE_CODE_DIR).exists());
}

#[test]
fn claude_codes_lock_is_released_while_a_duplicate_handle_lives() {
    let fixture = profile_in_use("erase-claude-lock-dup");
    let files = EraseFiles(&fixture.lock);
    let path = fixture.local.join(CLAUDE_CODE_LOCK);
    let held = ClaudeLock::take(&files, &path).expect("taken");
    let inherited = held
        .0
        .0
        .try_clone()
        .expect("a handle another process could inherit");
    assert!(
        ClaudeLock::take(&files, &path).is_none(),
        "held while the lock lives"
    );

    drop(held);

    drop(ClaudeLock::take(&files, &path).expect("released although the duplicate is open"));
    drop(inherited);
}

#[test]
fn a_claude_lock_with_something_in_it_is_claudes_data() {
    let fixture = profile_in_use("erase-claude-lock-data");
    let lock = fixture.local.join(CLAUDE_CODE_LOCK);
    fs::write(&lock, b"x").expect("a lock file with data");
    mark(&fixture.local, Models::Remove).expect("owed");

    #[cfg(windows)]
    {
        assert_eq!(erase(&fixture), only(&[Category::ClaudeSignIn]));
        assert_eq!(fs::read(&lock).expect("still there"), b"x");
    }
    // A held file still loses its name on the Mac, so the data goes with the rest.
    #[cfg(not(windows))]
    {
        assert_eq!(erase(&fixture), Remaining::default());
        assert!(!lock.exists());
    }
}

/// An earlier build's sign-in record still goes with Claude Code's data.
#[test]
fn claude_codes_sign_in_marker_is_claudes_data() {
    let fixture = profile_in_use("erase-claude-sign-in-marker");
    let marker = fixture.local.join("claude-code.sign-in");
    fs::write(&marker, b"").expect("the marker");
    let lane =
        SessionLock::try_acquire(&fixture.local.join(CLAUDE_CODE_LOCK)).expect("a live lane");
    mark(&fixture.local, Models::Remove).expect("owed");

    assert_eq!(erase(&fixture), only(&[Category::ClaudeSignIn]));
    assert!(marker.exists(), "kept with Claude Code's sign-in");
    drop(lane);
    assert_eq!(erase(&fixture), Remaining::default());
    assert!(!marker.exists());
}

#[test]
#[cfg(windows)]
fn with_no_lock_file_the_erase_makes_one_and_holds_it_while_claudes_folder_goes() {
    let fixture = profile_in_use("erase-claude-lock-made");
    let lock = fixture.local.join(CLAUDE_CODE_LOCK);
    let (taken, attempts) = std::sync::mpsc::channel();
    let probe = lock.clone();
    platform::pause_after_check(
        fixture.local.join(CLAUDE_CODE_DIR),
        Box::new(move || {
            let attempt = SessionLock::try_acquire(&probe).map(drop);
            taken.send(attempt.is_ok()).expect("the test waits");
        }),
    );
    mark(&fixture.local, Models::Remove).expect("owed");

    assert_eq!(erase(&fixture), Remaining::default());

    assert_eq!(attempts.try_recv(), Ok(false), "nothing else could take it");
    assert_eq!(fs::read(&lock).expect("made"), b"");
}

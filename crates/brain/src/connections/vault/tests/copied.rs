use super::*;
use crate::connections::account::{Done, Job, Worker};
use crate::connections::anthropic::KeyOp;
use crate::connections::clock::FixedClock;
use kumochi_protocol::constants::anthropic_staging_target;

const KEY: &[u8] = b"sk-ant-api03-test-key-kept-by-the-source";
const REPLACEMENT: &[u8] = b"sk-ant-api03-test-key-written-by-the-copy";

pub(super) fn ordinary(
    store: &FakeStore,
    service: &str,
    path: &Path,
) -> Result<Vault<FakeStore>, VaultError> {
    let lock = Arc::new(SessionLock::try_acquire(path)?);
    Vault::with_lock(
        store.clone(),
        crate::platform::credential::PasteStage::Shared,
        service,
        lock,
        authority::Missing::Refuse,
    )
}

fn key(vault: &mut Vault<FakeStore>) -> Option<Vec<u8>> {
    vault
        .anthropic(KeyOp::Load)
        .1
        .unwrap()
        .map(|key| key.expose().as_str().as_bytes().to_vec())
}

fn parent_bound(
    store: &FakeStore,
    service: &str,
    path: &Path,
    custody: u8,
) -> Option<Vault<FakeStore>> {
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let lock = dir.canonicalize().unwrap().join(SESSION_LOCK);
    let lock = Arc::new(SessionLock::try_acquire(&lock).unwrap());
    Authority::open_parent_bound_fixture(&lock, authority::Missing::Create, custody)
        .unwrap()
        .map(|authority| {
            Vault::with_authority(store.clone(), PasteStage::Shared, service, lock, authority)
        })
}

#[test]
fn parent_bound_copied_v5_never_reads_or_sweeps_the_source_credentials() {
    let (_source, path, service, store) = setup("bound-v5");
    let mut source = open(&store, &service, &path);
    source.save_anthropic_key(KEY).unwrap();
    let revision = source.anthropic_revision();
    let _pending = source.authority.begin_paste(revision, 16).unwrap();
    drop(source);
    let (_copy, copy) = fork_dir(&path, "bound-v5-copy");
    raw(&copy)
        .execute(
            "UPDATE generations SET custody = ?1 WHERE state = 'pending'",
            [[2_u8; 32]],
        )
        .unwrap();
    let before = store.activity();
    let mut copied = parent_bound(&store, &service, &copy, 2);
    let inherited = copied.as_mut().and_then(key);
    assert_eq!(store.activity(), before, "no reads, listings or mutations");
    assert!(inherited.is_none());
    assert!(copied.is_none(), "only history is admitted");
    assert_eq!(
        key(&mut open(&store, &service, &path)).as_deref(),
        Some(KEY)
    );
}

#[test]
fn parent_bound_copied_v6_quarantines_the_key_and_reseeds_the_host_once() {
    let (_source, path, service, store) = setup("bound-v6");
    let mut source = parent_bound(&store, &service, &path, 1).unwrap();
    source.save_anthropic_key(KEY).unwrap();
    let original = source.host_id().unwrap();
    drop(source);
    let (_copy, copy) = fork_dir(&path, "bound-v6-copy");
    let before = store.activity();
    let mut copied = parent_bound(&store, &service, &copy, 2).unwrap();
    let replacement = copied.host_id().unwrap();
    assert!(
        replacement.expose() != original.expose(),
        "the copy gets a new host"
    );
    assert_eq!(key(&mut copied), None);
    drop(copied);
    let (lifetime, state): (i64, String) = raw(&copy)
        .query_row(
            "SELECT lifetime, state FROM control, generations",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((lifetime, state.as_str()), (2, "quarantined"));
    let mut reopened = parent_bound(&store, &service, &copy, 2).unwrap();
    assert!(
        reopened.host_id().unwrap().expose() == replacement.expose(),
        "the copy keeps its new host"
    );
    assert_eq!(store.activity(), before);
    let mut source = parent_bound(&store, &service, &path, 1).unwrap();
    assert_eq!(key(&mut source).as_deref(), Some(KEY));
}

#[test]
fn copied_v5_disconnect_leaves_the_source_key() {
    let (_source, path, service, store) = setup("copied-v5-disconnect");
    open(&store, &service, &path)
        .save_anthropic_key(KEY)
        .unwrap();
    let (_copy, copy) = fork_dir(&path, "copy-disconnect");
    let mut copied = ordinary(&store, &service, &copy).unwrap();
    assert_eq!(
        key(&mut copied).as_deref(),
        Some(KEY),
        "old keys stay readable"
    );
    let revision = copied.anthropic_revision();
    assert_eq!(
        copied
            .anthropic(KeyOp::Remove(revision))
            .1
            .unwrap()
            .map(|_| ()),
        None
    );
    assert_eq!(key(&mut copied), None);
    assert_eq!(
        key(&mut ordinary(&store, &service, &path).unwrap()).as_deref(),
        Some(KEY)
    );
}

#[test]
fn copied_v5_key_replacement_leaves_both_keys_readable() {
    let (_source, path, service, store) = setup("copied-v5-key-replace");
    open(&store, &service, &path)
        .save_anthropic_key(KEY)
        .unwrap();
    let (_copy, copy) = fork_dir(&path, "copy-key-replace");
    let mut copied = ordinary(&store, &service, &copy).unwrap();
    copied.save_anthropic_key(REPLACEMENT).unwrap();
    assert_eq!(key(&mut copied).as_deref(), Some(REPLACEMENT));
    assert_eq!(
        key(&mut ordinary(&store, &service, &path).unwrap()).as_deref(),
        Some(KEY)
    );
}

#[test]
fn copied_v5_startup_sweep_leaves_inherited_names() {
    let (_source, path, service, store) = setup("copied-v5-sweep");
    open(&store, &service, &path)
        .save_anthropic_key(KEY)
        .unwrap();
    let (_copy, copy) = fork_dir(&path, "copy-sweep");
    raw(&copy)
        .execute(
            "UPDATE generations SET state = 'removed' WHERE kind = 'anthropic'",
            [],
        )
        .unwrap();
    let fixed = anthropic_staging_target(&service);
    store
        .set(&fixed, &Secret::new(Zeroizing::new(vec![1])))
        .unwrap();
    let before = store.names();
    let mut copied = ordinary(&store, &service, &copy).unwrap();
    assert_eq!(key(&mut copied), None);
    assert_eq!(
        store.names(),
        before,
        "startup doesn't delete either class of inherited names"
    );
    assert_eq!(
        key(&mut ordinary(&store, &service, &path).unwrap()).as_deref(),
        Some(KEY)
    );
}

fn copied_account(
    name: &str,
) -> (
    Scratch,
    PathBuf,
    String,
    FakeStore,
    Secret<Account>,
    Scratch,
    Worker<FakeStore>,
) {
    let (source, path, service, store) = setup(name);
    let original = account("a");
    assert!(matches!(
        open(&store, &service, &path).save_account(&original),
        SaveResult::Committed
    ));
    let (copy_dir, copy_path) = fork_dir(&path, "copy-account");
    let (open_service, open_store) = (service.clone(), store.clone());
    let mut worker = Worker::new(
        Box::new(move || ordinary(&open_store, &open_service, &copy_path)),
        Arc::new(FixedClock(100)),
    );
    assert!(matches!(
        worker.run(Job::Load { patient: false }),
        Done::Loaded(Ok(_))
    ));
    (source, path, service, store, original, copy_dir, worker)
}

#[test]
fn copied_v5_signing_in_again_keeps_the_original_account_and_never_lists_its_token() {
    let (_source, path, service, store, original, _copy, mut copy) =
        copied_account("copied-v5-sign-in");
    let Done::Committed {
        result: SaveResult::Committed,
        listed,
        ..
    } = copy.run(Job::Commit(account("b")))
    else {
        panic!("the new account commits");
    };
    assert!(
        listed.is_none(),
        "the source token is not a revocation candidate"
    );
    let Done::Loaded(Ok(snapshot)) = copy.run(Job::Load { patient: false }) else {
        panic!("the copy reopens");
    };
    assert_eq!(
        &*snapshot
            .account
            .unwrap()
            .account
            .unwrap()
            .unwrap()
            .expose()
            .client_id,
        "client-b"
    );
    let kept = ordinary(&store, &service, &path)
        .unwrap()
        .load_account()
        .unwrap()
        .unwrap();
    assert_eq!(kept.expose().client_id, original.expose().client_id);
}

#[test]
fn copied_v5_chatgpt_sign_out_is_local_and_unconfirmed() {
    let (_source, path, service, store, original, _copy, mut copy) =
        copied_account("copied-v5-sign-out");
    assert!(matches!(
        copy.run(Job::Marker(MarkerUpdate::Promote(Disposition::Keep))),
        Done::Marked(Ok(()))
    ));
    let Done::Prepared(Ok(entries)) = copy.run(Job::Prepare) else {
        panic!("the local sign-out prepares");
    };
    assert_eq!(
        entries.len(),
        0,
        "the source token isn't offered to revocation"
    );
    assert!(matches!(
        copy.run(Job::Checkpoint(Vec::new())),
        Done::Checkpointed(Ok(true))
    ));
    assert!(matches!(copy.run(Job::Finish), Done::SignedOut(Ok(()))));
    let kept = ordinary(&store, &service, &path)
        .unwrap()
        .load_account()
        .unwrap()
        .unwrap();
    assert_eq!(kept.expose().client_id, original.expose().client_id);
    assert!(kept.expose().tokens.is_some());
}

#[test]
fn copied_v5_sweep_frees_the_local_backlog_without_revoking_or_deleting_the_source_list() {
    let (_source, path, service, store) = setup("copied-v5-backlog");
    let mut source = open(&store, &service, &path);
    let entries: Vec<_> = ["a", "b", "c", "d"]
        .iter()
        .map(|label| list(label).expose().entries[0].clone())
        .collect();
    assert!(matches!(
        source.save_revocations(&Secret::new(RevocationList {
            entries: entries.clone()
        })),
        SaveResult::Committed
    ));
    drop(source);
    let (_copy, copy) = fork_dir(&path, "copy-backlog");
    let names = store.names();
    let (open_service, open_store, open_copy) = (service.clone(), store.clone(), copy.clone());
    let mut worker = Worker::new(
        Box::new(move || ordinary(&open_store, &open_service, &open_copy)),
        Arc::new(FixedClock(100)),
    );
    let Done::Loaded(Ok(snapshot)) = worker.run(Job::Load { patient: false }) else {
        panic!("the copy starts");
    };
    assert_eq!(snapshot.revocable.unwrap().len(), 0);
    drop(worker);
    let copy = ordinary(&store, &service, &copy).unwrap();
    assert!(copy.load_revocations().unwrap().is_none());
    let marker = copy.marker().unwrap();
    assert!(!marker.sweep);
    assert!(marker.outcome_unknown);
    assert!(names.iter().all(|name| store.names().contains(name)));
    assert_eq!(
        ordinary(&store, &service, &path)
            .unwrap()
            .load_revocations()
            .unwrap()
            .unwrap()
            .expose()
            .entries,
        entries
    );
}

#[test]
fn copied_v5_new_names_are_swept_only_under_the_writing_custody() {
    let (_source, path, service, store) = setup("v5-tagged-write");
    drop(open(&store, &service, &path));
    raw(&path)
        .execute("ALTER TABLE generations DROP COLUMN custody", [])
        .unwrap();
    let open_local = |path: &Path, file| {
        let lock = Arc::new(SessionLock::try_acquire(path).unwrap());
        let authority =
            Authority::open_with_inline_custody(&lock, authority::Missing::Refuse, 1, file)
                .unwrap();
        Vault::with_authority(
            store.clone(),
            crate::platform::credential::PasteStage::Shared,
            &service,
            lock,
            authority,
        )
    };
    let mut source = open_local(&path, 1);
    assert!(
        !source.binds_custody(),
        "v5 remains ineligible for profile erase"
    );
    source.save_anthropic_key(KEY).unwrap();
    drop(source);
    let (_copy, copy) = fork_dir(&path, "copy-tagged");
    let mut copied = open_local(&copy, 2);
    let revision = copied.anthropic_revision();
    copied.anthropic(KeyOp::Remove(revision)).1.unwrap();
    assert_eq!(key(&mut copied), None);
    let mut source = open_local(&path, 1);
    assert_eq!(key(&mut source).as_deref(), Some(KEY));
    let revision = source.anthropic_revision();
    source.anthropic(KeyOp::Remove(revision)).1.unwrap();
    assert_eq!(key(&mut source), None);
    assert_eq!(
        store.names(),
        Vec::<String>::new(),
        "the writer can reclaim its names"
    );
}

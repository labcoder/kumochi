use super::*;
use crate::connections::anthropic::{
    fence::Fence,
    route::Transport,
    tls::{Script, Scripted},
};
use crate::connections::authority::{Authority, Missing};
use crate::connections::vault::fake::{FakeStore, Fault, Mutation};
use crate::connections::vault::tests::{raw, setup};
use std::path::Path;

const OLD: &[u8] = b"sk-ant-api-synthetic-original";
const NEW: &[u8] = b"sk-ant-api-synthetic-candidate";

fn open(store: &FakeStore, service: &str, path: &Path) -> Vault<FakeStore> {
    let lock = Arc::new(SessionLock::try_acquire(path).unwrap());
    let authority = Authority::open_with_inline_custody(&lock, Missing::Create, 1, 7).unwrap();
    assert!(!authority.is_legacy_fixture());
    Vault::with_authority(store.clone(), PasteStage::Shared, service, lock, authority)
}

async fn checked(base: Base) -> CheckedKey {
    let key = AnthropicKey::parse(Secret::new(Zeroizing::new(NEW.to_vec()))).expect("fixture");
    let body = r#"{"data":[],"has_more":false}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let peer = Scripted(Arc::new(std::sync::Mutex::new(Script {
        responses: [response.into_bytes()].into(),
        ..Script::default()
    })));
    let models = Transport::offline(peer.clone(), 1, 0)
        .catalog(&Fence::default(), &key)
        .await
        .expect("accepted");
    assert_eq!(models, []);
    let script = peer.0.lock().unwrap();
    let [request] = script.requests.as_slice() else {
        panic!("expected one catalog check");
    };
    assert!(request.starts_with(b"GET /v1/models?limit=65 HTTP/1.1\r\n"));
    let mut sent = request.split(|byte| *byte == b'\n').filter_map(|line| {
        line.strip_prefix(b"Authorization: Bearer ")?
            .strip_suffix(b"\r")
    });
    assert!(sent.next() == Some(NEW) && sent.next().is_none());
    CheckedKey { base, key }
}

fn assert_saved(vault: &Vault<FakeStore>, revision: u64, expected: &[u8]) {
    assert_eq!(vault.anthropic_revision(), revision);
    let bytes = vault.read_bytes(Kind::AnthropicKey).unwrap().unwrap();
    assert!(bytes.expose().as_slice() == expected);
}

#[tokio::test]
async fn exact_preflight_never_touches_either_store_or_mints_a_candidate() {
    let (_scratch, path, service, private) = setup("key-preflight");
    let stage = FakeStore::default();
    let mut vault = open(&private, &service, &path);
    vault.stage = PasteStage::Own(Box::new(stage.clone()));
    vault.save_anthropic_key(OLD).unwrap();
    let before = private.activity();
    for target in [Target::Missing, Target::Revision(2)] {
        assert_eq!(vault.preflight_key(target).unwrap_err(), Failure::Changed);
    }
    let candidate = checked(vault.preflight_key(Target::Revision(1)).unwrap()).await;
    let debug = format!("{candidate:?}");
    assert!(!debug.contains(std::str::from_utf8(NEW).unwrap()));
    assert!(!debug.contains(&format!("{NEW:?}")));
    assert_eq!(private.activity(), before);
    let rows: i64 = raw(&path)
        .query_row("SELECT count(*) FROM generations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1);
    assert_saved(&vault, 1, OLD);
    let (revision, key) = vault.commit_key(candidate).unwrap();
    assert_eq!(revision, 2);
    assert!(key.expose().as_str().as_bytes() == NEW);
    assert_eq!(stage.activity(), (0, 0));
    drop(vault);
    assert_saved(&open(&private, &service, &path), 2, NEW);
}

#[tokio::test]
async fn missing_binds_the_actual_revision_and_session_even_after_removal() {
    let (_scratch, path, service, store) = setup("key-missing");
    let mut vault = open(&store, &service, &path);
    let stale = checked(vault.preflight_key(Target::Missing).unwrap()).await;
    vault.save_anthropic_key(OLD).unwrap();
    vault.remove_anthropic(1).unwrap();
    let before = store.activity();
    assert_eq!(vault.commit_key(stale).unwrap_err(), Failure::Changed);
    assert_eq!(
        vault.preflight_key(Target::Revision(2)).unwrap_err(),
        Failure::Changed
    );
    let previous = checked(vault.preflight_key(Target::Missing).unwrap()).await;
    assert_eq!(store.activity(), before);
    drop(vault);
    let mut vault = open(&store, &service, &path);
    let before = store.activity();
    assert_eq!(vault.commit_key(previous).unwrap_err(), Failure::Changed);
    assert_eq!(store.activity(), before);
    let fresh = checked(vault.preflight_key(Target::Missing).unwrap()).await;
    assert_eq!(vault.commit_key(fresh).unwrap().0, 3);
    assert_saved(&vault, 3, NEW);
}

#[test]
fn quarantine_unreadable_authority_and_refused_stage_are_not_a_clean_absence() {
    let (_scratch, path, service, store) = setup("key-preflight-fence");
    let local = |anchor| {
        let lock = Arc::new(SessionLock::try_acquire(&path).unwrap());
        let authority = Authority::open_with_inline_host(&lock, Missing::Create, anchor).unwrap();
        Vault::with_authority(store.clone(), PasteStage::Shared, &service, lock, authority)
    };
    local(1).save_anthropic_key(OLD).unwrap();
    let before = store.activity();
    let vault = local(2);
    assert!(
        vault
            .authority
            .local_quarantine(Kind::AnthropicKey)
            .unwrap()
    );
    assert_eq!(
        vault.preflight_key(Target::Missing).unwrap_err(),
        Failure::Unavailable
    );
    assert!(
        vault
            .authority
            .local_quarantine(Kind::AnthropicKey)
            .unwrap()
    );
    assert_eq!(store.activity(), before);

    let (_scratch, path, service, store) = setup("key-preflight-refused");
    let mut refused = open(&store, &service, &path);
    refused.stage = PasteStage::Refused;
    assert_eq!(
        refused.preflight_key(Target::Missing).unwrap_err(),
        Failure::Unavailable
    );
    drop(refused);
    let vault = open(&store, &service, &path);
    raw(&path)
        .execute("DELETE FROM heads WHERE kind = 'anthropic'", [])
        .unwrap();
    assert_eq!(
        vault.preflight_key(Target::Missing).unwrap_err(),
        Failure::Unavailable
    );
    assert_eq!(store.activity(), (0, 0));
}

#[tokio::test]
async fn replacement_lost_row_custody_neither_activates_nor_deletes() {
    let (_scratch, path, service, store) = setup("key-row-custody");
    let mut vault = open(&store, &service, &path);
    vault.save_anthropic_key(OLD).unwrap();
    let candidate = checked(vault.preflight_key(Target::Revision(1)).unwrap()).await;
    let db = raw(&path);
    store.0.lock().unwrap().before_mutation = Some(Box::new(move || {
        db.execute(
            "UPDATE generations SET custody = ?1 WHERE state = 'pending'",
            [[8_u8; 32]],
        )
        .unwrap();
    }));
    let before = store.activity().1;
    assert_eq!(
        vault.commit_key(candidate).unwrap_err(),
        Failure::Unavailable
    );
    assert_eq!(store.activity().1, before + 1);
    assert_saved(&vault, 1, OLD);
}

#[tokio::test]
async fn refused_readback_and_delete_leave_only_the_owned_candidate_owed() {
    let (_scratch, path, service, store) = setup("key-owed-after-readback");
    let mut vault = open(&store, &service, &path);
    assert!(vault.binds_custody());
    vault.save_anthropic_key(OLD).unwrap();
    let before = store.snapshot();
    let candidate = checked(vault.preflight_key(Target::Revision(1)).unwrap()).await;
    let db = raw(&path);
    let held = store.clone();
    let prefix = service.clone();
    store.0.lock().unwrap().before_mutation = Some(Box::new(move || {
        let hex: String = db
            .query_row(
                "SELECT lower(hex(generation)) FROM generations WHERE kind = 'anthropic'
             AND state = 'pending' AND store = 'private' AND custody = ?1",
                [[7_u8; 32]],
                |row| row.get(0),
            )
            .unwrap();
        let mut state = held.0.lock().unwrap();
        state.denied_read = Some(kumochi_protocol::constants::generation_target(
            &prefix,
            "anthropic",
            &hex,
            0,
        ));
        state.refuse_deletes = true;
    }));
    assert_eq!(
        vault.commit_key(candidate).unwrap_err(),
        Failure::Unavailable
    );
    assert_saved(&vault, 1, OLD);
    {
        let mut state = store.0.lock().unwrap();
        let name = state.denied_read.take().unwrap();
        assert!(
            matches!(state.mutations.last(), Some(Mutation::Delete(target)) if target == &name)
        );
        assert!(state.values[&name].expose().as_slice() == NEW);
        assert_eq!(state.values.len(), before.len() + 1);
        state.refuse_deletes = false;
    }
    drop(vault);
    let reopened = open(&store, &service, &path);
    assert_saved(&reopened, 1, OLD);
    let only_original = store.snapshot() == before;
    assert!(only_original);
}

#[tokio::test]
async fn a_refused_private_write_or_lost_activation_race_cannot_replace_the_old_key() {
    let (_scratch, path, service, store) = setup("key-write-refused");
    let mut vault = open(&store, &service, &path);
    vault.save_anthropic_key(OLD).unwrap();
    let candidate = checked(vault.preflight_key(Target::Revision(1)).unwrap()).await;
    store.arm(0, Fault::Refuse);
    assert_eq!(
        vault.commit_key(candidate).unwrap_err(),
        Failure::Unavailable
    );
    assert_saved(&vault, 1, OLD);
    let candidate = checked(vault.preflight_key(Target::Revision(1)).unwrap()).await;
    let db = raw(&path);
    store.0.lock().unwrap().before_mutation = Some(Box::new(move || {
        db.execute("UPDATE heads SET revision = 2 WHERE kind = 'anthropic'", [])
            .unwrap();
    }));
    assert_eq!(vault.commit_key(candidate).unwrap_err(), Failure::Changed);
    assert_saved(&vault, 2, OLD);
}

#[tokio::test]
async fn a_candidate_that_may_be_active_is_never_deleted_on_error() {
    let (_scratch, path, service, store) = setup("key-commit-unconfirmed");
    let mut vault = open(&store, &service, &path);
    let candidate = checked(vault.preflight_key(Target::Missing).unwrap()).await;
    let db = raw(&path);
    store.0.lock().unwrap().before_mutation = Some(Box::new(move || {
        db.execute_batch(
            "BEGIN;
             UPDATE generations SET state = 'active' WHERE kind = 'anthropic' AND state = 'pending';
             UPDATE heads SET revision = 1 WHERE kind = 'anthropic';
             COMMIT;",
        )
        .unwrap();
    }));
    assert_eq!(vault.commit_key(candidate).unwrap_err(), Failure::Unknown);
    drop(vault);
    assert_saved(&open(&store, &service, &path), 1, NEW);
}

#[tokio::test]
async fn failed_activation_only_cleans_up_when_the_old_head_is_proved() {
    for unreadable in [false, true] {
        let (_scratch, path, service, store) = setup("key-activation-failure");
        let mut vault = open(&store, &service, &path);
        vault.save_anthropic_key(OLD).unwrap();
        let candidate = checked(vault.preflight_key(Target::Revision(1)).unwrap()).await;
        if unreadable {
            let db = raw(&path);
            store.0.lock().unwrap().before_mutation = Some(Box::new(move || {
                db.execute_batch("ALTER TABLE heads RENAME TO hidden")
                    .unwrap();
            }));
        } else {
            raw(&path)
                .execute_batch(
                    "CREATE TRIGGER refuse_activation BEFORE UPDATE OF state ON generations
                 WHEN NEW.state = 'active' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
                )
                .unwrap();
        }
        let result = vault.commit_key(candidate).unwrap_err();
        if unreadable {
            assert_eq!(result, Failure::Unknown);
            assert_eq!(store.names().len(), 2);
            raw(&path)
                .execute_batch("ALTER TABLE hidden RENAME TO heads")
                .unwrap();
        } else {
            assert_eq!(result, Failure::Unavailable);
            assert_eq!(store.names().len(), 1);
            raw(&path)
                .execute_batch("DROP TRIGGER refuse_activation")
                .unwrap();
        }
        assert_saved(&vault, 1, OLD);
        drop(vault);
        assert_saved(&open(&store, &service, &path), 1, OLD);
        assert_eq!(store.names().len(), 1);
    }
}

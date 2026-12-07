use std::sync::{Arc, Mutex};

use kumochi_protocol::Secret;
use kumochi_protocol::constants::{CREDENTIAL_CHUNK_SIZE, CREDENTIAL_SERVICE, generation_target};
use kumochi_storage::ItemError;
use zeroize::Zeroizing;

use super::{Chunks, StageStore};
use crate::platform::credential::{CredentialStore, CredentialStoreError};

/// Answers each call with its script and records every name it was asked for.
#[derive(Debug)]
struct Script {
    read: Result<Vec<u8>, ItemError>,
    delete: Result<(), ItemError>,
    asked: Mutex<Vec<String>>,
}

impl Chunks for Script {
    fn read(&self, name: &str, into: &mut [u8]) -> Result<usize, ItemError> {
        self.asked
            .lock()
            .expect("script lock")
            .push(name.to_owned());
        let bytes = self.read.clone()?;
        into[..bytes.len()].copy_from_slice(&bytes);
        Ok(bytes.len())
    }

    fn delete(&self, name: &str) -> Result<(), ItemError> {
        self.asked
            .lock()
            .expect("script lock")
            .push(name.to_owned());
        self.delete
    }
}

impl Chunks for Arc<Script> {
    fn read(&self, name: &str, into: &mut [u8]) -> Result<usize, ItemError> {
        Script::read(self, name, into)
    }

    fn delete(&self, name: &str) -> Result<(), ItemError> {
        Script::delete(self, name)
    }
}

fn staged(
    read: Result<Vec<u8>, ItemError>,
    delete: Result<(), ItemError>,
) -> (StageStore<Arc<Script>>, Arc<Script>) {
    let script = Arc::new(Script {
        read,
        delete,
        asked: Mutex::new(Vec::new()),
    });
    let store = StageStore {
        chunks: Arc::clone(&script),
    };
    (store, script)
}

fn name() -> String {
    generation_target(
        CREDENTIAL_SERVICE,
        "anthropic",
        "00112233445566778899aabbccddeeff",
        1,
    )
}

fn asked(script: &Script) -> Vec<String> {
    script.asked.lock().expect("script lock").clone()
}

fn read_refusal(refusal: ItemError) -> Result<(), CredentialStoreError> {
    staged(Err(refusal), Ok(())).0.get(&name()).map(drop)
}

fn delete_refusal(refusal: ItemError) -> Result<(), CredentialStoreError> {
    staged(Ok(vec![1]), Err(refusal)).0.delete(&name())
}

#[test]
fn a_process_the_instance_group_doesnt_admit_gets_no_stage() {
    assert!(matches!(
        StageStore::admit(),
        Err(CredentialStoreError::Unsupported)
    ));
}

#[test]
fn a_staged_chunk_reads_back_exactly_and_a_missing_one_is_none() {
    for bytes in [vec![7], vec![9; CREDENTIAL_CHUNK_SIZE]] {
        let (store, script) = staged(Ok(bytes.clone()), Ok(()));
        let read = store.get(&name()).expect("a chunk").expect("present");
        assert_eq!(read.expose().to_vec(), bytes, "{} bytes", bytes.len());
        assert_eq!(asked(&script), [name()]);
    }
    let (store, _) = staged(Err(ItemError::Missing), Ok(()));
    assert!(matches!(store.get(&name()), Ok(None)));
}

#[test]
fn a_stage_read_refusal_keeps_its_kind_and_status() {
    assert!(matches!(
        read_refusal(ItemError::NotAdmitted),
        Err(CredentialStoreError::Unsupported)
    ));
    assert!(matches!(
        read_refusal(ItemError::Ineligible),
        Err(CredentialStoreError::InvalidBlob)
    ));
    assert!(matches!(
        read_refusal(ItemError::Unavailable),
        Err(CredentialStoreError::Read(-25_308))
    ));
    assert!(matches!(
        read_refusal(ItemError::Absent),
        Err(CredentialStoreError::Read(-25_300))
    ));
    assert!(matches!(
        read_refusal(ItemError::Failed(-50)),
        Err(CredentialStoreError::Read(-50))
    ));
}

#[test]
fn deleting_a_staged_chunk_succeeds_once_it_is_gone() {
    for done in [Ok(()), Err(ItemError::Absent)] {
        let (store, script) = staged(Ok(vec![1]), done);
        assert!(matches!(store.delete(&name()), Ok(())), "{done:?}");
        assert_eq!(asked(&script), [name()]);
    }
    assert!(matches!(
        delete_refusal(ItemError::NotAdmitted),
        Err(CredentialStoreError::Unsupported)
    ));
    assert!(matches!(
        delete_refusal(ItemError::Ineligible),
        Err(CredentialStoreError::InvalidTarget)
    ));
    assert!(matches!(
        delete_refusal(ItemError::Unavailable),
        Err(CredentialStoreError::Delete(-25_308))
    ));
    assert!(matches!(
        delete_refusal(ItemError::Missing),
        Err(CredentialStoreError::Delete(-25_300))
    ));
    assert!(matches!(
        delete_refusal(ItemError::Failed(-25_299)),
        Err(CredentialStoreError::Delete(-25_299))
    ));
}

#[test]
fn the_stage_writes_nothing() {
    let (store, script) = staged(Ok(vec![1]), Ok(()));
    let secret = Secret::new(Zeroizing::new(vec![1, 2, 3]));
    assert!(matches!(
        store.set(&name(), &secret),
        Err(CredentialStoreError::Unsupported)
    ));
    assert!(matches!(
        store.set_owned(&name(), &secret, None),
        Err(CredentialStoreError::Unsupported)
    ));
    assert!(asked(&script).is_empty(), "no stage call");
}

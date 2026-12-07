//! The paste stage as a credential store of its own type: the chunks the shell adds to the
//! instance group, which this brain only reads and deletes, through storage's one exact selector.
//! It can't stand in for the private store: the vault takes it only as its paste stage.

use std::fmt;

use kumochi_protocol::Secret;
use kumochi_protocol::constants::CREDENTIAL_CHUNK_SIZE;
use kumochi_storage::{ItemError, StageReader};
use objc2_security::{errSecInteractionNotAllowed, errSecItemNotFound};
use zeroize::Zeroizing;

use crate::platform::credential::{CredentialStore, CredentialStoreError, PasteStore, SecretBytes};

/// The paste stage, read and delete only.
#[derive(Debug)]
pub(crate) struct StageStore<C = StageReader> {
    chunks: C,
}

impl StageStore {
    /// The stage, once this process is admitted as the brain from its own entitlements, before
    /// any item call.
    ///
    /// # Errors
    /// `Unsupported` for a process the instance group doesn't admit as the brain.
    pub(crate) fn admit() -> Result<Self, CredentialStoreError> {
        StageReader::admit()
            .map(|chunks| Self { chunks })
            .map_err(|_| CredentialStoreError::Unsupported)
    }
}

impl<C: Chunks> CredentialStore for StageStore<C> {
    fn get(&self, target: &str) -> Result<Option<SecretBytes>, CredentialStoreError> {
        get(&self.chunks, target)
    }

    /// The shell writes the stage; this brain never does.
    fn set(&self, _: &str, _: &SecretBytes) -> Result<(), CredentialStoreError> {
        Err(CredentialStoreError::Unsupported)
    }

    fn delete(&self, target: &str) -> Result<(), CredentialStoreError> {
        delete(&self.chunks, target)
    }
}

impl<C: Chunks> PasteStore for StageStore<C> {}

/// The stage's two calls, which tests answer without the Keychain.
pub(super) trait Chunks: Send + Sync + fmt::Debug {
    /// Copies the chunk named `name` into `into`: its length.
    fn read(&self, name: &str, into: &mut [u8]) -> Result<usize, ItemError>;
    /// Deletes the chunk named `name`.
    fn delete(&self, name: &str) -> Result<(), ItemError>;
}

impl Chunks for StageReader {
    fn read(&self, name: &str, into: &mut [u8]) -> Result<usize, ItemError> {
        StageReader::read(self, name, into)
    }

    fn delete(&self, name: &str) -> Result<(), ItemError> {
        StageReader::delete(self, name)
    }
}

/// The chunk named `name`, or `None` when it's missing.
fn get(chunks: &dyn Chunks, name: &str) -> Result<Option<SecretBytes>, CredentialStoreError> {
    let mut chunk = Zeroizing::new(vec![0; CREDENTIAL_CHUNK_SIZE]);
    match chunks.read(name, &mut chunk) {
        Ok(len) => {
            chunk.truncate(len);
            Ok(Some(Secret::new(chunk)))
        }
        Err(ItemError::Missing) => Ok(None),
        Err(error) => Err(refused(
            error,
            CredentialStoreError::InvalidBlob,
            CredentialStoreError::Read,
        )),
    }
}

/// Deletes the chunk named `name`; a missing one is already deleted.
fn delete(chunks: &dyn Chunks, name: &str) -> Result<(), CredentialStoreError> {
    match chunks.delete(name) {
        Ok(()) | Err(ItemError::Absent) => Ok(()),
        Err(error) => Err(refused(
            error,
            CredentialStoreError::InvalidTarget,
            CredentialStoreError::Delete,
        )),
    }
}

/// A stage refusal as this store's error: `ineligible` for a name or item the stage doesn't
/// hold, and `status` around a Security status.
fn refused(
    error: ItemError,
    ineligible: CredentialStoreError,
    status: fn(i32) -> CredentialStoreError,
) -> CredentialStoreError {
    match error {
        ItemError::NotAdmitted => CredentialStoreError::Unsupported,
        ItemError::Ineligible => ineligible,
        ItemError::Unavailable => status(errSecInteractionNotAllowed),
        ItemError::Missing | ItemError::Absent => status(errSecItemNotFound),
        ItemError::Failed(code) => status(code),
    }
}

#[cfg(test)]
mod tests;

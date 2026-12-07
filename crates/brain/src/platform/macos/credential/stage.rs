//! The paste stage as a credential store: the chunks the shell adds to the instance group, which
//! this brain only reads and deletes, through storage's one exact selector.

use std::fmt;

use kumochi_protocol::Secret;
use kumochi_protocol::constants::CREDENTIAL_CHUNK_SIZE;
use kumochi_storage::{ItemError, StageReader};
use objc2_security::{errSecInteractionNotAllowed, errSecItemNotFound};
use zeroize::Zeroizing;

use crate::platform::credential::{CredentialStoreError, SecretBytes};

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
pub(super) fn get(
    chunks: &dyn Chunks,
    name: &str,
) -> Result<Option<SecretBytes>, CredentialStoreError> {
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
pub(super) fn delete(chunks: &dyn Chunks, name: &str) -> Result<(), CredentialStoreError> {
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

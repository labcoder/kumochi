//! The brain's instance item, whose calls storage makes, and the session custody lock in this
//! edition's admitted product folder.

use std::fs::TryLockError;
use std::io;
use std::path::{Path, PathBuf};

use kumochi_protocol::constants::{DATA_DIR, ProductIdentity, SESSION_LOCK};
use kumochi_protocol::message::CAPABILITY_LEN;
use kumochi_storage::{
    AcquisitionError, AdmittedLock, ApplicationSupportError, InstanceWriter, ItemError,
    ProductFolder, admit_support, application_support_dir, instance_edition,
};

use crate::startup::custody::CustodyError;
use crate::startup::instance::{Added, InstanceStore};

/// The brain's admitted view of the item, its only writer.
#[derive(Debug)]
pub(crate) struct KeychainItem(InstanceWriter);

impl KeychainItem {
    /// Admits this process as the brain from its own entitlements, before any item call.
    pub(crate) fn admit() -> Result<Self, ItemError> {
        InstanceWriter::admit().map(Self)
    }
}

impl InstanceStore for KeychainItem {
    type Error = ItemError;

    fn add(&self, key: &[u8; CAPABILITY_LEN]) -> Result<Added, ItemError> {
        Ok(match self.0.add(key)? {
            kumochi_storage::Added::Fresh => Added::Fresh,
            kumochi_storage::Added::Duplicate => Added::Duplicate,
        })
    }

    fn inspect(&self) -> Result<(), ItemError> {
        self.0.item().inspect()
    }

    fn update(&self, key: &[u8; CAPABILITY_LEN]) -> Result<(), ItemError> {
        self.0.update(key)
    }

    fn read(&self, into: &mut [u8; CAPABILITY_LEN]) -> Result<(), ItemError> {
        self.0.item().read(into)
    }

    fn delete(&self) -> Result<(), ItemError> {
        self.0.delete()
    }
}

/// Custody's lock, already taken, with the absolute product path its acquisition walked. Only
/// `lock_in` makes one, once the lock is held, so a lock never pairs with another folder.
pub(crate) struct InstanceLock {
    lock: AdmittedLock,
    product: PathBuf,
    /// Whether this acquisition made the product folder itself, refusing one already there.
    // shortcut: the root's identity is held in memory only, as the lock's descriptors; D-b
    // decides where a durable record lives before any run reopens a root.
    fresh: bool,
}

impl InstanceLock {
    /// The product folder this lock was taken in, by the pathname the acquisition walked.
    pub(crate) fn product(&self) -> &Path {
        &self.product
    }

    /// Whether this acquisition made the product folder and the held chain still passes: every
    /// folder the same object, named by its name in its parent with no link, the private ones
    /// still private. A same-user rename after this check stays possible: the store opens by
    /// pathname.
    pub(crate) fn fresh(&self) -> bool {
        self.fresh && self.intact()
    }

    /// Whether a fresh product folder still passes that check; a lock taken in a folder that was
    /// already there has nothing of its own to keep.
    pub(crate) fn intact(&self) -> bool {
        !self.fresh || self.lock.check().is_ok()
    }
}

/// Fresh custody in the OS-resolved Application Support folder: first light's, which refuses a
/// product folder already there.
pub(crate) fn instance_custody() -> Result<InstanceLock, CustodyError> {
    custody_in(ProductIdentity::ACTIVE, application_support_dir)
}

/// Refuses another edition before `support` resolves any folder, then locks fresh in that folder.
fn custody_in(
    identity: ProductIdentity,
    support: impl FnOnce() -> Result<PathBuf, ApplicationSupportError>,
) -> Result<InstanceLock, CustodyError> {
    instance_edition(identity).map_err(|_| CustodyError::NotAdmitted)?;
    lock_in(&support().map_err(|_| CustodyError::Unavailable)?, true)
}

/// `lock_in` that holds a product folder already there, for the custody fixtures.
#[cfg(test)]
pub(crate) fn lock_at(support: &Path) -> Result<InstanceLock, CustodyError> {
    lock_in(support, false)
}

/// `instance_custody` under a test's own Support folder.
#[cfg(all(test, feature = "first-light"))]
pub(crate) fn fresh_lock_at(support: &Path) -> Result<InstanceLock, CustodyError> {
    lock_in(support, true)
}

/// Refuses another edition first, then admits `support`, holds or privately creates this
/// edition's product folder, and locks the session leaf on the descriptor it opened. A `fresh`
/// acquisition refuses a folder already there, found or raced in, with `Exists` before any lock
/// leaf is opened. The held lock carries the absolute product path this acquisition walked, so
/// nothing resolves it again.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the custody fixtures hold a folder already there; first light refuses one"
)]
fn lock_in(support: &Path, fresh: bool) -> Result<InstanceLock, CustodyError> {
    instance_edition(ProductIdentity::ACTIVE).map_err(|_| CustodyError::NotAdmitted)?;
    let product = match admit_support(support)
        .and_then(|support| support.product_folder(DATA_DIR))
        .map_err(refused)?
    {
        ProductFolder::Held(_) if fresh => return Err(CustodyError::Exists),
        ProductFolder::Held(product) => product,
        ProductFolder::Missing(support) if fresh => {
            support.create_new_product(DATA_DIR).map_err(raced)?
        }
        ProductFolder::Missing(support) => support.create_product(DATA_DIR).map_err(refused)?,
    };
    let lock = product.into_lock(SESSION_LOCK).map_err(refused)?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => CustodyError::Busy,
        TryLockError::Error(error) => CustodyError::Open(error.kind()),
    })?;
    Ok(InstanceLock {
        lock,
        product: support.join(DATA_DIR),
        fresh,
    })
}

/// A fresh create that lost to a folder made since it looked found one already there too.
fn raced(error: AcquisitionError) -> CustodyError {
    match error {
        AcquisitionError::Open(io::ErrorKind::AlreadyExists) => CustodyError::Exists,
        error => refused(error),
    }
}

fn refused(error: AcquisitionError) -> CustodyError {
    match error {
        AcquisitionError::Open(kind) => CustodyError::Open(kind),
        AcquisitionError::Admission(_) => CustodyError::Untrusted,
    }
}

#[cfg(test)]
pub(in crate::platform) mod tests;

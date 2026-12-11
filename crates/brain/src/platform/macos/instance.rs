//! The brain's instance item, whose calls storage makes, and the session custody lock in this
//! edition's admitted product folder.

use std::fs::TryLockError;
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
}

impl InstanceLock {
    /// The product folder this lock was taken in, by the pathname the acquisition walked.
    pub(crate) fn product(&self) -> &Path {
        &self.product
    }

    /// Whether the held chain still passes: every folder the same object, named by its name in
    /// its parent with no link, the private ones still private. A same-user rename after this
    /// check stays possible: the store opens by pathname.
    pub(crate) fn intact(&self) -> bool {
        self.lock.check().is_ok()
    }
}

/// Custody in the OS-resolved Application Support folder, in a product folder an earlier run made
/// or one it creates.
pub(crate) fn instance_custody() -> Result<InstanceLock, CustodyError> {
    custody_in(ProductIdentity::ACTIVE, application_support_dir)
}

/// Refuses another edition before `support` resolves any folder, then locks in that folder.
fn custody_in(
    identity: ProductIdentity,
    support: impl FnOnce() -> Result<PathBuf, ApplicationSupportError>,
) -> Result<InstanceLock, CustodyError> {
    instance_edition(identity).map_err(|_| CustodyError::NotAdmitted)?;
    lock_in(&support().map_err(|_| CustodyError::Unavailable)?)
}

/// `instance_custody` under a test's own Support folder.
#[cfg(test)]
pub(crate) fn lock_at(support: &Path) -> Result<InstanceLock, CustodyError> {
    lock_in(support)
}

/// Refuses another edition first, then admits `support`, holds or privately creates this
/// edition's product folder, and locks the session leaf on the descriptor it opened. A folder an
/// earlier run made, or one raced in since the lookup, is held only once storage admits it: this
/// user's, private, no link, on the anchor's volume, never repaired. Its contents are the store's
/// and the authority's to judge. The held lock carries the absolute product path this acquisition
/// walked, so nothing resolves it again.
fn lock_in(support: &Path) -> Result<InstanceLock, CustodyError> {
    instance_edition(ProductIdentity::ACTIVE).map_err(|_| CustodyError::NotAdmitted)?;
    let product = match admit_support(support)
        .and_then(|support| support.product_folder(DATA_DIR))
        .map_err(refused)?
    {
        ProductFolder::Held(product) => product,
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
    })
}

fn refused(error: AcquisitionError) -> CustodyError {
    match error {
        AcquisitionError::Open(kind) => CustodyError::Open(kind),
        AcquisitionError::Admission(_) => CustodyError::Untrusted,
    }
}

#[cfg(test)]
pub(in crate::platform) mod tests;

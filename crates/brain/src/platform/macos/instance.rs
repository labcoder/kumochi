//! The brain's instance item, whose calls storage makes, and the session custody lock in this
//! edition's admitted product folder.

use std::ffi::{OsStr, OsString};
use std::fs::TryLockError;
use std::path::{Path, PathBuf};

use kumochi_protocol::constants::{ProductIdentity, SESSION_LOCK, StartMode};
use kumochi_protocol::message::CAPABILITY_LEN;
use kumochi_storage::{
    AcquisitionError, AdmittedLock, ApplicationSupportError, InstanceWriter, ItemError,
    ProductFolder, ShellStorage, admit_support, application_support_dir, instance_edition,
};

use super::held_store::{self, BindError};
use crate::platform::{UnlockOnDrop, Untrusted};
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

/// Custody's product and edition locks, with the product path their acquisition walked.
pub(crate) struct InstanceLock {
    data_dir: &'static str,
    lock: AdmittedLock,
    product: PathBuf,
    _edition: UnlockOnDrop,
}

impl InstanceLock {
    /// The product folder this lock was taken in, by the pathname the acquisition walked.
    pub(crate) fn product(&self) -> &Path {
        &self.product
    }

    /// Whether the held chain still passes: every folder the same object, named by its name in
    /// its parent with no link, the private ones still private. A same-user rename after this
    /// check stays possible; a held store keeps its files in the held folder regardless.
    pub(crate) fn intact(&self) -> bool {
        self.lock.check().is_ok()
    }

    /// The edition's helpers lock file, `<DATA_DIR>.helpers.lock` in the Support folder above the
    /// held product folder, opened through the held chain and not locked.
    ///
    /// # Errors
    /// A chain that no longer passes, as `PermissionDenied`, or an unsafe object at the name.
    pub(crate) fn helpers_lock(&self) -> std::io::Result<std::fs::File> {
        self.lock
            .open_edition_lock(&helpers_name(self.data_dir))
            .map_err(|_| std::io::ErrorKind::PermissionDenied.into())
    }

    pub(crate) fn exclude_pictures(&self) -> Result<std::fs::File, Untrusted> {
        self.lock.exclude_pictures(self.data_dir).map_err(untrusted)
    }

    pub(crate) fn check_pictures(&self, file: &std::fs::File) -> Result<(), Untrusted> {
        self.lock
            .check_pictures(self.data_dir, file)
            .map_err(untrusted)
    }

    /// The length of the erase marker `name` in the held product folder, or `None` when nothing
    /// has that name, read through the held chain as storage's `marker_len` reads it.
    pub(crate) fn marker_len(&self, name: &str) -> Result<Option<u64>, Untrusted> {
        self.lock.marker_len(OsStr::new(name)).map_err(untrusted)
    }

    pub(crate) fn mark_len(&self, name: &str, len: u64) -> Result<(), Untrusted> {
        self.lock.mark_len(name, len).map_err(untrusted)
    }

    pub(in crate::platform) fn erase_storage(&self) -> &AdmittedLock {
        &self.lock
    }

    /// Binds this process's store to the held product folder, through a duplicate of custody's
    /// descriptor, before its first SQLite call. `names` are the leaf names a store path may end
    /// in. False, logged, when the binding refused; nothing is bound then.
    #[must_use]
    pub(crate) fn hold_store(&self, names: &[OsString]) -> bool {
        let bound = self
            .lock
            .lend_product()
            .map_err(|_| BindError::Lend)
            .and_then(|product| held_store::bind(product, &self.product, names));
        match bound {
            Ok(()) => tracing::info!("the store is held in custody's folder"),
            Err(error) => tracing::warn!(?error, "the store couldn't be held"),
        }
        bound.is_ok()
    }

    pub(crate) fn hold_erase_authority(&self, names: &[OsString]) -> bool {
        if held_store::bound() {
            self.lock.lend_product().is_ok_and(held_store::is_product)
        } else {
            self.hold_store(names)
        }
    }

    pub(crate) fn erase_authority_held(&self, authority: &Path) -> bool {
        held_store::resolve_path(authority).is_ok()
            && self.lock.lend_product().is_ok_and(held_store::is_product)
    }

    /// Whether the store's open of `main` went through the held folder's `open` hook; only that
    /// open, and no other operation.
    #[expect(
        clippy::unused_self,
        reason = "the binding is the process's; only a held lock's owner asks"
    )]
    pub(crate) fn store_observed(&self, main: &Path) -> bool {
        held_store::observed(main)
    }

    /// `logs` under the held product folder, made or admitted through the held chain.
    pub(super) fn open_logs(&self) -> Result<ShellStorage, AcquisitionError> {
        self.lock.open_logs()
    }
}

/// Custody in the OS-resolved Application Support folder. Only a normal start may reopen a root.
pub(crate) fn instance_custody(mode: StartMode) -> Result<InstanceLock, CustodyError> {
    custody_in(ProductIdentity::ACTIVE, mode, application_support_dir)
}

pub(super) fn helpers_name(data_dir: &str) -> String {
    format!("{data_dir}.helpers.lock")
}

/// Refuses another edition before `support` resolves any folder, then locks in that folder.
fn custody_in(
    identity: ProductIdentity,
    mode: StartMode,
    support: impl FnOnce() -> Result<PathBuf, ApplicationSupportError>,
) -> Result<InstanceLock, CustodyError> {
    instance_edition(identity).map_err(|_| CustodyError::NotAdmitted)?;
    lock_in(
        &support().map_err(|_| CustodyError::Unavailable)?,
        identity,
        mode,
    )
}

/// `instance_custody` under a test's own Support folder.
#[cfg(test)]
pub(crate) fn lock_at(support: &Path) -> Result<InstanceLock, CustodyError> {
    lock_in(support, ProductIdentity::ACTIVE, StartMode::Normal)
}

/// Locks `identity`'s instance selector before any work on its product folder. Draw sets its
/// own default model, so it must make the folder itself, even if another creator races it.
fn lock_in(
    support: &Path,
    identity: ProductIdentity,
    mode: StartMode,
) -> Result<InstanceLock, CustodyError> {
    let data_dir = identity.data_dir;
    let anchor = admit_support(support).map_err(refused)?;
    let edition = anchor
        .open_edition_lock(&format!("{data_dir}.instance.lock"))
        .map_err(refused)?;
    edition.try_lock().map_err(lock_refused)?;
    let edition = UnlockOnDrop(edition);
    let metadata = edition
        .0
        .metadata()
        .map_err(|error| CustodyError::Open(error.kind()))?;
    if metadata.len() != 0 {
        return Err(CustodyError::Untrusted);
    }
    let folder = anchor.product_folder(data_dir).map_err(refused)?;
    let product = match (mode, folder) {
        (StartMode::Draw, ProductFolder::Held(_)) => {
            return Err(CustodyError::Open(std::io::ErrorKind::AlreadyExists));
        }
        (StartMode::Draw, ProductFolder::Missing(anchor)) => {
            anchor.create_new_product(data_dir).map_err(refused)?
        }
        (StartMode::Normal, ProductFolder::Held(product)) => product,
        (StartMode::Normal, ProductFolder::Missing(anchor)) => {
            anchor.create_product(data_dir).map_err(refused)?
        }
    };
    let lock = product.into_lock(SESSION_LOCK).map_err(refused)?;
    lock.try_lock().map_err(lock_refused)?;
    Ok(InstanceLock {
        data_dir,
        lock,
        product: support.join(data_dir),
        _edition: edition,
    })
}

fn lock_refused(error: TryLockError) -> CustodyError {
    match error {
        TryLockError::WouldBlock => CustodyError::Busy,
        TryLockError::Error(error) => CustodyError::Open(error.kind()),
    }
}

fn refused(error: AcquisitionError) -> CustodyError {
    match error {
        AcquisitionError::Open(kind) => CustodyError::Open(kind),
        AcquisitionError::Admission(_) => CustodyError::Untrusted,
    }
}

fn untrusted(error: AcquisitionError) -> Untrusted {
    match error {
        AcquisitionError::Admission(error) => error,
        AcquisitionError::Open(_) => Untrusted::Io,
    }
}

#[cfg(test)]
pub(in crate::platform) mod tests;

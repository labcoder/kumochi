//! A pasted key's chunks as data protection Keychain items in the instance group: the one exact
//! selector the shell adds a chunk by and the brain reads and deletes it by. Only an Anthropic
//! paste's generation names are admitted, each role gets only its own calls, and every refusal
//! comes before any item call.

use std::ptr;

use kumochi_protocol::constants::{
    ANTHROPIC_GENERATION_KIND, CREDENTIAL_CHUNK_SIZE, CREDENTIAL_SERVICE, generation_name,
};
use kumochi_protocol::message::ANTHROPIC_KEY_BYTES;
use objc2_core_foundation::{CFData, CFRetained, CFString, CFType};
use objc2_security::{SecItemAdd, SecItemDelete};

use super::item::{
    ItemError, ItemQuery, Op, Role, copy, entitled_group, keys, protected, selector, status,
    wiped_view,
};

/// The most chunks a pasted key spans.
const CHUNKS: usize = ANTHROPIC_KEY_BYTES.end().div_ceil(CREDENTIAL_CHUNK_SIZE);

/// The shell's side: adds a chunk once. A duplicate is refused, never updated.
pub struct StageWriter(Stage);

/// The brain's side: reads a chunk, then deletes it.
pub struct StageReader(Stage);

struct Stage {
    group: String,
}

impl std::fmt::Debug for StageWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StageWriter(..)")
    }
}

impl std::fmt::Debug for StageReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StageReader(..)")
    }
}

impl StageWriter {
    const ROLE: Role = Role::Shell;

    /// Admits this process as the shell, from its own entitlements, before any item call.
    ///
    /// # Errors
    /// `NotAdmitted` for another edition or role, or claims that don't name the instance group.
    pub fn admit() -> Result<Self, ItemError> {
        entitled_group(Self::ROLE).map(|group| Self(Stage { group }))
    }

    /// Adds `value` as the chunk named `account`, with `SecItemAdd` alone.
    ///
    /// # Errors
    /// `Ineligible` for a name or size this stage doesn't hold, before any item call; status
    /// refusals, a duplicate among them.
    pub fn add(&self, account: &str, value: &[u8]) -> Result<(), ItemError> {
        let (account, value) = chunk(account, value)?;
        let attributes = self.0.add_attributes(&account, &value);
        // SAFETY: the attributes are a live CFString-keyed dictionary; no result is requested.
        let code = unsafe { SecItemAdd(attributes.as_opaque(), ptr::null_mut()) };
        status(Op::Write, code)
    }
}

impl StageReader {
    const ROLE: Role = Role::Brain;

    /// Admits this process as the brain, from its own entitlements, before any item call.
    ///
    /// # Errors
    /// `NotAdmitted` for another edition or role, or claims that don't name the instance group.
    pub fn admit() -> Result<Self, ItemError> {
        entitled_group(Self::ROLE).map(|group| Self(Stage { group }))
    }

    /// Copies the chunk named `account` into `into`: its length.
    ///
    /// # Errors
    /// `Ineligible` for a name this stage doesn't hold, before any item call, or for anything
    /// but a protected chunk that fits; status refusals, `Missing` among them.
    pub fn read(&self, account: &str, into: &mut [u8]) -> Result<usize, ItemError> {
        let account = staged(account)?;
        let item = copy(&self.0.read_query(&account))?;
        readback(&item, into)
    }

    /// Deletes the chunk named `account`.
    ///
    /// # Errors
    /// `Ineligible` for a name this stage doesn't hold, before any item call; status refusals,
    /// `Absent` among them.
    pub fn delete(&self, account: &str) -> Result<(), ItemError> {
        let account = staged(account)?;
        let query = self.0.query(&account, &[]);
        // SAFETY: the query is a live CFString-keyed dictionary naming one exact item.
        let code = unsafe { SecItemDelete(query.as_opaque()) };
        status(Op::Delete, code)
    }
}

impl Stage {
    fn query(&self, account: &CFString, extra: &[(&CFString, &CFType)]) -> ItemQuery {
        let service = CFString::from_static_str(CREDENTIAL_SERVICE);
        selector(&self.group, &service, account, extra)
    }

    /// `SecItemAdd`'s attributes: the selector, this device while unlocked, no access control.
    fn add_attributes(&self, account: &CFString, value: &CFData) -> ItemQuery {
        let k = keys();
        self.query(
            account,
            &[(k.accessible, k.when_unlocked.as_ref()), (k.value, value)],
        )
    }

    fn read_query(&self, account: &CFString) -> ItemQuery {
        let k = keys();
        self.query(
            account,
            &[
                (k.return_data, k.yes),
                (k.return_attributes, k.yes),
                (k.match_limit, k.one),
            ],
        )
    }
}

/// The name and value of a chunk this stage may hold: an admitted name and 1 to
/// `CREDENTIAL_CHUNK_SIZE` bytes.
fn chunk(
    account: &str,
    value: &[u8],
) -> Result<(CFRetained<CFString>, CFRetained<CFData>), ItemError> {
    let account = staged(account)?;
    if value.is_empty() || value.len() > CREDENTIAL_CHUNK_SIZE {
        return Err(ItemError::Ineligible);
    }
    Ok((account, wiped_view(value)?))
}

/// `account` if it names a chunk of a pasted Anthropic key's generation, in the canonical
/// `<service>/gen/anthropic/<32 lowercase hex>/<index>` form, and nothing else.
fn staged(account: &str) -> Result<CFRetained<CFString>, ItemError> {
    generation_name(CREDENTIAL_SERVICE, account)
        .filter(|name| name.kind == ANTHROPIC_GENERATION_KIND && name.index < CHUNKS)
        .ok_or(ItemError::Ineligible)?;
    Ok(CFString::from_str(account))
}

/// Copies a protected chunk's value into `into`, and nothing on any refusal.
fn readback(item: &CFType, into: &mut [u8]) -> Result<usize, ItemError> {
    let value = protected(item, keys().when_unlocked)?
        .get(keys().value)
        .and_then(|value| value.downcast::<CFData>().ok())
        .ok_or(ItemError::Ineligible)?;
    // shortcut: Security's returned CFData can't be wiped; Kumochi wipes only its own copy.
    // SAFETY: this immutable CFData is retained for as long as the slice is read.
    let bytes = unsafe { value.as_bytes_unchecked() };
    let len = bytes.len();
    let room = into.get_mut(..len).ok_or(ItemError::Ineligible)?;
    if len == 0 || len > CREDENTIAL_CHUNK_SIZE {
        return Err(ItemError::Ineligible);
    }
    room.copy_from_slice(bytes);
    Ok(len)
}

#[cfg(test)]
mod tests;

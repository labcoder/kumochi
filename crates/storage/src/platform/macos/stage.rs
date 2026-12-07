//! A pasted key's chunks as data protection Keychain items in the instance group: the one exact
//! selector the shell adds a chunk by and the brain reads and deletes it by. Only an Anthropic
//! paste's generation names are admitted, each role gets only its own calls, and every refusal
//! comes before any item call.

use std::ffi::c_void;
use std::ptr;

use kumochi_protocol::constants::{
    CREDENTIAL_CHUNK_SIZE, CREDENTIAL_GENERATION_SEGMENT, CREDENTIAL_SERVICE,
};
use kumochi_protocol::message::ANTHROPIC_KEY_BYTES;
use objc2_core_foundation::{
    CFAllocator, CFAllocatorContext, CFData, CFIndex, CFOptionFlags, CFRetained, CFString, CFType,
};
use objc2_security::{SecItemAdd, SecItemDelete, errSecAllocate};
use zeroize::Zeroizing;

use super::instance::{
    ItemError, ItemQuery, Op, Role, copy, entitled_group, keys, protected, selector, status,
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

/// A no-copy `CFData` over Kumochi's own zeroizing copy of `bytes`, wiped and freed when
/// `CoreFoundation` releases the view. Security's own copies are beyond reach.
fn wiped_view(bytes: &[u8]) -> Result<CFRetained<CFData>, ItemError> {
    let len = CFIndex::try_from(bytes.len()).map_err(|_| ItemError::Ineligible)?;
    let info = Box::into_raw(Box::new(Zeroizing::new(bytes.to_vec())));
    // SAFETY: `info` is this function's live, unaliased Box; the pointer is taken after the move,
    // so the view's bytes come from the allocation the allocator will own.
    let backing = unsafe { &*info };
    let start = backing.as_ptr();
    let mut context = CFAllocatorContext {
        version: 0,
        info: info.cast(),
        retain: None,
        release: Some(release_backing),
        copyDescription: None,
        allocate: Some(allocate_nothing),
        reallocate: None,
        deallocate: Some(deallocate_nothing),
        preferredSize: None,
    };
    // SAFETY: the context is fully initialized; the allocator copies it and owns `info`, which
    // its release callback frees once.
    let Some(owner) = (unsafe { CFAllocator::new(None, &raw mut context) }) else {
        // SAFETY: no allocator was created, so `info` is still this function's Box.
        drop(unsafe { Box::from_raw(info) });
        return Err(ItemError::Failed(errSecAllocate));
    };
    // SAFETY: the bytes live until `owner` is released, and the view retains `owner` for as long
    // as the view exists.
    unsafe { CFData::with_bytes_no_copy(None, start, len, Some(&owner)) }
        .ok_or(ItemError::Failed(errSecAllocate))
}

#[cfg(test)]
thread_local! {
    /// How many view backings this thread released, for the tests.
    static RELEASED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Wipes and frees the view's backing when its allocator is released: the only owner of that Box.
unsafe extern "C-unwind" fn release_backing(info: *const c_void) {
    // SAFETY: `info` is the Box `wiped_view` gave this allocator, released exactly once.
    drop(unsafe { Box::from_raw(info.cast_mut().cast::<Zeroizing<Vec<u8>>>()) });
    #[cfg(test)]
    RELEASED.with(|released| released.set(released.get() + 1));
}

/// The view's allocator never allocates; it only owns the backing.
unsafe extern "C-unwind" fn allocate_nothing(
    _: CFIndex,
    _: CFOptionFlags,
    _: *mut c_void,
) -> *mut c_void {
    ptr::null_mut()
}

/// The backing is freed by the release callback, not per deallocation.
unsafe extern "C-unwind" fn deallocate_nothing(_: *mut c_void, _: *mut c_void) {}

/// `account` if it names a chunk of a pasted Anthropic key's generation, in the canonical
/// `<service>/gen/anthropic/<32 lowercase hex>/<index>` form, and nothing else.
fn staged(account: &str) -> Result<CFRetained<CFString>, ItemError> {
    let prefix = format!("{CREDENTIAL_SERVICE}/{CREDENTIAL_GENERATION_SEGMENT}/anthropic/");
    let (generation, index) = account
        .strip_prefix(&prefix)
        .and_then(|rest| rest.split_once('/'))
        .ok_or(ItemError::Ineligible)?;
    let hex = generation.len() == 32
        && generation
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    let canonical = index
        .parse::<usize>()
        .is_ok_and(|parsed| parsed < CHUNKS && parsed.to_string() == index);
    if !hex || !canonical {
        return Err(ItemError::Ineligible);
    }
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

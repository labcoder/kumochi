//! What every data protection Keychain item in the instance group shares: this edition's
//! identifiers, per-role entitlement admission, the exact selector, the one copy, status mapping,
//! the protection check, Security's keys and the wiped no-copy view a value is handed over in.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use kumochi_protocol::constants::{AppleIds, ProductIdentity};
use objc2_core_foundation::{
    CFAllocator, CFAllocatorContext, CFArray, CFBoolean, CFData, CFDictionary, CFIndex,
    CFOptionFlags, CFRetained, CFString, CFType,
};
use objc2_security::{
    SecItemCopyMatching, SecTask, errSecAllocate, errSecInteractionNotAllowed, errSecItemNotFound,
    errSecMissingEntitlement, errSecSuccess, kSecAttrAccessGroup, kSecAttrAccessible,
    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    kSecAttrAccount, kSecAttrService, kSecAttrSynchronizable, kSecClass, kSecClassGenericPassword,
    kSecMatchLimit, kSecMatchLimitOne, kSecReturnAttributes, kSecReturnData,
    kSecUseAuthenticationUI, kSecUseDataProtectionKeychain, kSecValueData,
};
use zeroize::Zeroize as _;

/// A CFString-keyed Security query or attribute dictionary.
pub(super) type ItemQuery = CFRetained<CFDictionary<CFString, CFType>>;

/// Which signed process asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// The nested brain helper.
    Brain,
    /// The window app.
    Shell,
}

/// The kind of call a status came from, since not-found means something different to each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    /// An exact copy.
    Read,
    /// An add or an update.
    Write,
    /// An exact delete.
    Delete,
}

/// Why an item call refused. It carries a status code at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ItemError {
    /// An exact read found no item.
    #[error("the Keychain item is missing")]
    Missing,
    /// An exact delete found no item.
    #[error("the Keychain item is already absent")]
    Absent,
    /// The item can't be used now; this says nothing about screen state.
    #[error("the Keychain item is unavailable")]
    Unavailable,
    /// This edition has no item, or this process isn't entitled to its group.
    #[error("this process isn't admitted to the Keychain item")]
    NotAdmitted,
    /// The item isn't one protected item of the expected size, or its name isn't one.
    #[error("the Keychain item isn't the expected item")]
    Ineligible,
    /// Any other Security status.
    #[error("the Keychain item call failed (status {0})")]
    Failed(i32),
}

/// Maps a Security status from an `op` call.
///
/// # Errors
/// Every status but success.
pub(super) fn status(op: Op, code: i32) -> Result<(), ItemError> {
    let not_found = code == errSecItemNotFound;
    Err(match code {
        _ if code == errSecSuccess => return Ok(()),
        _ if not_found && op == Op::Read => ItemError::Missing,
        _ if not_found && op == Op::Delete => ItemError::Absent,
        _ if code == errSecInteractionNotAllowed => ItemError::Unavailable,
        _ if code == errSecMissingEntitlement => ItemError::NotAdmitted,
        other => ItemError::Failed(other),
    })
}

/// This edition's identifiers. Only Dev has an item until release packaging provisions one; Gate
/// never maps to either.
///
/// # Errors
/// `NotAdmitted` for every other edition.
pub fn instance_edition(identity: ProductIdentity) -> Result<AppleIds, ItemError> {
    if identity == ProductIdentity::DEV {
        Ok(AppleIds::DEV)
    } else {
        Err(ItemError::NotAdmitted)
    }
}

/// The admitted group: this process's own entitlements, checked as `role` before any item call.
/// Whether the OS honours them is proved only by a signed run, never by this check.
///
/// # Errors
/// `NotAdmitted` for another edition or claims that don't name the instance group.
pub(super) fn entitled_group(role: Role) -> Result<String, ItemError> {
    let ids = instance_edition(ProductIdentity::ACTIVE)?;
    // SAFETY: creates an owned task object for this process with the default allocator.
    let task = unsafe { SecTask::from_self(None) }.ok_or(ItemError::NotAdmitted)?;
    let claim = |name: &'static str| {
        let name = CFString::from_static_str(name);
        // SAFETY: a null error pointer is allowed; the result is an owned value or none.
        unsafe { task.value_for_entitlement(&name, ptr::null_mut()) }
    };
    let app_id = claim("com.apple.application-identifier");
    let groups = claim("keychain-access-groups");
    admitted_group(ids, role, app_id.as_deref(), groups.as_deref())
}

/// One exact generic password in `group`: data protection, never synchronized, no UI, and then
/// `extra`.
pub(super) fn selector(
    group: &str,
    service: &CFString,
    account: &CFString,
    extra: &[(&CFString, &CFType)],
) -> ItemQuery {
    let k = keys();
    let group = CFString::from_str(group);
    let mut pairs = vec![
        (k.class, k.generic_password.as_ref()),
        (k.group, group.as_ref()),
        (k.service, service.as_ref()),
        (k.account, account.as_ref()),
        (k.data_protection, k.yes),
        (k.synchronizable, k.no),
        (k.ui, k.ui_fail.as_ref()),
    ];
    pairs.extend_from_slice(extra);
    let (keys, values): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
    CFDictionary::from_slices(&keys, &values)
}

pub(super) fn copy(query: &ItemQuery) -> Result<CFRetained<CFType>, ItemError> {
    let mut result: *const CFType = ptr::null();
    // SAFETY: the query is a live CFString-keyed dictionary; result is a writable out pointer.
    let code = unsafe { SecItemCopyMatching(query.as_opaque(), &raw mut result) };
    status(Op::Read, code)?;
    let result = NonNull::new(result.cast_mut()).ok_or(ItemError::Ineligible)?;
    // SAFETY: a successful copy returns one owned reference, released once by this owner.
    Ok(unsafe { CFRetained::from_raw(result) })
}

/// The instance group `role` may use: its application identifier, split at its first dot, must be
/// exactly `P.<role's id>` with `P` non-empty and no wildcard, and its access groups an array of
/// strings that holds `P.<instance group>`.
fn admitted_group(
    ids: AppleIds,
    role: Role,
    app_id: Option<&CFType>,
    groups: Option<&CFType>,
) -> Result<String, ItemError> {
    let own = match role {
        Role::Brain => ids.brain,
        Role::Shell => ids.shell,
    };
    let app_id = app_id
        .and_then(CFType::downcast_ref::<CFString>)
        .ok_or(ItemError::NotAdmitted)?
        .to_string();
    let (prefix, id) = app_id.split_once('.').ok_or(ItemError::NotAdmitted)?;
    if prefix.is_empty() || prefix.contains('*') || id != own {
        return Err(ItemError::NotAdmitted);
    }
    let group = format!("{prefix}.{}", ids.instance_group);
    let groups = groups
        .and_then(CFType::downcast_ref::<CFArray>)
        .ok_or(ItemError::NotAdmitted)?;
    // SAFETY: callers pass only this process's entitlement value, a property list whose arrays
    // hold CoreFoundation objects alone, or a test's typed array of CoreFoundation objects.
    let groups = unsafe { groups.cast_unchecked::<CFType>() };
    let mut found = false;
    for entry in groups {
        let entry = entry
            .downcast_ref::<CFString>()
            .ok_or(ItemError::NotAdmitted)?;
        found |= entry.to_string() == group;
    }
    found.then_some(group).ok_or(ItemError::NotAdmitted)
}

/// An item's attributes when its accessibility is exactly `class`. Security returns an access
/// control (`accc`) on plain items too, so one isn't refused. Under `UIFail` an item whose access
/// control asks for user presence can't hand back its data (`Unavailable`); an attributes-only
/// inspect still passes it.
pub(super) fn protected<'a>(
    item: &'a CFType,
    class: &CFString,
) -> Result<&'a CFDictionary<CFString, CFType>, ItemError> {
    let item = item
        .downcast_ref::<CFDictionary>()
        .ok_or(ItemError::Ineligible)?;
    // SAFETY: Security returns attribute dictionaries keyed by CFString, with CoreFoundation values.
    let item = unsafe { item.cast_unchecked::<CFString, CFType>() };
    item.get(keys().accessible)
        .is_some_and(|found| *found == *class.as_ref())
        .then_some(item)
        .ok_or(ItemError::Ineligible)
}

/// A no-copy `CFData` over Kumochi's own zeroizing copy of `bytes`, wiped and freed when
/// `CoreFoundation` releases the view. Security's own copies are beyond reach.
///
/// # Errors
/// `Ineligible` past `CFIndex`, and `Failed` when CoreFoundation can't make the view.
pub fn wiped_view(bytes: &[u8]) -> Result<CFRetained<CFData>, ItemError> {
    let len = CFIndex::try_from(bytes.len()).map_err(|_| ItemError::Ineligible)?;
    let info = Box::into_raw(Box::new(bytes.to_vec()));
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
        // SAFETY: no allocator took `info`, so this is its one release.
        unsafe { release_backing(info.cast()) };
        return Err(ItemError::Failed(errSecAllocate));
    };
    // SAFETY: the bytes live until `owner` is released, and the view retains `owner` for as long
    // as the view exists.
    unsafe { CFData::with_bytes_no_copy(None, start, len, Some(&owner)) }
        .ok_or(ItemError::Failed(errSecAllocate))
}

#[cfg(test)]
thread_local! {
    /// How many view backings this thread released, and how many of those were all zero once
    /// wiped, for the tests.
    pub(super) static RELEASED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static WIPED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Wipes and frees the view's backing when its allocator is released: the only owner of that Box.
unsafe extern "C-unwind" fn release_backing(info: *const c_void) {
    // SAFETY: `info` is the Box `wiped_view` gave this allocator, released exactly once.
    let mut backing = unsafe { Box::from_raw(info.cast_mut().cast::<Vec<u8>>()) };
    backing.as_mut_slice().zeroize();
    #[cfg(test)]
    if backing.iter().all(|byte| *byte == 0) {
        WIPED.set(WIPED.get() + 1);
    }
    drop(backing);
    #[cfg(test)]
    RELEASED.set(RELEASED.get() + 1);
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

macro_rules! constant {
    ($name:path) => {
        // SAFETY: reads one immutable Security framework constant that the loader initialized.
        unsafe { $name }
    };
}
#[cfg(test)]
pub(super) use constant;

/// The Security framework's keys and values this item uses.
pub(super) struct Keys {
    pub(super) class: &'static CFString,
    pub(super) generic_password: &'static CFString,
    pub(super) group: &'static CFString,
    pub(super) service: &'static CFString,
    pub(super) account: &'static CFString,
    pub(super) data_protection: &'static CFString,
    pub(super) synchronizable: &'static CFString,
    pub(super) ui: &'static CFString,
    pub(super) ui_fail: &'static CFString,
    pub(super) accessible: &'static CFString,
    pub(super) protection: &'static CFString,
    pub(super) when_unlocked: &'static CFString,
    pub(super) value: &'static CFString,
    pub(super) return_data: &'static CFString,
    pub(super) return_attributes: &'static CFString,
    pub(super) match_limit: &'static CFString,
    pub(super) one: &'static CFType,
    pub(super) yes: &'static CFType,
    pub(super) no: &'static CFType,
}

pub(super) fn keys() -> Keys {
    #[expect(
        deprecated,
        reason = "its replacement needs LocalAuthentication, which this item must not link"
    )]
    let ui_fail = constant!(objc2_security::kSecUseAuthenticationUIFail);
    Keys {
        class: constant!(kSecClass),
        generic_password: constant!(kSecClassGenericPassword),
        group: constant!(kSecAttrAccessGroup),
        service: constant!(kSecAttrService),
        account: constant!(kSecAttrAccount),
        data_protection: constant!(kSecUseDataProtectionKeychain),
        synchronizable: constant!(kSecAttrSynchronizable),
        ui: constant!(kSecUseAuthenticationUI),
        ui_fail,
        accessible: constant!(kSecAttrAccessible),
        protection: constant!(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly),
        when_unlocked: constant!(kSecAttrAccessibleWhenUnlockedThisDeviceOnly),
        value: constant!(kSecValueData),
        return_data: constant!(kSecReturnData),
        return_attributes: constant!(kSecReturnAttributes),
        match_limit: constant!(kSecMatchLimit),
        one: constant!(kSecMatchLimitOne).as_ref(),
        yes: CFBoolean::new(true).as_ref(),
        no: CFBoolean::new(false).as_ref(),
    }
}

#[cfg(test)]
mod tests;

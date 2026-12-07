//! The instance capability's data protection Keychain item: its exact selector, decoding, the
//! one read and, for the brain alone, its three writes.

use std::ptr;

use kumochi_protocol::constants::{INSTANCE_ACCOUNT, INSTANCE_SERVICE};
use objc2_core_foundation::{CFData, CFDictionary, CFString, CFType};
use objc2_security::{SecItemAdd, SecItemDelete, SecItemUpdate, errSecDuplicateItem};

use super::item::{
    ItemError, ItemQuery, Op, Role, copy, entitled_group, keys, protected, selector, status,
    wiped_view,
};

/// The capability's exact length.
pub const INSTANCE_LEN: usize = 32;

/// The item as one admitted process sees it: its exact selector in the provisioned group.
pub struct InstanceItem {
    group: String,
}

impl std::fmt::Debug for InstanceItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InstanceItem(..)")
    }
}

/// The brain's view of the item, its only writer.
#[derive(Debug)]
pub struct InstanceWriter(InstanceItem);

/// Whether an add made the item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    /// The add made the item.
    Fresh,
    /// An item was already there, and the add changed nothing.
    Duplicate,
}

impl InstanceItem {
    /// Admits this process as `role` from its own entitlements, before any item call. Whether the
    /// OS honours them is proved only by a signed run, never by this check.
    ///
    /// # Errors
    /// `NotAdmitted` for another edition or claims that don't name the instance group.
    pub fn admit(role: Role) -> Result<Self, ItemError> {
        entitled_group(role).map(|group| Self { group })
    }

    /// Inspects an existing item's attributes, without its data.
    ///
    /// # Errors
    /// Status refusals, and `Ineligible` for anything but a protected item.
    pub fn inspect(&self) -> Result<(), ItemError> {
        let item = copy(&self.inspect_query())?;
        protection(&item).map(drop)
    }

    /// Reads the item back into `into`, which only a protected 32-byte value fills.
    ///
    /// # Errors
    /// Status refusals, and `Ineligible` for anything but that value.
    pub fn read(&self, into: &mut [u8; INSTANCE_LEN]) -> Result<(), ItemError> {
        let item = copy(&self.read_query())?;
        readback(&item, into)
    }

    /// `SecItemAdd`'s attributes: the selector, no UI, this device after first unlock, the value.
    fn add_attributes(&self, value: &CFData) -> ItemQuery {
        let k = keys();
        self.query(&[(k.accessible, k.protection.as_ref()), (k.value, value)])
    }

    /// The exact item, with no UI, for `SecItemUpdate`'s query and `SecItemDelete`.
    fn exact(&self) -> ItemQuery {
        self.query(&[])
    }

    /// `SecItemUpdate`'s changes: the value alone, never the item's key or protection.
    fn update_payload(value: &CFData) -> ItemQuery {
        CFDictionary::from_slices(&[keys().value], &[value.as_ref()])
    }

    fn inspect_query(&self) -> ItemQuery {
        let k = keys();
        self.query(&[(k.return_attributes, k.yes), (k.match_limit, k.one)])
    }

    fn read_query(&self) -> ItemQuery {
        let k = keys();
        self.query(&[
            (k.return_data, k.yes),
            (k.return_attributes, k.yes),
            (k.match_limit, k.one),
        ])
    }

    fn query(&self, extra: &[(&CFString, &CFType)]) -> ItemQuery {
        let service = CFString::from_static_str(INSTANCE_SERVICE);
        let account = CFString::from_static_str(INSTANCE_ACCOUNT);
        selector(&self.group, &service, &account, extra)
    }
}

impl InstanceWriter {
    /// Admits this process as the brain, as [`InstanceItem::admit`] does.
    ///
    /// # Errors
    /// `NotAdmitted` for another edition or claims that don't name the instance group.
    pub fn admit() -> Result<Self, ItemError> {
        InstanceItem::admit(Role::Brain).map(Self)
    }

    /// Adds the item holding `key`, and never replaces one already there.
    ///
    /// # Errors
    /// Status refusals, and `Failed` when the value's view can't be made.
    pub fn add(&self, key: &[u8; INSTANCE_LEN]) -> Result<Added, ItemError> {
        let value = wiped_view(key)?;
        let attributes = self.0.add_attributes(&value);
        // SAFETY: the attributes are a live CFString-keyed dictionary; no result is requested.
        let code = unsafe { SecItemAdd(attributes.as_opaque(), ptr::null_mut()) };
        if code == errSecDuplicateItem {
            return Ok(Added::Duplicate);
        }
        status(Op::Write, code).map(|()| Added::Fresh)
    }

    /// Replaces the existing item's value with `key`.
    ///
    /// # Errors
    /// Status refusals, and `Failed` when the value's view can't be made.
    pub fn update(&self, key: &[u8; INSTANCE_LEN]) -> Result<(), ItemError> {
        let value = wiped_view(key)?;
        let query = self.0.exact();
        let payload = InstanceItem::update_payload(&value);
        // SAFETY: the query and payload are live CFString-keyed dictionaries for this call.
        let code = unsafe { SecItemUpdate(query.as_opaque(), payload.as_opaque()) };
        status(Op::Write, code)
    }

    /// Deletes the exact item.
    ///
    /// # Errors
    /// Status refusals; `Absent` when there was none.
    pub fn delete(&self) -> Result<(), ItemError> {
        let query = self.0.exact();
        // SAFETY: the query is a live CFString-keyed dictionary naming one exact item.
        let code = unsafe { SecItemDelete(query.as_opaque()) };
        status(Op::Delete, code)
    }

    /// The item as any admitted role reads it.
    #[must_use]
    pub fn item(&self) -> &InstanceItem {
        &self.0
    }
}

/// The instance item's protection check, for inspection and readback: exactly this device after
/// first unlock.
pub(super) fn protection(item: &CFType) -> Result<&CFDictionary<CFString, CFType>, ItemError> {
    protected(item, keys().protection)
}

/// Copies a protected item's 32-byte value into `into`, and nothing on any refusal.
pub(super) fn readback(item: &CFType, into: &mut [u8; INSTANCE_LEN]) -> Result<(), ItemError> {
    let value = protection(item)?
        .get(keys().value)
        .and_then(|value| value.downcast::<CFData>().ok())
        .ok_or(ItemError::Ineligible)?;
    // SAFETY: this immutable CFData is retained for as long as the slice is read.
    let bytes = unsafe { value.as_bytes_unchecked() };
    let bytes = <&[u8; INSTANCE_LEN]>::try_from(bytes).map_err(|_| ItemError::Ineligible)?;
    into.copy_from_slice(bytes);
    Ok(())
}

#[cfg(test)]
mod tests;

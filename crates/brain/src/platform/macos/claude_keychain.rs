//! Claude Code's sign-in entries in the person's file keychains: whether one exact name is
//! there, and its deletion. Nothing here reads an entry's secret, lists entries, matches a
//! pattern or prompts.
//!
//! Claude Code saves its sign-in through Apple's `security` tool, so into a file keychain. The
//! calls for those are deprecated and have no successor: `SecItemDelete` leaves such an entry in
//! place when its access list names other programs.
#![expect(
    deprecated,
    reason = "the file keychain Claude Code's sign-in is in has no other API"
)]

use std::ffi::c_char;
use std::ptr::{self, NonNull};
use std::sync::Mutex;

use objc2_core_foundation::{CFRetained, CFType};
use objc2_security::{
    SecKeychain, SecKeychainItem, SecKeychainStatus, errSecItemNotFound, errSecSuccess,
    kSecReadPermStatus, kSecUnlockStateStatus, kSecWritePermStatus,
};

use crate::engines::claude_code::policy::KeychainName;
use crate::platform::claude::{Keychain, KeychainRefused};

/// Whether keychain prompts are allowed is one setting for the whole process, so one caller at
/// a time turns it off and puts it back.
static PROMPTS: Mutex<()> = Mutex::new(());

fn done(status: i32) -> Result<(), KeychainRefused> {
    if status == errSecSuccess {
        Ok(())
    } else {
        Err(KeychainRefused)
    }
}

/// Keychain prompts off until dropped, then as they were before.
struct NoPrompt<'a> {
    allowed: bool,
    _one: std::sync::MutexGuard<'a, ()>,
}

impl NoPrompt<'_> {
    fn begin() -> Result<Self, KeychainRefused> {
        let one = PROMPTS.lock().map_err(|_| KeychainRefused)?;
        let mut allowed = 0u8;
        // SAFETY: the out pointer is a live, writable Boolean.
        done(unsafe { SecKeychain::user_interaction_allowed(NonNull::from(&mut allowed)) })?;
        // SAFETY: sets this process's own flag and takes no pointer.
        done(unsafe { SecKeychain::set_user_interaction_allowed(false) })?;
        Ok(Self {
            allowed: allowed != 0,
            _one: one,
        })
    }
}

impl Drop for NoPrompt<'_> {
    fn drop(&mut self) {
        // SAFETY: sets this process's own flag and takes no pointer.
        if unsafe { SecKeychain::set_user_interaction_allowed(self.allowed) } != errSecSuccess {
            tracing::warn!("keychain prompts could not be put back as they were");
        }
    }
}

/// The person's keychains, asked anew at each call.
#[derive(Debug)]
pub(crate) struct Login;

/// More entries of one name than a sign-in could leave. A deletion still finding one after as
/// many is refused rather than repeated without end.
const MOST: usize = 8;

impl Keychain for Login {
    fn present(&self, name: &KeychainName) -> Result<bool, KeychainRefused> {
        let _quiet = NoPrompt::begin()?;
        let default = ready(READ)?;
        Ok(anywhere(&default, name.as_str())?.is_some())
    }

    /// Each entry of the name goes, wherever it is and whatever its account, until none is
    /// found.
    fn delete(&self, name: &KeychainName) -> Result<(), KeychainRefused> {
        let _quiet = NoPrompt::begin()?;
        let default = ready(READ | kSecWritePermStatus)?;
        for _ in 0..MOST {
            let Some(entry) = anywhere(&default, name.as_str())? else {
                return Ok(());
            };
            // SAFETY: the reference is the live entry just found by its exact name.
            done(unsafe { entry.delete() })?;
        }
        Err(KeychainRefused)
    }
}

/// An unlocked keychain that can be read.
const READ: SecKeychainStatus = kSecUnlockStateStatus | kSecReadPermStatus;

/// The person's default keychain, their login keychain unless they chose another, refused
/// unless it is there with all of `needs`. Only after this is "item not found" taken for absent:
/// a search skips a keychain it can't open, and a new sign-in is saved in this one.
fn ready(needs: SecKeychainStatus) -> Result<CFRetained<SecKeychain>, KeychainRefused> {
    let mut keychain: *mut SecKeychain = ptr::null_mut();
    // SAFETY: the out pointer is live and writable.
    done(unsafe { SecKeychain::copy_default(NonNull::from(&mut keychain)) })?;
    let keychain = NonNull::new(keychain).ok_or(KeychainRefused)?;
    // SAFETY: a successful copy returned one owned reference, released once by this owner.
    let keychain = unsafe { CFRetained::from_raw(keychain) };
    let mut status: SecKeychainStatus = 0;
    // SAFETY: the keychain is live and the out pointer writable.
    done(unsafe { SecKeychain::status(Some(&keychain), NonNull::from(&mut status)) })?;
    if status & needs == needs {
        Ok(keychain)
    } else {
        Err(KeychainRefused)
    }
}

/// An entry of the name in the keychains on the person's search list or, with none there, in
/// `default`, which need not be on that list. Claude Code saves through Apple's `security`
/// tool, which adds to the default keychain and later finds the entry in any keychain on the
/// list. It is absent only when both say "item not found".
fn anywhere(
    default: &SecKeychain,
    service: &str,
) -> Result<Option<CFRetained<SecKeychainItem>>, KeychainRefused> {
    match find(None, service)? {
        None => find(Some(default), service),
        found => Ok(found),
    }
}

/// The generic password whose service is exactly `service`, whatever its account, as a
/// reference with none of its data: in `within`, or with none given in the keychains on the
/// person's search list. Only "item not found" is none; every other answer is a refusal.
fn find(
    within: Option<&SecKeychain>,
    service: &str,
) -> Result<Option<CFRetained<SecKeychainItem>>, KeychainRefused> {
    let length = u32::try_from(service.len()).map_err(|_| KeychainRefused)?;
    let within: Option<&CFType> = within.map(AsRef::as_ref);
    let mut entry: *mut SecKeychainItem = ptr::null_mut();
    // SAFETY: the service name is `length` live bytes, no account is matched, the null
    // length and data pointers ask for no secret, and the entry's out pointer is writable.
    let found = unsafe {
        SecKeychain::find_generic_password(
            within,
            length,
            service.as_ptr().cast::<c_char>(),
            0,
            ptr::null(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut entry,
        )
    };
    if found == errSecItemNotFound {
        return Ok(None);
    }
    done(found)?;
    let entry = NonNull::new(entry).ok_or(KeychainRefused)?;
    // SAFETY: a successful find returned one owned reference, released once by this owner.
    Ok(Some(unsafe { CFRetained::from_raw(entry) }))
}

#[cfg(test)]
mod tests;

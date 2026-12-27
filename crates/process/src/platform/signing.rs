use core_foundation::{
    base::{CFType, CFTypeRef, TCFType as _},
    data::CFData,
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::CFStringRef,
};
use security_framework::os::macos::code_signing::{SecCode, SecStaticCode};

#[cfg(test)]
mod tests;

const DYNAMIC: u32 = 1 << 3;

// SAFETY: SecCode.h declares these constant CFString keys and a retained dictionary output.
unsafe extern "C" {
    static kSecCodeInfoEntitlementsDict: CFStringRef;
    static kSecCodeInfoFlags: CFStringRef;
    static kSecCodeInfoStatus: CFStringRef;
    static kSecCodeInfoUnique: CFStringRef;
    fn SecCodeCopySigningInformation(
        code: CFTypeRef,
        flags: u32,
        info: *mut CFDictionaryRef,
    ) -> i32;
}

/// Signing fields for code the caller has already validated against its own requirement.
pub struct SigningInfo(CFDictionary<CFType, CFType>);

impl std::fmt::Debug for SigningInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigningInfo").finish_non_exhaustive()
    }
}

impl SigningInfo {
    /// Signed fields of a running process, not its dynamic status.
    #[must_use]
    pub fn running(code: &SecCode) -> Option<Self> {
        Self::information(code.as_CFTypeRef(), 0)
    }

    /// Signed fields of a sealed image.
    #[must_use]
    pub fn sealed(code: &SecStaticCode) -> Option<Self> {
        Self::information(code.as_CFTypeRef(), 0)
    }

    /// The live process status, distinct from its signed code directory flags.
    #[must_use]
    pub fn status(code: &SecCode) -> Option<i64> {
        let info = Self::information(code.as_CFTypeRef(), DYNAMIC)?;
        // SAFETY: Security's constant key is valid for the life of the process.
        info.number(unsafe { kSecCodeInfoStatus })
    }

    /// Signed code directory flags.
    #[must_use]
    pub fn flags(&self) -> Option<i64> {
        // SAFETY: Security's constant key is valid for the life of the process.
        self.number(unsafe { kSecCodeInfoFlags })
    }

    /// Code directory hash for the selected architecture.
    #[must_use]
    pub fn unique(&self) -> Option<CFData> {
        // SAFETY: Security's constant key is valid for the life of the process.
        let key = unsafe { kSecCodeInfoUnique };
        self.0.find(key.cast())?.downcast()
    }

    /// The complete signed entitlement dictionary, without filtering grants.
    #[must_use]
    pub fn entitlements(&self) -> Option<CFDictionary> {
        // SAFETY: Security's constant key is valid for the life of the process.
        let key = unsafe { kSecCodeInfoEntitlementsDict };
        self.0.find(key.cast())?.downcast()
    }

    fn information(code: CFTypeRef, fields: u32) -> Option<Self> {
        let mut info = std::ptr::null();
        // SAFETY: callers hold a SecCode or SecStaticCode for this call and info is writable.
        let result = unsafe { SecCodeCopySigningInformation(code, fields, &raw mut info) };
        if result != 0 || info.is_null() {
            return None;
        }
        // SAFETY: successful Copy returned a retained dictionary of CF keys and values.
        Some(Self(unsafe { CFDictionary::wrap_under_create_rule(info) }))
    }

    fn number(&self, key: CFStringRef) -> Option<i64> {
        self.0.find(key.cast())?.downcast::<CFNumber>()?.to_i64()
    }
}

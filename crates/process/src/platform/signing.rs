use core_foundation::{
    base::{CFType, CFTypeRef, TCFType as _},
    boolean::CFBoolean,
    data::CFData,
    dictionary::{CFDictionary, CFDictionaryRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use security_framework::os::macos::code_signing::{Flags, GuestAttributes, SecCode, SecStaticCode};

#[cfg(test)]
mod tests;

const SIGNING: u32 = 1 << 1;
const DYNAMIC: u32 = 1 << 3;

/// Entitlement required on both the task and the signed image.
pub const APP_SANDBOX: &str = "com.apple.security.app-sandbox";

/// Apple Development certificate chain, independent of team and product.
pub const APPLE_DEVELOPMENT: &str = "anchor apple generic and \
    certificate 1[field.1.2.840.113635.100.6.2.1] exists and \
    certificate leaf[field.1.2.840.113635.100.6.1.12] exists";

const DEVELOPER_ID_APPLICATION: &str = "anchor apple generic and \
    certificate 1[field.1.2.840.113635.100.6.2.6] exists and \
    certificate leaf[field.1.2.840.113635.100.6.1.13] exists";

/// The one certificate chain both sides of a launch must satisfy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleSigner {
    /// Apple Development.
    Development,
    /// Developer ID Application, not Installer.
    DeveloperIdApplication,
}

// SAFETY: SecCode.h declares these constant CFString keys and a retained dictionary output.
unsafe extern "C" {
    static kSecCodeInfoEntitlementsDict: CFStringRef;
    static kSecCodeInfoFlags: CFStringRef;
    static kSecCodeInfoStatus: CFStringRef;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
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
    /// A live, hardened child signed by this process's team and certificate class.
    /// The caller must hold the unreaped child throughout the check.
    #[must_use]
    pub fn signed_child(pid: i32, signer: AppleSigner, shell: &str, child: &str) -> Option<Self> {
        let own = SecCode::for_self(Flags::NONE).ok()?;
        let info = Self::information(own.as_CFTypeRef(), SIGNING)?;
        // SAFETY: Security's immutable key lives for the life of the process.
        let key = unsafe { kSecCodeInfoTeamIdentifier };
        let team = info.0.find(key.cast())?.downcast::<CFString>()?.to_string();
        let mut attrs = GuestAttributes::new();
        attrs.set_pid(pid);
        let guest = SecCode::copy_guest_with_attribues(None, &attrs, Flags::NONE).ok()?;
        for (code, id) in [(&own, shell), (&guest, child)] {
            let requirement = signer.requirement(&team, id)?.parse().ok()?;
            code.check_validity(Flags::NO_NETWORK_ACCESS, &requirement)
                .ok()?;
            if !Self::valid_status(Self::status(code)?) {
                return None;
            }
        }
        let info = Self::running(&guest)?;
        (info.flags()? == 0x1_0000).then_some(info)
    }

    /// Valid and not debugged, independently of the signed code directory flags.
    #[must_use]
    pub fn valid_status(status: i64) -> bool {
        const VALID: i64 = 1;
        const DEBUGGED: i64 = 0x1000_0000;
        status & (VALID | DEBUGGED) == VALID
    }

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

impl AppleSigner {
    /// The same code requirement for a signed bundle and for a running process.
    #[must_use]
    pub fn requirement(self, team: &str, id: &str) -> Option<String> {
        let team_char = |c: u8| c.is_ascii_uppercase() || c.is_ascii_digit();
        let id_char = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.');
        if team.len() != 10
            || !team.bytes().all(team_char)
            || id.is_empty()
            || !id.bytes().all(id_char)
        {
            return None;
        }
        let chain = match self {
            Self::Development => APPLE_DEVELOPMENT,
            Self::DeveloperIdApplication => DEVELOPER_ID_APPLICATION,
        };
        Some(format!(
            r#"{chain} and certificate leaf[subject.OU] = "{team}" and identifier "{id}""#
        ))
    }
}

/// The complete grants must consist of just the App Sandbox boolean.
#[must_use]
pub fn sandbox_only(grants: &CFDictionary) -> bool {
    let expected =
        CFDictionary::from_CFType_pairs(&[(CFString::new(APP_SANDBOX), CFBoolean::true_value())]);
    expected.as_CFType() == grants.as_CFType()
}

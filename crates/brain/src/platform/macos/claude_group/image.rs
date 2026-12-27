use std::ffi::c_void;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;

use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::CFStringRef;
use core_foundation::url::CFURL;
use rustix::fs::{Mode, OFlags, fstat, open};
use rustix::process::Pid;
use security_framework::os::macos::code_signing::{
    Flags, GuestAttributes, SecCode, SecRequirement, SecStaticCode,
};

use super::super::leaf::parent_code::{AuditToken, guest};

pub(super) const VENDOR: &str = r#"anchor apple generic and identifier "com.anthropic.claude-code"
    and certificate 1[field.1.2.840.113635.100.6.2.6] exists
    and certificate leaf[field.1.2.840.113635.100.6.1.13] exists
    and certificate leaf[subject.OU] = "Q6L2SF6YDW""#;

// SAFETY: SecCode.h declares a borrowed CFString key and a retained dictionary result.
unsafe extern "C" {
    static kSecCodeInfoUnique: CFStringRef;
    fn SecCodeCopySigningInformation(
        code: *const c_void,
        flags: u32,
        result: *mut CFDictionaryRef,
    ) -> i32;
}

pub(super) struct Image {
    path: PathBuf,
    file: (libc::dev_t, libc::ino_t, i64, i64),
    pin: SecRequirement,
}

fn stamp(path: &Path) -> io::Result<(libc::dev_t, libc::ino_t, i64, i64)> {
    let flags = OFlags::NOFOLLOW_ANY | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = fstat(open(path, flags, Mode::empty())?)?;
    Ok((file.st_dev, file.st_ino, file.st_ctime, file.st_ctime_nsec))
}

impl Image {
    pub(super) fn discover(path: &Path) -> Option<Self> {
        Self::verify(path, VENDOR)
    }

    pub(super) fn verify(path: &Path, requirement: &str) -> Option<Self> {
        let file = stamp(path).ok()?;
        let url = CFURL::from_path(path, false)?;
        let code = SecStaticCode::from_path(&url, Flags::NONE).ok()?;
        code.check_validity(Flags::NO_NETWORK_ACCESS, &requirement.parse().ok()?)
            .ok()?;
        let pin = Self::pin(&code)?;
        (stamp(path).ok()? == file).then_some(Self {
            path: path.to_owned(),
            file,
            pin,
        })
    }

    pub(super) fn same_build(token: &AuditToken) -> bool {
        let Ok(own) = SecCode::for_self(Flags::NONE) else {
            return false;
        };
        let Some(pin) = Self::pin(&own) else {
            return false;
        };
        own.check_validity(Flags::NO_NETWORK_ACCESS, &pin).is_ok()
            && guest(token)
                .is_some_and(|peer| peer.check_validity(Flags::NO_NETWORK_ACCESS, &pin).is_ok())
    }

    fn pin(code: &impl TCFType) -> Option<SecRequirement> {
        if !code.instance_of::<SecCode>() && !code.instance_of::<SecStaticCode>() {
            return None;
        }
        let mut dict = ptr::null();
        // SAFETY: code is a live SecCode or SecStaticCode; dict receives one CFDictionaryRef.
        if unsafe { SecCodeCopySigningInformation(code.as_CFTypeRef(), 0, &raw mut dict) } != 0
            || dict.is_null()
        {
            return None;
        }
        // SAFETY: Copy transferred this dictionary of CF objects.
        let info = unsafe { CFDictionary::<CFType, CFType>::wrap_under_create_rule(dict) };
        // SAFETY: Security owns the immutable key for the lifetime of this process.
        let key = unsafe { kSecCodeInfoUnique };
        let digest = info.find(key.cast())?.downcast::<CFData>()?;
        let mut clause = String::from("cdhash H\"");
        for byte in digest.bytes() {
            write!(clause, "{byte:02x}").ok()?;
        }
        clause.push('"');
        clause.parse().ok()
    }

    pub(super) fn matches(&self, child: Pid) -> bool {
        let mut attrs = GuestAttributes::new();
        attrs.set_pid(child.as_raw_pid());
        SecCode::copy_guest_with_attribues(None, &attrs, Flags::NONE)
            .and_then(|guest| guest.check_validity(Flags::NO_NETWORK_ACCESS, &self.pin))
            .is_ok()
            && stamp(&self.path).ok() == Some(self.file)
    }
}

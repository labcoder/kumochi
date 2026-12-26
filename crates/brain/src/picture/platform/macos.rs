use std::io::{self, Write as _};
use std::path::Path;
use std::process::ExitCode;

use core_foundation::base::{CFType, CFTypeRef, TCFType as _};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};
use kumochi_protocol::constants::{AppleIds, ProductIdentity, SEAL_WORKER_ARG, SVG_WORKER_ARG};
use kumochi_svg_draw::Fonts;
use objc2_security::SecTask;
use rustix::process::{Resource, Rlimit, geteuid, getuid, setrlimit};
use security_framework::os::macos::code_signing::{Flags, SecCode};

#[cfg(all(debug_assertions, feature = "test-support"))]
#[path = "../../../tests/picture_worker/platform.rs"]
mod hosted;

const WRONG_SIGNATURE: u8 = 75;
const WRONG_GRANTS: u8 = 76;
const WRONG_CONTAINER: u8 = 77;
const WRONG_PROCESS_LIMIT: u8 = 78;
const SANDBOX: &str = "com.apple.security.app-sandbox";

// SAFETY: SecCode.h declares a constant key and a retained dictionary output.
unsafe extern "C" {
    static kSecCodeInfoEntitlementsDict: CFStringRef;
    fn SecCodeCopySigningInformation(
        code: CFTypeRef,
        flags: u32,
        info: *mut CFDictionaryRef,
    ) -> i32;
}

#[link(name = "Foundation", kind = "framework")]
// SAFETY: the returned NSString is toll-free bridged to CFString.
unsafe extern "C" {
    fn NSHomeDirectory() -> CFStringRef;
}

fn signed(id: &str) -> Option<SecCode> {
    let own = SecCode::for_self(Flags::NONE).ok()?;
    let requirement = format!("identifier \"{id}\"").parse().ok()?;
    own.check_validity(Flags::NO_NETWORK_ACCESS, &requirement)
        .ok()?;
    Some(own)
}

fn restricted(own: &SecCode) -> Option<()> {
    // SAFETY: create an owned task for this process using the default allocator.
    let task = unsafe { SecTask::from_self(None) }?;
    let key = objc2_core_foundation::CFString::from_static_str(SANDBOX);
    // SAFETY: this is our live task, the key is retained and no error object is requested.
    let active = unsafe { task.value_for_entitlement(&key, std::ptr::null_mut()) }?;
    if !active
        .downcast_ref::<objc2_core_foundation::CFBoolean>()?
        .value()
    {
        return None;
    }
    let mut info = std::ptr::null();
    // SAFETY: own holds our live code; info is a writable output pointer.
    let rc = unsafe { SecCodeCopySigningInformation(own.as_CFTypeRef(), 0, &raw mut info) };
    if rc != 0 || info.is_null() {
        return None;
    }
    // SAFETY: Copy returned a retained dictionary of CF keys and values.
    let info = unsafe { CFDictionary::<CFType, CFType>::wrap_under_create_rule(info) };
    // SAFETY: Security provides this immutable key for the lifetime of the process.
    let key = unsafe { kSecCodeInfoEntitlementsDict };
    let grants = info.find(key.cast())?.downcast::<CFDictionary>()?;
    sandbox_only(&grants).then_some(())
}

fn container_home(id: &str) -> bool {
    // SAFETY: Foundation returns this process's home, with no arguments.
    let home = unsafe { NSHomeDirectory() };
    if home.is_null() {
        return false;
    }
    // SAFETY: retain the borrowed, non-null string before using it.
    let home = unsafe { CFString::wrap_under_get_rule(home) };
    let container = Path::new("Library/Containers").join(id).join("Data");
    let home = home.to_string();
    let home = Path::new(&home);
    home.is_absolute() && home.ends_with(container)
}

fn sandbox_only(grants: &CFDictionary) -> bool {
    let expected =
        CFDictionary::from_CFType_pairs(&[(CFString::new(SANDBOX), CFBoolean::true_value())]);
    expected.as_CFType() == grants.as_CFType()
}

fn prevent_children() -> bool {
    if getuid().is_root() || geteuid().is_root() {
        return false;
    }
    let zero = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    if setrlimit(Resource::Nproc, zero).is_err() {
        return false;
    }
    let mut actual = libc::rlimit {
        rlim_cur: libc::RLIM_INFINITY,
        rlim_max: libc::RLIM_INFINITY,
    };
    // SAFETY: actual is writable; unlike rustix's infallible getter, check for a failed read.
    let result = unsafe { libc::getrlimit(libc::RLIMIT_NPROC, &raw mut actual) };
    result == 0 && actual.rlim_cur == 0 && actual.rlim_max == 0
}

pub(crate) fn run() -> ExitCode {
    let id = match ProductIdentity::ACTIVE {
        ProductIdentity::DEV => AppleIds::DEV.picture,
        ProductIdentity::RELEASE => AppleIds::RELEASE.picture,
        _ => return ExitCode::from(WRONG_SIGNATURE),
    };
    let Some(own) = signed(id) else {
        return ExitCode::from(WRONG_SIGNATURE);
    };
    if restricted(&own).is_none() {
        return ExitCode::from(WRONG_GRANTS);
    }
    if !container_home(id) {
        return ExitCode::from(WRONG_CONTAINER);
    }
    if !prevent_children() {
        return ExitCode::from(WRONG_PROCESS_LIMIT);
    }
    match serve() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

enum Request {
    Draw(Fonts),
    Seal,
}

fn serve() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let arg = args.next().ok_or(io::ErrorKind::InvalidInput)?;
    #[cfg(all(debug_assertions, feature = "test-support"))]
    if arg == hosted::CHECK {
        let folder = args.next().ok_or(io::ErrorKind::InvalidInput)?;
        let port = args
            .next()
            .and_then(|p| p.to_str()?.parse().ok())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let results = hosted::access(Path::new(&folder), port)?;
        serde_json::to_writer(io::stdout().lock(), &results)?;
        return Ok(());
    }
    if args.next().is_some() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let request = if arg == SVG_WORKER_ARG {
        let [text, mono] = ["Helvetica", "Menlo"]
            .map(|name| std::fs::read(format!("/System/Library/Fonts/{name}.ttc")));
        Request::Draw(
            Fonts::new([text?, mono?], "Helvetica", "Menlo").ok_or(io::ErrorKind::InvalidData)?,
        )
    } else if arg == SEAL_WORKER_ARG {
        Request::Seal
    } else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut out = io::stdout().lock();
    out.write_all(&[0])?;
    out.flush()?;
    let mut input = io::stdin().lock();
    match request {
        Request::Draw(fonts) => kumochi_svg_draw::exchange::serve(&mut input, &mut out, &fonts),
        Request::Seal => kumochi_attach_seal::worker::serve(&mut input, &mut out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_sandbox_without_inheritance_or_other_grants_is_admitted() {
        let sandbox = (CFString::new(SANDBOX), CFBoolean::true_value());
        let valid =
            |pairs: &[_]| sandbox_only(&CFDictionary::from_CFType_pairs(pairs).into_untyped());
        assert!(valid(std::slice::from_ref(&sandbox)));
        assert!(!valid(&[]));
        assert!(!valid(&[(
            CFString::new(SANDBOX),
            CFBoolean::false_value()
        )]));
        for extra in ["inherit", "network.client", "files.user-selected.read-only"] {
            let name = CFString::new(&format!("com.apple.security.{extra}"));
            assert!(!valid(&[sandbox.clone(), (name, CFBoolean::true_value())]));
        }
    }
}

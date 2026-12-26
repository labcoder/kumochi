#[cfg(all(debug_assertions, feature = "test-support"))]
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::process::ExitCode;

use core_foundation::base::TCFType as _;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use kumochi_process::SigningInfo;
use kumochi_protocol::constants::{AppleIds, ProductIdentity};
use kumochi_svg_draw::Fonts;
use objc2_security::SecTask;
use rustix::process::{Resource, Rlimit, geteuid, getuid, setrlimit};
use security_framework::os::macos::code_signing::{Flags, SecCode};

use super::entry::Picture;

#[cfg(all(debug_assertions, feature = "test-support"))]
#[path = "../../../tests/picture_worker/platform.rs"]
mod hosted;

const WRONG_SIGNATURE: u8 = 75;
const WRONG_GRANTS: u8 = 76;
const NOT_CONFINED: u8 = 77;
const WRONG_PROCESS_LIMIT: u8 = 78;
const SANDBOX: &str = "com.apple.security.app-sandbox";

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
    let grants = SigningInfo::running(own)?.entitlements()?;
    sandbox_only(&grants).then_some(())
}

fn confined() -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .is_err_and(|error| error.raw_os_error() == Some(libc::EPERM))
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

pub(crate) fn admit_picture() -> Result<(), ExitCode> {
    let id = match ProductIdentity::ACTIVE {
        ProductIdentity::DEV => AppleIds::DEV.picture,
        ProductIdentity::RELEASE => AppleIds::RELEASE.picture,
        _ => return Err(ExitCode::from(WRONG_SIGNATURE)),
    };
    let Some(own) = signed(id) else {
        return Err(ExitCode::from(WRONG_SIGNATURE));
    };
    if restricted(&own).is_none() {
        return Err(ExitCode::from(WRONG_GRANTS));
    }
    if !confined() {
        return Err(ExitCode::from(NOT_CONFINED));
    }
    if !prevent_children() {
        return Err(ExitCode::from(WRONG_PROCESS_LIMIT));
    }
    Ok(())
}

pub(crate) fn picture_fonts() -> Option<Fonts> {
    let [text, mono] = ["Helvetica", "Menlo"]
        .map(|name| std::fs::read(format!("/System/Library/Fonts/{name}.ttc")));
    Fonts::new([text.ok()?, mono.ok()?], "Helvetica", "Menlo")
}

pub(crate) fn run() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let arg = args.next();
    if let Some(role) = arg.as_deref().and_then(Picture::named)
        && args.next().is_none()
    {
        return role.run();
    }
    if let Err(status) = admit_picture() {
        return status;
    }
    #[cfg(all(debug_assertions, feature = "test-support"))]
    if let Some(arg) = arg
        && check(&arg, args).is_ok()
    {
        return ExitCode::SUCCESS;
    }
    ExitCode::FAILURE
}

#[cfg(all(debug_assertions, feature = "test-support"))]
fn check(
    arg: &std::ffi::OsStr,
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> io::Result<()> {
    if arg == hosted::CHECK {
        let folder = args.next().ok_or(io::ErrorKind::InvalidInput)?;
        let port = args
            .next()
            .and_then(|p| p.to_str()?.parse().ok())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mut results = hosted::access(std::path::Path::new(&folder), port)?;
        let one = Rlimit {
            current: Some(1),
            maximum: Some(1),
        };
        let raise = setrlimit(Resource::Nproc, one);
        results.insert(
            "raise",
            raise.err().map_or(0, rustix::io::Errno::raw_os_error),
        );
        serde_json::to_writer(io::stdout().lock(), &results)?;
        return Ok(());
    }
    Err(io::ErrorKind::InvalidInput.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_process_is_not_confined() {
        assert!(!confined());
    }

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

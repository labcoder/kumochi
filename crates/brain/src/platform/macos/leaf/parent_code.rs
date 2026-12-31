use std::ffi::c_void;
use std::io;
use std::os::fd::AsRawFd as _;
use std::os::unix::net::UnixStream;

use core_foundation::{base::TCFType as _, data::CFData};
use security_framework::os::macos::code_signing::{
    Flags, GuestAttributes, SecCode, SecRequirement,
};

// SAFETY: this declaration matches SecCode.h's C ABI; the output is a retained CF object.
unsafe extern "C" {
    fn SecCodeCopyDesignatedRequirement(
        code: *const c_void,
        flags: u32,
        requirement: *mut *mut c_void,
    ) -> i32;
}

#[derive(PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(in crate::platform::macos) struct AuditToken(pub(super) [u8; 32]);

impl AuditToken {
    pub(in crate::platform::macos) fn our_user(&self) -> bool {
        u32::from_ne_bytes(
            self.0[4..8]
                .try_into()
                .expect("the audit token's effective uid word"),
        ) == rustix::process::geteuid().as_raw()
    }

    pub(in crate::platform::macos) fn pid(&self) -> u32 {
        u32::from_ne_bytes(
            self.0[20..24]
                .try_into()
                .expect("the audit token's pid word"),
        )
    }

    pub(in crate::platform::macos) fn same_execution(&self, other: &Self) -> bool {
        self.pid() == other.pid() && self.0[28..32] == other.0[28..32]
    }
}

pub(in crate::platform::macos) fn peer(socket: &UnixStream) -> io::Result<AuditToken> {
    let mut token = [0; 32];
    let mut length = 32;
    // SAFETY: socket is open, token has space for the Darwin audit token and length is in/out.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &raw mut length,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if length != 32 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(AuditToken(token))
}

pub(in crate::platform::macos) fn code_matches(token: &AuditToken) -> bool {
    let Ok(own) = SecCode::for_self(Flags::NONE) else {
        return false;
    };
    let mut requirement = std::ptr::null_mut();
    // SAFETY: own is live; the out-pointer can hold the retained requirement.
    let status =
        unsafe { SecCodeCopyDesignatedRequirement(own.as_CFTypeRef(), 0, &raw mut requirement) };
    if status != 0 || requirement.is_null() {
        return false;
    }
    // SAFETY: a successful Copy transferred ownership of a non-null SecRequirement.
    let requirement = unsafe { SecRequirement::wrap_under_create_rule(requirement.cast()) };
    guest(token).is_some_and(|parent| {
        parent
            .check_validity(Flags::NO_NETWORK_ACCESS, &requirement)
            .is_ok()
    })
}

pub(in crate::platform::macos) fn guest(token: &AuditToken) -> Option<SecCode> {
    let token = CFData::from_buffer(&token.0);
    let mut guest = GuestAttributes::new();
    guest.set_audit_token(token.as_concrete_TypeRef());
    SecCode::copy_guest_with_attribues(None, &guest, Flags::NONE).ok()
}

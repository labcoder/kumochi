use std::io;
use std::os::windows::io::{AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{ERROR_NO_TOKEN, HANDLE, LUID};
use windows_sys::Win32::Security::Cryptography::{
    CRYPTPROTECTMEMORY_BLOCK_SIZE, CRYPTPROTECTMEMORY_SAME_LOGON, CryptProtectMemory,
    CryptUnprotectMemory,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_STATISTICS,
    TOKEN_USER, TokenStatistics, TokenUser,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken,
};
use zeroize::Zeroize as _;

use super::size_u32;

/// Evidence about the process checked at admission, not a key or a peer authenticator.
#[derive(Clone, Copy, Debug)]
pub struct SameLogon(());

impl SameLogon {
    /// Requires the same user SID and full logon ID. Retains neither token nor identifier.
    pub fn admit(peer: BorrowedHandle<'_>) -> Option<Self> {
        if !uses_process_token() {
            return None;
        }
        let mut local = User::default();
        let mut remote = User::default();
        // SAFETY: returns this process's pseudo-handle, which needs no close.
        let current = unsafe { GetCurrentProcess() };
        let ours = local.read(current)?;
        let theirs = remote.read(peer.as_raw_handle())?;
        // SAFETY: both successful TokenUser queries point into the still stationary user buffers.
        let same_user = unsafe { EqualSid(local.info.User.Sid, remote.info.User.Sid) };
        Self::checked(same_user, ours, theirs)
    }

    fn checked(same_user: i32, ours: LUID, theirs: LUID) -> Option<Self> {
        (same_user != 0 && ours.LowPart == theirs.LowPart && ours.HighPart == theirs.HighPart)
            .then_some(Self(()))
    }

    /// Protects in place for this logon, not exclusively for the admitted peer.
    ///
    /// # Errors
    /// Wipes the buffer if the calling thread, size or operation is refused.
    pub fn seal(self, body: &mut [u8]) -> io::Result<()> {
        transform(body, uses_process_token, |bytes, len| {
            // SAFETY: bytes is exclusively borrowed for the synchronous, block-sized operation.
            unsafe {
                CryptProtectMemory(
                    bytes.as_mut_ptr().cast(),
                    len,
                    CRYPTPROTECTMEMORY_SAME_LOGON,
                )
            }
        })
    }

    /// Opens in place. The caller must still verify the binding and contents.
    ///
    /// # Errors
    /// Wipes the buffer if the calling thread, size or operation is refused.
    pub fn open(self, body: &mut [u8]) -> io::Result<()> {
        transform(body, uses_process_token, |bytes, len| {
            // SAFETY: bytes is exclusively borrowed for the synchronous, block-sized operation.
            unsafe {
                CryptUnprotectMemory(
                    bytes.as_mut_ptr().cast(),
                    len,
                    CRYPTPROTECTMEMORY_SAME_LOGON,
                )
            }
        })
    }
}

fn transform(
    body: &mut [u8],
    primary: impl FnOnce() -> bool,
    apply: impl FnOnce(&mut [u8], u32) -> i32,
) -> io::Result<()> {
    if primary()
        && let Ok(len) = u32::try_from(body.len())
        && len != 0
        && len.is_multiple_of(CRYPTPROTECTMEMORY_BLOCK_SIZE)
        && apply(body, len) != 0
    {
        return Ok(());
    }
    body.zeroize();
    Err(io::ErrorKind::PermissionDenied.into())
}

fn uses_process_token() -> bool {
    // SAFETY: returns this thread's pseudo-handle, which needs no close.
    let current = unsafe { GetCurrentThread() };
    let mut token = null_mut();
    // SAFETY: current names this thread and token is writable. Never use a thread token.
    if unsafe { OpenThreadToken(current, TOKEN_QUERY, 1, &raw mut token) } == 0 {
        return io::Error::last_os_error().raw_os_error() == Some(ERROR_NO_TOKEN.cast_signed());
    }
    // SAFETY: successful OpenThreadToken transferred one owned handle.
    drop(unsafe { OwnedHandle::from_raw_handle(token) });
    false
}

#[expect(
    clippy::as_conversions,
    reason = "Win32's constant fits every Windows usize"
)]
const MAX_SID: usize = SECURITY_MAX_SID_SIZE as usize;

#[repr(C)]
struct User {
    info: TOKEN_USER,
    sid: [u8; MAX_SID],
}

impl Default for User {
    fn default() -> Self {
        Self {
            info: TOKEN_USER::default(),
            sid: [0; MAX_SID],
        }
    }
}

impl User {
    fn read(&mut self, process: HANDLE) -> Option<LUID> {
        let mut raw = null_mut();
        // SAFETY: process is borrowed for this call and raw is writable.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut raw) } == 0 {
            return None;
        }
        // SAFETY: successful OpenProcessToken transferred one owned handle.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut written = 0;
        let mut stats = TOKEN_STATISTICS::default();
        // SAFETY: stats and written are writable for the requested sizes.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenStatistics,
                (&raw mut stats).cast(),
                size_u32::<TOKEN_STATISTICS>(),
                &raw mut written,
            )
        } == 0
        {
            return None;
        }
        // SAFETY: the aligned TOKEN_USER includes storage for the largest SID; it stays in place.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                std::ptr::from_mut(self).cast(),
                size_u32::<Self>(),
                &raw mut written,
            )
        } == 0
        {
            return None;
        }
        Some(stats.AuthenticationId)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsHandle as _;

    #[test]
    fn a_different_user_or_either_half_of_the_logon_refuses_the_peer() {
        let id = LUID {
            HighPart: 7,
            LowPart: 9,
        };
        assert!(SameLogon::checked(0, id, id).is_none());
        assert!(SameLogon::checked(1, id, LUID { HighPart: 8, ..id }).is_none());
        assert!(SameLogon::checked(1, id, LUID { LowPart: 8, ..id }).is_none());
    }

    #[test]
    fn a_private_body_round_trips_in_place_and_bad_lengths_are_wiped() {
        let peer = super::super::open_process(
            std::process::id(),
            windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION,
        )
        .unwrap();
        let proof = SameLogon::admit(peer.as_handle()).unwrap();
        drop(peer);
        let mut body = [0xab; 2096];
        proof.seal(&mut body).unwrap();
        assert_ne!(body, [0xab; 2096]);
        proof.open(&mut body).unwrap();
        assert_eq!(body, [0xab; 2096]);
        assert!(proof.seal(&mut body[..2095]).is_err());
        assert_eq!(&body[..2095], &[0; 2095]);
        assert!(proof.open(&mut body[1..]).is_err());
        assert_eq!(body, [0; 2096]);
    }

    #[test]
    fn a_thread_token_refuses_admission_and_both_operations_even_for_self() {
        use windows_sys::Win32::Security::{ImpersonateSelf, RevertToSelf, SecurityImpersonation};

        std::thread::spawn(|| {
            let peer = super::super::open_process(
                std::process::id(),
                windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION,
            )
            .unwrap();
            let proof = SameLogon::admit(peer.as_handle()).unwrap();
            let mut sealed = [1; 16];
            proof.seal(&mut sealed).unwrap();
            let mut plain = [2; 16];
            // SAFETY: only this dedicated thread takes its own process's identity.
            assert_ne!(unsafe { ImpersonateSelf(SecurityImpersonation) }, 0);
            let refused = SameLogon::admit(peer.as_handle()).is_none();
            let seal = proof.seal(&mut plain);
            let open = proof.open(&mut sealed);
            // SAFETY: this thread just impersonated itself and had no prior thread token.
            assert_ne!(unsafe { RevertToSelf() }, 0);
            assert!(refused && seal.is_err() && open.is_err());
            assert_eq!(plain, [0; 16]);
            assert_eq!(sealed, [0; 16]);
            assert!(SameLogon::admit(peer.as_handle()).is_some());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn impersonation_skips_the_operation_and_a_failed_operation_wipes_its_output() {
        let mut body = [1; 16];
        assert!(transform(&mut body, || false, |_, _| panic!("impersonation")).is_err());
        assert_eq!(body, [0; 16]);
        assert!(
            transform(
                &mut body,
                || true,
                |bytes, _| {
                    bytes.fill(7);
                    0
                }
            )
            .is_err()
        );
        assert_eq!(body, [0; 16]);
    }
}

//! A plain second launch can set one bit, only in this Windows session and logon.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::ExitCode;
use std::sync::OnceLock;

use nsh_core::element::{cleanup, spawn};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{
    ACL_REVISION, AddAccessAllowedAce, GetTokenInformation, InitializeAcl, SE_DACL_PRESENT,
    SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, TOKEN_GROUPS, TOKEN_QUERY, TokenLogonSid,
};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcess, INFINITE, OpenEventW, OpenProcessToken,
    SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::HSTRING;

use super::{Refused, constants};

static EVENT: OnceLock<OwnedHandle> = OnceLock::new();

fn name() -> HSTRING {
    format!(r"Local\{}-open", constants::SHELL_LOCK).into()
}

pub(super) fn refused(
    reason: Refused,
    mut flags: impl Iterator,
    signal: impl FnOnce(),
) -> ExitCode {
    if reason == Refused::AnotherShell && flags.next().is_none() {
        signal();
    }
    reason.exit_code()
}

pub(super) fn signal() {
    // SAFETY: the name lives through the call; no inheritance.
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &name()) }) else {
        tracing::warn!("the running shell is not listening for opens");
        return;
    };
    // SAFETY: OpenEventW returned a new handle owned here.
    let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
    // SAFETY: Windows grants this only to a caller entitled to the foreground.
    if unsafe { AllowSetForegroundWindow(ASFW_ANY) }.is_err() {
        tracing::debug!("Windows kept the foreground");
    }
    set(&event);
}

fn set(event: &OwnedHandle) {
    // SAFETY: the event stays open for the call.
    if unsafe { SetEvent(HANDLE(event.as_raw_handle())) }.is_err() {
        tracing::warn!("couldn't signal the shell's open event");
    }
}

pub(super) fn prepare() {
    match create(&name()) {
        Ok(event) => EVENT.set(event).expect("one shell start"),
        Err(error) => tracing::warn!(%error, "couldn't create the shell's open event"),
    }
}

fn create(name: &HSTRING) -> io::Result<OwnedHandle> {
    // SAFETY: a pseudo-handle that needs no close.
    let process = unsafe { GetCurrentProcess() };
    let mut token = HANDLE::default();
    // SAFETY: the process is live and the output is writable.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) }?;
    // SAFETY: a new handle owned here.
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    // TOKEN_GROUPS with one SID, then an ACL with one ACE. Both fit in 128 bytes.
    let mut buffer = [0_u64; 16];
    let mut written = 0;
    // SAFETY: an aligned, writable 128-byte buffer, stable through the SID copy.
    unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenLogonSid,
            Some(buffer.as_mut_ptr().cast()),
            128,
            &raw mut written,
        )
    }?;
    // SAFETY: TokenLogonSid wrote TOKEN_GROUPS into this aligned buffer.
    let group = unsafe { &*buffer.as_ptr().cast::<TOKEN_GROUPS>() };
    if group.GroupCount != 1 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut storage = [0_u32; 32];
    let acl = storage.as_mut_ptr().cast();
    // SAFETY: DWORD-aligned storage, live until creation returns.
    unsafe { InitializeAcl(acl, 128, ACL_REVISION) }?;
    // SAFETY: the initialized ACL has room for this token's one logon SID.
    unsafe { AddAccessAllowedAce(acl, ACL_REVISION, EVENT_MODIFY_STATE.0, group.Groups[0].Sid) }?;
    let mut descriptor = SECURITY_DESCRIPTOR {
        Revision: 1,
        Control: SE_DACL_PRESENT,
        Dacl: acl,
        ..Default::default()
    };
    let attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).expect("fixed size"),
        lpSecurityDescriptor: (&raw mut descriptor).cast(),
        ..Default::default()
    };
    // SAFETY: name, attributes, absolute descriptor and ACL all live through creation.
    let raw = unsafe { CreateEventW(Some(&raw const attributes), false, false, name) }?;
    // SAFETY: read immediately after CreateEventW on this thread.
    let status = unsafe { GetLastError() };
    // SAFETY: the call returned a new handle owned here.
    let event = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    if status == ERROR_ALREADY_EXISTS {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(event)
}

pub(super) fn listen(open: impl Fn() + 'static) {
    let Some(event) = EVENT.get() else { return };
    let (send, receive) = async_channel::bounded(1);
    let stop = send.clone();
    let started = std::thread::Builder::new()
        .name("reopen".into())
        .spawn(move || {
            while !send.is_closed() {
                // SAFETY: the process owns this event; cleanup sets it after closing the channel.
                if unsafe { WaitForSingleObject(HANDLE(event.as_raw_handle()), INFINITE) }
                    != WAIT_OBJECT_0
                {
                    tracing::warn!("lost the shell's open event");
                    break;
                }
                if matches!(
                    send.try_send(()),
                    Err(async_channel::TrySendError::Closed(()))
                ) {
                    break;
                }
            }
        });
    if started.is_err() {
        tracing::warn!("couldn't listen for another launch");
        return;
    }
    cleanup(move || {
        stop.close();
        set(event);
    });
    spawn(async move {
        while receive.recv().await.is_ok() {
            open();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::WAIT_TIMEOUT;

    #[test]
    fn only_a_plain_launch_losing_the_lock_asks_to_reopen() {
        let mut asks = 0;
        let held = Refused::AnotherShell;
        for flag in [
            "--check",
            "--after-update",
            "--update-now",
            "--quit-after-ms=1",
        ] {
            assert_eq!(
                refused(held, [flag].into_iter(), || asks += 1),
                ExitCode::SUCCESS
            );
        }
        let plain = std::iter::empty::<&str>;
        assert_eq!(
            refused(Refused::Failed, plain(), || asks += 1),
            ExitCode::FAILURE
        );
        assert_eq!(asks, 0);
        assert_eq!(refused(held, plain(), || asks += 1), ExitCode::SUCCESS);
        assert_eq!(asks, 1);
    }

    #[test]
    fn two_early_opens_survive_as_one_and_an_existing_event_is_never_adopted() {
        let name = HSTRING::from(format!(r"Local\test-reopen-{}", std::process::id()));
        let event = create(&name).expect("first");
        assert!(create(&name).is_err());
        // SAFETY: test-only name; the caller asks only for permission to signal.
        let raw = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &name) }.expect("open");
        // SAFETY: OpenEventW returned a new handle owned here.
        let other = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        set(&other);
        set(&other);
        // SAFETY: the first handle stays live across both nonblocking checks.
        let take = || unsafe { WaitForSingleObject(HANDLE(event.as_raw_handle()), 0) };
        assert_eq!(take(), WAIT_OBJECT_0);
        assert_eq!(take(), WAIT_TIMEOUT);
    }
}

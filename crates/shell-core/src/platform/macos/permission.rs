//! Microphone access. Only the permission row requests it; capture always reads without asking.

use block2::RcBlock;
use objc2::runtime::{AnyClass, Bool};
use objc2_avf_audio::{AVAudioApplication, AVAudioApplicationRecordPermission};

use crate::platform::microphone::MicError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Granted,
    Undetermined,
    Denied,
}

/// The current permission for capture, which fails closed: what `read` can't tell is denied.
pub fn permission() -> Permission {
    read().unwrap_or(Permission::Denied)
}

/// The current permission; none when macOS can't say: before macOS 14 `AVAudioApplication`
/// doesn't exist, and a value Apple hasn't documented isn't guessed at.
pub fn read() -> Option<Permission> {
    AnyClass::get(c"AVAudioApplication")?;
    // SAFETY: the class exists (macOS 14 and later); this getter takes nothing and returns the
    // retained shared instance.
    let application = unsafe { AVAudioApplication::sharedInstance() };
    // SAFETY: a read-only property getter on that live instance; it never prompts.
    from_raw(unsafe { application.recordPermission() })
}

/// Prepares the shell's explicit Allow request. Calling it may answer immediately.
pub fn prompt(answer: impl Fn(bool) + Send + Sync + 'static) -> Option<impl FnOnce()> {
    AnyClass::get(c"AVAudioApplication")?;
    let response = RcBlock::new(move |granted: Bool| answer(granted.as_bool()));
    Some(move || {
        // SAFETY: the class exists; AVFAudio copies the block for a deferred answer on any thread.
        unsafe { AVAudioApplication::requestRecordPermissionWithCompletionHandler(&response) };
    })
}

/// Only the three documented values are read.
fn from_raw(raw: AVAudioApplicationRecordPermission) -> Option<Permission> {
    match raw {
        AVAudioApplicationRecordPermission::Granted => Some(Permission::Granted),
        AVAudioApplicationRecordPermission::Undetermined => Some(Permission::Undetermined),
        AVAudioApplicationRecordPermission::Denied => Some(Permission::Denied),
        _ => None,
    }
}

/// Runs `open` only when granted. Undetermined refuses too: the prompt belongs to an explicit
/// user action, never to a hold.
pub(crate) fn admit<T>(
    permission: Permission,
    open: impl FnOnce() -> Result<T, MicError>,
) -> Result<T, MicError> {
    match permission {
        Permission::Granted => open(),
        Permission::Undetermined | Permission::Denied => Err(MicError::Permission),
    }
}

#[cfg(test)]
mod tests {
    use objc2_avf_audio::AVAudioApplicationRecordPermission as Raw;

    use super::{MicError, Permission, admit, from_raw};

    /// Mutation: read an undocumented value as denied, which a settings row would show as a block.
    #[test]
    fn only_the_documented_codes_are_read() {
        assert_eq!(from_raw(Raw(0x6772_6e74)), Some(Permission::Granted));
        assert_eq!(from_raw(Raw(0x756e_6474)), Some(Permission::Undetermined));
        assert_eq!(from_raw(Raw(0x6465_6e79)), Some(Permission::Denied));
        assert_eq!(from_raw(Raw(0)), None);
        assert_eq!(from_raw(Raw(0x7273_7472)), None);
    }

    #[test]
    fn only_a_granted_permission_reaches_the_opener() {
        for refused in [Permission::Undetermined, Permission::Denied] {
            let mut opened = 0;
            let result = admit(refused, || {
                opened += 1;
                Ok(7)
            });
            assert_eq!((result, opened), (Err(MicError::Permission), 0));
        }
        let mut opened = 0;
        let result = admit(Permission::Granted, || {
            opened += 1;
            Ok(7)
        });
        assert_eq!((result, opened), (Ok(7), 1));
        assert_eq!(
            admit::<()>(Permission::Granted, || Err(MicError::Unavailable)),
            Err(MicError::Unavailable)
        );
    }
}

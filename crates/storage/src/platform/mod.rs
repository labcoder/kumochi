#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "Darwin descriptor and filesec APIs stay in platform"
)]
pub(crate) mod macos;
#[cfg(any(target_os = "macos", windows))]
pub(crate) mod partial;
#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "POSIX descriptor APIs stay in platform")]
pub(crate) mod unix;
#[cfg(any(target_os = "macos", windows))]
pub(crate) mod unlock;
#[cfg(windows)]
#[expect(unsafe_code, reason = "Win32 file and security APIs stay in platform")]
pub(crate) mod windows;

/// Why a path can't be trusted. It carries no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Untrusted {
    /// A path component does not exist.
    #[error("a path component doesn't exist")]
    Missing,
    /// A component is a reparse point or resolves elsewhere.
    #[error("a path component is a reparse point or resolves elsewhere")]
    Reparse,
    /// An untrusted principal can change a component.
    #[error("someone other than this user or the system can change a path component")]
    Unsafe,
    /// A component could not be opened or inspected.
    #[error("a path component can't be opened or read")]
    Io,
    /// This system has no admitted adapter for the operation: none off Windows and the Mac, and
    /// on the Mac the erase and marker operations until their activation.
    #[cfg(not(windows))]
    #[error("protected paths are unsupported on this platform")]
    Unsupported,
}

impl Untrusted {
    /// Whether this says the operation has no admitted adapter here, rather than a refused path.
    #[must_use]
    pub const fn is_unsupported(self) -> bool {
        match self {
            Self::Missing | Self::Reparse | Self::Unsafe | Self::Io => false,
            #[cfg(not(windows))]
            Self::Unsupported => true,
        }
    }
}

#[cfg(test)]
#[test]
fn only_a_missing_adapter_is_unsupported() {
    for refusal in [
        Untrusted::Missing,
        Untrusted::Reparse,
        Untrusted::Unsafe,
        Untrusted::Io,
    ] {
        assert!(!refusal.is_unsupported(), "{refusal:?}");
    }
    #[cfg(not(windows))]
    assert!(Untrusted::Unsupported.is_unsupported());
}

//! The native side of the connected shell's process: each platform's `ShellOwner` and the
//! parent watch's failure kinds. The machine they report to is `crate::shell_process`.

/// Why a parent loss couldn't be confirmed. Only Darwin's parent watch makes most of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only Darwin arms a parent watch")
)]
pub(crate) enum Unconfirmed {
    #[error("parent lineage changed or could not be confirmed")]
    Lineage,
    #[error("parent watch registration was not confirmed (errno {0:?})")]
    Register(Option<i32>),
    #[error("parent watch did not complete")]
    Watch,
    #[error("parent watch thread did not start (errno {0:?})")]
    Thread(Option<i32>),
}

#[cfg(target_os = "macos")]
pub(crate) use super::macos::parent::ParentWatch as ShellOwner;
#[cfg(windows)]
pub(crate) use super::windows::ShellOwner;

/// Arms the watch on this process's original parent as the shell.
#[cfg(target_os = "macos")]
pub(crate) fn arm_parent() -> Result<(u32, ShellOwner), Unconfirmed> {
    ShellOwner::arm()
}

/// Only Darwin watches a parent.
#[cfg(not(target_os = "macos"))]
pub(crate) fn arm_parent() -> Result<(u32, ShellOwner), Unconfirmed> {
    Err(Unconfirmed::Lineage)
}

/// No other system starts or watches a shell process.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) enum ShellOwner {}

#[cfg(not(any(windows, target_os = "macos")))]
impl ShellOwner {
    pub(crate) fn gate(&self) -> Option<&crate::shell_process::CommitGate> {
        match *self {}
    }

    pub(crate) fn snapshot(&self) -> crate::shell_process::Verdict {
        match *self {}
    }

    pub(crate) fn loss(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::shell_process::Verdict>> {
        match *self {}
    }

    pub(crate) fn exited(&self) -> std::io::Result<bool> {
        match *self {}
    }

    pub(crate) fn exit_code(&self) -> Option<u32> {
        match *self {}
    }
}

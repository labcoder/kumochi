//! Admission of the optional system-wide key intake, separate from local presence events.

#[cfg(windows)]
use gpui_kit::{AnyWindowHandle, App, Entity};
#[cfg(windows)]
use std::rc::Rc;

use super::Presence;
use crate::escape::TalkEscapeRefused;

#[cfg(windows)]
pub(super) use crate::platform::EscapeHotkey as Lease;
#[cfg(not(windows))]
pub(super) type Lease = std::convert::Infallible;

#[cfg(any(windows, test))]
pub(super) use super::gesture::ReleaseInput;

#[cfg(not(any(windows, test)))]
pub(super) enum ReleaseInput {}

#[cfg(not(any(windows, test)))]
impl ReleaseInput {
    pub(super) fn continuous(&self) -> bool {
        match *self {}
    }

    pub(super) fn held(&self) -> crate::input::TalkHeld {
        match *self {}
    }
}

#[cfg(windows)]
pub(super) fn arm(
    owner: &Entity<Presence>,
    dock_window: AnyWindowHandle,
    cx: &mut App,
) -> Result<(), crate::platform::PresenceError> {
    let (link, target, paused, gates) = {
        let this = owner.read(cx);
        (
            this.link.clone(),
            Rc::clone(&this.voice.target),
            Rc::clone(&this.voice.paused),
            this.voice.gates.clone(),
        )
    };
    owner.update(cx, Presence::dispatcher);
    let deliver = super::gesture::deliver(
        dock_window,
        owner.downgrade(),
        link,
        target,
        paused,
        gates,
        cx,
    );
    owner.update(cx, |this, _| this.native.arm_keyboard(deliver))
}

impl Presence {
    pub(super) fn sync_global_escape(&mut self, wanted: bool) {
        if !wanted {
            self.escape_hold.release();
            return;
        }
        #[cfg(windows)]
        self.escape_hold.acquire(|| self.native.register_escape());
        #[cfg(not(windows))]
        self.escape_hold.use_local_stop();
    }

    pub(super) fn acquire_talk_escape(&mut self) -> Result<(), TalkEscapeRefused> {
        #[cfg(windows)]
        {
            self.talk_escape
                .acquire(|| self.native.register_talk_escape())
        }
        #[cfg(not(windows))]
        {
            Err(TalkEscapeRefused)
        }
    }

    pub(super) fn global_keys_trusted(&self) -> bool {
        #[cfg(windows)]
        {
            self.native.escape_trusted()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

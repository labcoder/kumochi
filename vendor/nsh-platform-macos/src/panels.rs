// Modified for Kumochi: close revoked owned sheets on the main thread (docs/development/shell-nsh.md).
//! The open and save panels an app has up (`file_requests.rs`: `pick_paths`,
//! `pick_save_path`, `Picker.pickFiles`; `picker.rs`: `Picker.pickImages`),
//! by surface. The user closes a panel by answering it. If the app stops or
//! its surface drops first, the panel would stay on the host's window and
//! block it, and its answer would go to an engine that is gone. [`close`]
//! takes the panels away with the app, as [`crate::system::clear`] does the
//! alerts.

use std::cell::RefCell;

use nsh_core::file_dialog::PickControl;
use objc2::{Message, msg_send, rc::Retained, runtime::AnyObject};

use crate::surface::Surface;

struct Open {
    /// The surface the panel shows for ([`Surface::key`]).
    surface: u64,
    /// An `NSSavePanel` (or an `NSOpenPanel`).
    panel: Retained<AnyObject>,
    pick: Option<PickControl>,
}

thread_local! {
    static OPEN: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
}

/// `panel` shows for `surface` until [`finished`] or [`close`]. `try_with`
/// throughout: a surface also drops as the thread ends.
pub(crate) fn track(surface: &Surface, panel: &AnyObject, pick: Option<PickControl>) {
    let open = Open {
        surface: surface.key(),
        panel: panel.retain(),
        pick,
    };
    let _ = OPEN.try_with(|o| o.borrow_mut().push(open));
}

/// `panel` was answered by the user: it is no longer tracked. `false` when
/// [`close`] took it before, so its answer is not for the app any more.
/// `true` when the list is gone with the thread: nothing closed the panel,
/// so its handler runs as it always did.
pub(crate) fn finished(panel: &AnyObject) -> bool {
    OPEN.try_with(|o| {
        let mut open = o.borrow_mut();
        let at = open.iter().position(|p| std::ptr::eq(&*p.panel, panel));
        at.map(|at| open.remove(at)).is_some()
    })
    .unwrap_or(true)
}

/// The app stopped, or the surface went: close its panels and discard their choices.
pub(crate) fn close(surface: &Surface) {
    close_where(|p| p.surface == surface.key());
}

pub(crate) fn close_revoked() {
    close_where(|p| p.pick.as_ref().is_some_and(PickControl::revoked));
}

fn close_where(close: impl Fn(&Open) -> bool) {
    let taken = OPEN.try_with(|o| {
        let Ok(mut open) = o.try_borrow_mut() else {
            return Vec::new();
        };
        let (ours, rest): (Vec<Open>, Vec<Open>) =
            std::mem::take(&mut *open).into_iter().partition(close);
        *open = rest;
        ours
    });
    for Open { panel, .. } in taken.unwrap_or_default() {
        // SAFETY: AppKit's documented NSSavePanel `cancel:`, on the main
        // thread (nil sender).
        unsafe {
            let _: () = msg_send![&panel, cancel: std::ptr::null::<AnyObject>()];
        }
    }
}

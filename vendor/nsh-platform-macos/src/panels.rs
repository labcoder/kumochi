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
use objc2_app_kit::{NSModalResponseCancel, NSWindow};

use crate::surface::Surface;

struct Open {
    /// The surface the panel shows for ([`Surface::key`]).
    surface: u64,
    /// An `NSSavePanel` (or an `NSOpenPanel`).
    panel: Retained<AnyObject>,
    pick: Option<(PickControl, Retained<NSWindow>)>,
    ending: Ending,
}

pub(crate) enum Action {
    Hide,
    Close(Box<dyn FnOnce(&NSWindow)>),
}

impl Action {
    fn run(self, owner: &NSWindow) {
        match self {
            Self::Hide => owner.orderOut(None),
            Self::Close(close) => close(owner),
        }
    }
}

#[derive(Default)]
struct Ending {
    closing: bool,
    after: Option<Action>,
}

impl Ending {
    fn request(&mut self, action: Option<Action>) {
        self.closing = true;
        if action.is_some() && !matches!(self.after, Some(Action::Close(_))) {
            self.after = action;
        }
    }

    fn shown(&mut self) {
        if matches!(self.after, Some(Action::Hide)) {
            self.after = None;
        }
    }
}

thread_local! {
    static OPEN: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
}

/// `panel` shows for `surface` until [`finished`] or [`close`]. `try_with`
/// throughout: a surface also drops as the thread ends.
pub(crate) fn track(
    surface: &Surface,
    panel: &AnyObject,
    pick: Option<(PickControl, Retained<NSWindow>)>,
) {
    let open = Open {
        surface: surface.key(),
        panel: panel.retain(),
        pick,
        ending: Ending::default(),
    };
    let _ = OPEN.try_with(|o| o.borrow_mut().push(open));
}

/// `panel` was answered by the user: it is no longer tracked. `false` when
/// [`close`] took it before, so its answer is not for the app any more.
/// `true` when the list is gone with the thread: nothing closed the panel,
/// so its handler runs as it always did.
pub(crate) fn finished(panel: &AnyObject) -> bool {
    let taken = OPEN.try_with(|o| {
        let mut open = o.borrow_mut();
        let at = open.iter().position(|p| std::ptr::eq(&*p.panel, panel));
        at.map(|at| open.remove(at))
    });
    let Ok(Some(open)) = taken else {
        return taken.is_err();
    };
    if let (Some((_, owner)), Some(action)) = (open.pick, open.ending.after) {
        action.run(&owner);
    }
    !open.ending.closing
}

fn owned_by(open: &Open, owner: &NSWindow) -> bool {
    matches!(&open.pick, Some((_, w)) if std::ptr::eq(&**w, owner))
}

pub(crate) fn after_sheet(owner: &NSWindow, action: Action) {
    let mut action = Some(action);
    close_where(|p| {
        if !owned_by(p, owner) {
            return false;
        }
        p.ending.request(action.take());
        true
    });
    if let Some(action) = action {
        action.run(owner);
    }
}

pub(crate) fn shown(owner: &NSWindow) {
    OPEN.with_borrow_mut(|open| {
        if let Some(entry) = open.iter_mut().find(|p| owned_by(p, owner)) {
            entry.ending.shown();
        }
    })
}

fn end(owner: &NSWindow, panel: &AnyObject) {
    if let Some(sheet) = panel.downcast_ref::<NSWindow>()
        && sheet.sheetParent().as_deref() == Some(owner)
    {
        owner.endSheet_returnCode(sheet, NSModalResponseCancel);
    }
}

pub(crate) fn presented(panel: &AnyObject) {
    close_where(|p| p.ending.closing && std::ptr::eq(&*p.panel, panel));
}

/// The app stopped, or the surface went: close its panels and discard their choices.
pub(crate) fn close(surface: &Surface) {
    close_where(|p| p.surface == surface.key());
}

pub(crate) fn close_revoked() {
    close_where(|p| p.pick.as_ref().is_some_and(|(pick, _)| pick.revoked()));
}

fn close_where(mut close: impl FnMut(&mut Open) -> bool) {
    let taken = OPEN.try_with(|o| {
        let mut ours = Vec::new();
        o.borrow_mut().retain_mut(|p| {
            if !close(p) {
                return true;
            }
            p.ending.request(None);
            ours.push((p.panel.clone(), p.pick.as_ref().map(|(_, w)| w.clone())));
            p.pick.is_some()
        });
        ours
    });
    for (panel, owner) in taken.unwrap_or_default() {
        if let Some(owner) = owner {
            end(&owner, &panel);
            continue;
        }
        // SAFETY: AppKit's documented NSSavePanel `cancel:`, on the main
        // thread (nil sender).
        unsafe {
            let _: () = msg_send![&panel, cancel: std::ptr::null::<AnyObject>()];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSObject;

    #[test]
    fn another_cancel_keeps_the_hide_but_showing_again_drops_only_the_hide() {
        let mut ending = Ending::default();
        ending.request(Some(Action::Hide));
        ending.request(None);
        assert!(matches!(ending.after, Some(Action::Hide)));
        ending.shown();
        assert!(ending.after.is_none());
        assert!(ending.closing);
    }

    #[test]
    fn removal_supersedes_a_hide_and_survives_retries_and_show() {
        let mut ending = Ending::default();
        ending.request(Some(Action::Hide));
        ending.request(Some(Action::Close(Box::new(|_| {}))));
        ending.request(None);
        ending.request(Some(Action::Hide));
        ending.shown();
        assert!(matches!(ending.after, Some(Action::Close(_))));
        assert!(ending.closing);
    }

    #[test]
    fn the_discarded_entry_is_gone_before_its_last_reference_drops() {
        struct Reenter(Retained<AnyObject>);
        impl Drop for Reenter {
            fn drop(&mut self) {
                assert!(!finished(&self.0));
            }
        }

        let panel = NSObject::new().into_super();
        let check = Reenter(panel.clone());
        let mut ending = Ending::default();
        ending.request(Some(Action::Close(Box::new(move |_| drop(check)))));
        OPEN.with_borrow_mut(|open| {
            open.push(Open {
                surface: 1,
                panel: panel.clone(),
                pick: None,
                ending,
            });
        });
        assert!(!finished(&panel));
        assert!(!finished(&panel));
    }
}

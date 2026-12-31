// Modified for Kumochi: close revoked owned sheets on the main thread (docs/development/shell-nsh.md).
//! The open and save panels an app has up (`file_requests.rs`: `FileDialog`,
//! `Picker.pickFiles`; `picker.rs`: `Picker.pickImages`),
//! by surface. The user closes a panel by answering it. If the app stops or
//! its surface drops first, the panel would stay on the host's window and
//! block it, and its answer would go to an engine that is gone. [`close`]
//! takes the panels away with the app, as [`crate::system::clear`] does the
//! alerts.

use std::{cell::RefCell, path::PathBuf};

use nsh_core::file_dialog::{PickControl, RunningPick};
use objc2::{Message, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSModalResponseCancel, NSWindow};

use crate::surface::Surface;

struct Open {
    /// The surface the panel shows for ([`Surface::key`]).
    surface: u64,
    /// An `NSSavePanel` (or an `NSOpenPanel`).
    panel: Retained<AnyObject>,
    pick: Option<Pick>,
    ending: Ending,
}

pub(crate) type Reply = Result<Option<Vec<PathBuf>>, String>;

struct Pick {
    control: PickControl,
    owner: Retained<NSWindow>,
    running: RunningPick,
    presented: bool,
}

impl Open {
    fn matches(&self, control: &PickControl) -> bool {
        matches!(&self.pick, Some(pick) if pick.control == *control)
    }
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
    answer: Option<Reply>,
}

impl std::fmt::Debug for Ending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let answer = self.answer.as_ref().map(|answer| match answer {
            Ok(Some(_)) => "chosen",
            Ok(None) => "cancelled",
            Err(_) => "failed",
        });
        f.debug_struct("Ending")
            .field("closing", &self.closing)
            .field("answer", &answer)
            .finish_non_exhaustive()
    }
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

    fn reply(self) -> Reply {
        self.answer.filter(|_| !self.closing).unwrap_or(Ok(None))
    }
}

thread_local! {
    static OPEN: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
}

/// A closing sheet stays registered until detachment. A surface can also drop at thread exit.
pub(crate) fn track(
    surface: &Surface,
    panel: &AnyObject,
    pick: Option<(PickControl, Retained<NSWindow>, RunningPick)>,
) {
    let open = Open {
        surface: surface.key(),
        panel: panel.retain(),
        pick: pick.map(|(control, owner, running)| Pick {
            control,
            owner,
            running,
            presented: false,
        }),
        ending: Ending::default(),
    };
    let _ = OPEN.try_with(|o| o.borrow_mut().push(open));
}

/// Whether `panel` still shows, or is about to, for its surface.
pub(crate) fn tracked(panel: &AnyObject) -> bool {
    OPEN.try_with(|o| o.borrow().iter().any(|p| std::ptr::eq(&*p.panel, panel)))
        .unwrap_or(false)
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
    let Ok(Some(mut open)) = taken else {
        return taken.is_err();
    };
    let ours = !open.ending.closing;
    if let Some(pick) = open.pick {
        if let Some(action) = open.ending.after.take() {
            action.run(&pick.owner);
        }
        pick.running.finish(open.ending.reply());
    }
    ours
}

pub(crate) fn current(control: &PickControl) -> Option<(Retained<NSWindow>, bool)> {
    let (panel, ours) = OPEN.with_borrow(|open| {
        let entry = open.iter().find(|p| p.matches(control))?;
        Some((entry.panel.clone(), !entry.ending.closing))
    })?;
    Some((panel.downcast().ok()?, ours))
}

pub(crate) fn answered(control: &PickControl, answer: Reply) {
    OPEN.with_borrow_mut(|open| {
        if let Some(entry) = open.iter_mut().find(|p| p.matches(control)) {
            entry.ending.answer = Some(answer);
        }
    });
    check(control);
}

fn detached(control: &PickControl) -> bool {
    let Some((sheet, _)) = current(control) else {
        return true;
    };
    finish_if_detached(&sheet, sheet.sheetParent().is_some())
}

fn finish_if_detached(panel: &AnyObject, attached: bool) -> bool {
    if attached {
        return false;
    }
    finished(panel);
    true
}

fn check(control: &PickControl) {
    // The sheet can still be attached as AppKit unwinds. Retry once, never spin on the UI thread.
    if !detached(control) {
        let control = control.clone();
        dispatch2::DispatchQueue::main().exec_async(move || {
            detached(&control);
        });
    }
}

fn owned_by(open: &Open, owner: &NSWindow) -> bool {
    matches!(&open.pick, Some(pick) if std::ptr::eq(&*pick.owner, owner))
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

fn end(owner: &NSWindow, panel: &AnyObject, control: &PickControl) {
    if let Some(sheet) = panel.downcast_ref::<NSWindow>()
        && sheet.sheetParent().as_deref() == Some(owner)
    {
        owner.endSheet_returnCode(sheet, NSModalResponseCancel);
    }
    check(control);
}

pub(crate) fn presented(panel: &AnyObject) {
    close_where(|p| {
        if std::ptr::eq(&*p.panel, panel)
            && let Some(pick) = &mut p.pick
        {
            pick.presented = true;
            return p.ending.closing;
        }
        false
    });
}

/// The app stopped, or the surface went: close its panels and discard their choices.
/// One that has not begun yet has no handler: `file_requests` calls it as it
/// finds the panel untracked ([`tracked`]).
pub(crate) fn close(surface: &Surface) {
    close_where(|p| p.surface == surface.key());
}

pub(crate) fn close_revoked() {
    close_where(|p| p.pick.as_ref().is_some_and(|pick| pick.control.revoked()));
}

fn close_where(mut close: impl FnMut(&mut Open) -> bool) {
    let taken = OPEN.try_with(|o| {
        let mut ours = Vec::new();
        o.borrow_mut().retain_mut(|p| {
            if !close(p) {
                return true;
            }
            p.ending.request(None);
            let owner = match &p.pick {
                Some(pick) if !pick.presented => return true,
                Some(pick) => Some((pick.owner.clone(), pick.control.clone())),
                None => None,
            };
            ours.push((p.panel.clone(), owner));
            p.pick.is_some()
        });
        ours
    });
    for (panel, owner) in taken.unwrap_or_default() {
        if let Some((owner, control)) = owner {
            end(&owner, &panel, &control);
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
    fn debug_omits_the_waiting_path_and_error() {
        for answer in [
            Ok(Some(vec![PathBuf::from("private.png")])),
            Err("private".into()),
        ] {
            let ending = Ending {
                answer: Some(answer),
                ..Ending::default()
            };
            assert!(!format!("{ending:?}").contains("private"));
        }
    }

    #[test]
    fn a_close_cancels_a_waiting_choice_even_if_the_callback_never_ran() {
        for answer in [None, Some(Ok(Some(vec![PathBuf::from("/choice.png")])))] {
            let mut ending = Ending {
                answer,
                ..Ending::default()
            };
            ending.request(Some(Action::Hide));
            ending.shown();
            assert_eq!(ending.reply(), Ok(None));
        }
    }

    #[test]
    fn a_sheet_still_attached_after_order_out_retains_its_answer_until_the_next_check() {
        let panel = NSObject::new().into_super();
        let answer = Ok(Some(vec![PathBuf::from("/chosen.png")]));
        OPEN.with_borrow_mut(|open| {
            open.push(Open {
                surface: 1,
                panel: panel.clone(),
                pick: None,
                ending: Ending {
                    answer: Some(answer.clone()),
                    ..Ending::default()
                },
            });
        });
        assert!(!finish_if_detached(&panel, true));
        OPEN.with_borrow(|open| assert_eq!(open[0].ending.answer, Some(answer)));
        assert!(finish_if_detached(&panel, false));
        assert!(!finished(&panel));
    }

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

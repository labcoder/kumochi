//! Where the keyboard focus goes when the part it is in goes away.

use std::rc::Rc;

use nsh_core::element::{ElementRef, effect, request_animation_frame, stored, use_context};

/// The control that takes the focus when the part it was in goes away and nothing nearer does: the
/// Tasks tab, provided where a host mounts its header.
#[derive(Clone, Copy)]
pub(crate) struct Home(pub(crate) ElementRef);

/// The host's Esc, provided where it mounts its bodies, for a field to report: the engine hands a
/// focused field's keys to that field alone, never to the root's key listener.
#[derive(Clone)]
pub(crate) struct Escape(pub(crate) Rc<dyn Fn()>);

/// A heir for [`keep_focus`] that focuses the [`Home`] provided above, or nothing without one.
pub(crate) fn home() -> impl Fn() + Clone + 'static {
    let home = use_context::<Home>();
    move || {
        if let Some(Home(tab)) = home {
            tab.focus();
        }
    }
}

/// Hands the keyboard focus to `heir` when `part` stops being `shown` while the focus is inside it,
/// and never otherwise, so a user in another field loses nothing as a view changes.
///
/// `part` is the ref of the view that goes (or of a view above what goes), and `shown` is the
/// condition that mounts it. The focus is read when `shown` turns false, before the commit that
/// removes the part, since the part's own focus-out comes after it. The handoff waits a frame, as
/// the part is gone by then.
pub(crate) fn keep_focus(
    part: ElementRef,
    shown: impl Fn() -> bool + 'static,
    heir: impl Fn() + Clone + 'static,
) {
    let inside = stored(false);
    part.on_focus_in(move || {
        inside.replace(true);
    });
    part.on_focus_out(move || {
        inside.replace(false);
    });
    let was = stored(false);
    effect(move || {
        let now = shown();
        if was.replace(now) && !now && inside.get() {
            let heir = heir.clone();
            drop(request_animation_frame(move |_| heir()));
        }
    });
}

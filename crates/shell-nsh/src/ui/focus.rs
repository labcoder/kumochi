//! Where the keyboard focus goes when the part it is in goes away.

use std::rc::Rc;

use nsh_core::element::{
    ElementRef, Owner, effect, if_focus_unclaimed, request_animation_frame, stored, use_context,
};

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
/// removes the part, since the part's own focus-out comes after it. The part's owner keeps the
/// handoff alive across a visibility change before the next frame. If the part never went or
/// regained focus on its own, there is nothing to hand off.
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
    let owner = Owner::current();
    let was = stored(false);
    let pending = stored(false);
    effect(move || {
        let now = shown();
        if was.replace(now) && !now && inside.get() && !pending.replace(true) {
            let old = part.node();
            let heir = heir.clone();
            owner.run(|| {
                drop(request_animation_frame(move |_| {
                    pending.replace(false);
                    if !was.get() || (part.node() != old && !inside.get()) {
                        heir();
                    }
                }));
            });
        }
    });
}

/// Hands the keyboard focus to `heir` in the very update that takes what held it out of `part`, and
/// never from a control that took it first. `changes` reads what remakes or removes that content.
/// `heir` focuses a control that is already mounted; one mounted in the same update needs
/// [`keep_focus`].
pub(crate) fn hand_on_focus(
    part: ElementRef,
    changes: impl Fn() + 'static,
    heir: impl Fn() + Copy + 'static,
) {
    let inside = stored(false);
    part.on_focus_in(move || {
        inside.replace(true);
    });
    part.on_focus_out(move || {
        inside.replace(false);
    });
    effect(move || {
        changes();
        if inside.get() {
            if_focus_unclaimed(heir);
        }
    });
}

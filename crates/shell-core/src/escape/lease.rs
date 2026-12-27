//! The dock's one plain Esc: a single system registration, held while a drawing is shown or the
//! dock's drag is held, so neither holder refuses the other. A drawing holds it only while another
//! app is in front: a Kumochi window in front takes plain Esc itself, so its editor's composition,
//! a shortcut capture or a menu sees the key first. Each system supplies the registration; the
//! lease lives on one UI thread.

use std::cell::{Cell, RefCell};
use std::fmt::Display;
use std::rc::Rc;

use super::EscapeHold;

/// What the pump asks of the dock's plain Esc.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EscapeAsk {
    /// A drawing, speech or a waiting question wants it: hold it.
    Hold,
    /// Give it back.
    #[default]
    Release,
}

type Register<T, H, E> = Box<dyn Fn(T) -> Result<H, E>>;

/// Which window is in front, for plain Esc.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Front {
    /// A Kumochi window that takes plain Esc itself.
    Ours,
    /// Another app's, or none known.
    #[default]
    Other,
}

/// Plain Esc, registered on the armed target with `register` while a drawing is shown or a drag
/// is held. A refusal is logged, and the next change tries again. Whether the drawing's hold is
/// refused is told on each change, so the pump can offer Esc's control in its place.
pub struct EscapeLease<T, H, E> {
    register: Register<T, H, E>,
    target: Cell<Option<T>>,
    held: RefCell<EscapeHold<H>>,
    drawing: Cell<bool>,
    front: Cell<Front>,
    dragging: Cell<bool>,
    /// The last give-back was a drag's, and nothing has held Esc since.
    drag_gave_back: Cell<bool>,
    refused: Cell<bool>,
    tell: Box<dyn Fn(bool)>,
}

/// A drag's hold on plain Esc, given back as it drops.
pub struct DragEscape<T: Copy, H, E: Display>(Rc<EscapeLease<T, H, E>>);

impl<T: Copy, H, E: Display> EscapeLease<T, H, E> {
    /// A lease that holds Esc through `register` and tells `tell` each change in whether the
    /// drawing's hold is refused. Neither `register` nor dropping an `H` may call back into the
    /// lease: it is borrowed while they run. `tell` runs after, so it may.
    pub fn new(
        register: impl Fn(T) -> Result<H, E> + 'static,
        tell: impl Fn(bool) + 'static,
    ) -> Rc<Self> {
        Rc::new(Self {
            register: Box::new(register),
            target: Cell::new(None),
            held: RefCell::default(),
            drawing: Cell::new(false),
            front: Cell::new(Front::Other),
            dragging: Cell::new(false),
            drag_gave_back: Cell::new(false),
            refused: Cell::new(false),
            tell: Box::new(tell),
        })
    }

    /// Registers or gives back Esc to match its holders: true when it is held.
    fn sync(&self) -> bool {
        let mut held = self.held.borrow_mut();
        let drawing = self.drawing.get() && self.front.get() == Front::Other;
        let wanted = drawing || self.dragging.get();
        let taken = if let Some(target) = self.target.get().filter(|_| wanted) {
            held.acquire(|| (self.register)(target));
            if held.held() {
                self.drag_gave_back.set(false);
            }
            !held.shows_stop()
        } else {
            held.release();
            false
        };
        let refused = drawing && held.shows_stop();
        drop(held);
        if self.refused.replace(refused) != refused {
            (self.tell)(refused);
        }
        taken
    }

    /// Registers on `target` from now, for the holders already in.
    pub fn arm(&self, target: T) {
        self.target.set(Some(target));
        self.sync();
    }

    /// Gives Esc back: the target is going. A later drag arms again on its own target.
    pub fn disarm(&self) {
        self.target.set(None);
        self.sync();
    }

    /// Holds Esc for a shown drawing, or gives the drawing's hold back.
    pub fn draw(&self, ask: EscapeAsk) {
        self.drawing.set(ask == EscapeAsk::Hold);
        self.sync();
    }

    /// Which window is in front: a Kumochi window takes plain Esc itself while it is. Another
    /// app's is the default.
    pub fn front(&self, front: Front) {
        if self.front.replace(front) != front {
            self.sync();
        }
    }

    /// Whether a press of Esc that reaches the target now counts: one queued before a give-back
    /// still does, unless a drag held it, since that drag has ended.
    pub fn press_counts(&self) -> bool {
        self.held.borrow().held() || !self.drag_gave_back.get()
    }

    /// Esc for a drag on `target`, which arms a lease not yet armed, until the guard drops; `None`
    /// while another drag holds it or the system refuses it.
    pub fn drag(self: &Rc<Self>, target: T) -> Option<DragEscape<T, H, E>> {
        if self.dragging.replace(true) {
            return None;
        }
        self.target.set(Some(self.target.get().unwrap_or(target)));
        if self.sync() {
            return Some(DragEscape(Rc::clone(self)));
        }
        // No retry: a drawing that wants Esc was just refused too.
        self.dragging.set(false);
        None
    }
}

impl<T: Copy, H, E: Display> Drop for DragEscape<T, H, E> {
    fn drop(&mut self) {
        let held = self.0.held.borrow().held();
        self.0.dragging.set(false);
        if held && !self.0.sync() {
            self.0.drag_gave_back.set(true);
        }
    }
}

#[cfg(test)]
mod tests;

use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use nsh_core::{
    Checked, EventKind, NodeId,
    sensitive::{Refused, SensitiveState, Ticket},
};
use windows::Win32::Foundation::HWND;

use super::{InputState, find, live_root};
use crate::{
    surface::Surface,
    view::{NshView, WeakView},
};

type Paste = dyn Fn(u64, Weak<()>) -> Option<Weak<()>>;

pub(in crate::text_input) struct Group {
    root: WeakView,
    eye: WeakView,
    submit: WeakView,
    eligible: Box<dyn Fn() -> bool>,
    publish: Box<dyn Fn(Ticket) -> bool>,
    submit_down: Cell<Option<(u64, Ticket)>>,
    window: HWND,
    host: Box<dyn Fn(HWND) -> bool>,
    live: Box<dyn Fn() -> bool>,
    retired: Cell<bool>,
    presented: Arc<AtomicU64>,
    press: Cell<Option<(u64, SensitiveState)>>,
    paste: Box<Paste>,
    selection: RefCell<Option<Arc<()>>>,
    pending: RefCell<Weak<()>>,
    intent: Box<dyn Fn(SensitiveState) -> bool>,
}

/// Binds a read-only draft and its buttons to one live host before editing starts.
pub fn bind_sensitive(
    ticket: Ticket,
    (eye, presented): (NodeId, Arc<AtomicU64>),
    (submit, eligible, publish): (
        NodeId,
        impl Fn() -> bool + 'static,
        impl Fn(Ticket) -> bool + 'static,
    ),
    host: impl Fn(HWND) -> bool + 'static,
    live: impl Fn() -> bool + 'static,
    paste: impl Fn(u64, Weak<()>) -> Option<Weak<()>> + 'static,
    intent: impl Fn(SensitiveState) -> bool + 'static,
) -> Result<(), Refused> {
    let surface = crate::presenting::current().ok_or(Refused::Stale)?;
    let (field, input) = find(ticket)?;
    let button = surface.view(eye).ok_or(Refused::Stale)?;
    let submit = surface.view(submit).ok_or(Refused::Stale)?;
    let root = live_root(&surface, &field).ok_or(Refused::Stale)?;
    if input.surface != surface.key()
        || input.config.borrow().editable
        || input
            .sensitive
            .get()
            .is_none_or(|s| s.filled || s.shown || s.epoch != ticket.epoch)
        || button == submit
        || !crate::window::hooked()
        || [&button, &submit].into_iter().any(|control| {
            control == &field
                || !crate::input::holds(&root, control)
                || control.state().sensitive_owner.is_some()
        })
        || !live()
    {
        return Err(Refused::Stale);
    }
    input
        .group
        .set(Box::new(Group {
            root: root.downgrade(),
            eye: button.downgrade(),
            submit: submit.downgrade(),
            eligible: Box::new(eligible),
            publish: Box::new(publish),
            submit_down: Cell::new(None),
            window: crate::app_window::hwnd_showing(&surface, &root),
            host: Box::new(host),
            live: Box::new(live),
            retired: Cell::new(false),
            presented,
            press: Cell::new(None),
            paste: Box::new(paste),
            selection: RefCell::default(),
            pending: RefCell::default(),
            intent: Box::new(intent),
        }))
        .map_err(|_| Refused::Stale)?;
    button.state_mut().sensitive_owner = Some(input.me.clone());
    submit.state_mut().sensitive_owner = Some(input.me.clone());
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Access {
    Host,
    Field,
    Pair,
}

impl InputState {
    pub(in crate::text_input) fn binding_live(&self) -> bool {
        self.group
            .get()
            .is_none_or(|g| !g.retired.get() && (g.live)())
    }

    pub(super) fn end_binding(&self) {
        if let Some(group) = self.group.get() {
            group.retired.set(true);
            self.invalidate_selection(false);
        }
    }

    pub(super) fn invalidate_selection(&self, still_shown: bool) {
        if let Some(group) = self.group.get() {
            group.selection.take();
            group.submit_down.take();
            if !still_shown || !group.press.get().is_some_and(|(_, state)| state.shown) {
                group.press.take();
            }
        }
    }

    pub(in crate::text_input) fn paste_pending(&self) -> bool {
        self.group
            .get()
            .is_some_and(|g| g.pending.borrow().strong_count() != 0)
    }

    fn allows(&self, access: Access) -> bool {
        let Some(group) = self.group.get() else {
            return false;
        };
        let (Some(surface), Some(view), Some(root)) = (
            Surface::by_key(self.surface),
            self.view.upgrade(),
            group.root.upgrade(),
        ) else {
            return false;
        };
        let Some(_scope) = crate::app_window::enter(&surface, root.id()) else {
            return false;
        };
        if !self.binding_live()
            || !(group.host)(group.window)
            || crate::app_window::hwnd_showing(&surface, &view) != group.window
            || !self.ready(&surface, &view, &root)
        {
            return false;
        }
        matches!(access, Access::Host)
            || self.receives(&surface, &view)
            || (matches!(access, Access::Pair)
                && crate::keyboard::focused_in(&surface, root.id())
                    .is_some_and(|v| group.eye.ptr_eq(&v)))
    }

    /// What every access needs of the field in `root`, bound or not.
    fn ready(&self, surface: &Surface, view: &NshView, root: &NshView) -> bool {
        !crate::system::dialog_shown(surface)
            && live_root(surface, view).as_ref() == Some(root)
            && self
                .admission
                .borrow()
                .as_ref()
                .is_some_and(|a| a.observed && a.root.ptr_eq(root))
            && self.config.borrow().editable
            && crate::keyboard::seen(view)
    }

    fn receives(&self, surface: &Surface, view: &NshView) -> bool {
        self.active.get()
            && self.focused.get()
            && crate::text_input::receiving(surface).as_ref() == Some(view)
    }

    /// The owner check for a key the field types: the field still owns the focus interval
    /// `generation` its key went down in, it is focused, editable and shown in its live root, no
    /// paste is pending, the thread's hook is installed and the input method is detached; a bound
    /// field also needs its host, lifetime and window. Run at dispatch and again around the write.
    pub(super) fn owns_turn(&self, surface: &Surface, view: &NshView, generation: u64) -> bool {
        crate::window::hooked() && self.ime_off.get() && self.owns_edit(surface, view, generation)
    }

    /// [`Self::owns_turn`] without the thread's key machinery (the hook and the input method):
    /// the field's own side of the check.
    pub(super) fn owns_edit(&self, surface: &Surface, view: &NshView, generation: u64) -> bool {
        if self.paste_pending()
            || super::key_owner(surface, surface.input_root().id()) != Some(generation)
        {
            return false;
        }
        if self.group.get().is_some() {
            return self.allows(Access::Field);
        }
        live_root(surface, view).is_some_and(|root| {
            self.binding_live() && self.ready(surface, view, &root) && self.receives(surface, view)
        })
    }

    pub(super) fn authorize(
        &self,
        ticket: Ticket,
        access: Access,
        permit: Option<&dyn Fn() -> bool>,
    ) -> Result<(), Refused> {
        let Some(live) = permit else {
            return self
                .group
                .get()
                .is_none()
                .then_some(())
                .ok_or(Refused::Stale);
        };
        if !self.allows(access)
            || (matches!(access, Access::Pair)
                && self
                    .group
                    .get()
                    .and_then(|g| g.eye.upgrade())
                    .and_then(|eye| presented(self, &eye))
                    .is_none())
            || (matches!(access, Access::Field)
                && !self
                    .group
                    .get()
                    .is_some_and(|g| self.paste_pending() && g.selection.borrow().is_some()))
            || self.sensitive.get().is_none_or(|s| s.epoch != ticket.epoch)
            || !self.binding_live()
            || !live()
        {
            return Err(Refused::Stale);
        }
        Ok(())
    }

    pub(super) fn check(
        &self,
        ticket: Ticket,
        access: Access,
        permit: super::Permit<'_>,
    ) -> Result<(), Refused> {
        self.authorize(ticket, access, permit)?;
        if permit.is_some()
            && self.with_editor(crate::richedit::Editor::has_sensitive_notes) != Some(false)
        {
            return Err(Refused::Stale);
        }
        Ok(())
    }

    pub(super) fn command_ready(&self) -> bool {
        self.group.get().is_none() || self.allows(Access::Field)
    }

    pub(in crate::text_input) fn capture_paste(&self, surface: &Surface) -> bool {
        let Some(group) = self.group.get() else {
            return true;
        };
        if self.paste_pending()
            || !(group.eligible)()
            || super::EditTarget::capture(surface, self).is_none()
        {
            return false;
        }
        let Some(state) = self.sensitive.get() else {
            return false;
        };
        let capturing = Arc::new(());
        self.invalidate_selection(state.shown);
        group.pending.replace(Arc::downgrade(&capturing));
        let selection = Arc::new(());
        let lease = Arc::downgrade(&selection);
        group.selection.replace(Some(selection));
        let Some(pending) = (group.paste)(state.epoch, lease) else {
            group.selection.take();
            return false;
        };
        group.pending.replace(pending);
        true
    }

    fn submit_ticket(&self) -> Option<Ticket> {
        let state = self.sensitive.get()?;
        state.filled.then_some(Ticket {
            node: self.id,
            epoch: state.epoch,
        })
    }

    pub(in crate::text_input) fn submit_return(&self, surface: &Surface, field: &NshView) -> bool {
        let Some(group) = self.group.get() else {
            return false;
        };
        if !field.state().events.contains(EventKind::SubmitEditing) {
            return false;
        }
        self.submit_ticket()
            .is_some_and(|ticket| group.accept_submit(surface, self, None, ticket))
    }
}

impl Group {
    fn accept_submit(
        &self,
        surface: &Surface,
        input: &InputState,
        button: Option<&NshView>,
        original: Ticket,
    ) -> bool {
        if !self.can_submit(surface, input, button, original) {
            return false;
        }
        if button.is_some() && input.sensitive.get().is_some_and(|state| !state.shown) {
            return (self.publish)(original);
        }
        let masked = input.announce(Some(false));
        let ticket = Ticket {
            node: original.node,
            epoch: masked.epoch,
        };
        masked.filled && self.can_submit(surface, input, button, ticket) && (self.publish)(ticket)
    }

    fn can_submit(
        &self,
        surface: &Surface,
        input: &InputState,
        button: Option<&NshView>,
        ticket: Ticket,
    ) -> bool {
        if input.surface != surface.key() || input.paste_pending() || input.is_composing() {
            return false;
        }
        if let Some(button) = button {
            if !self.submit.ptr_eq(button)
                || !live_root(surface, button).is_some_and(|root| self.root.ptr_eq(&root))
                || !crate::keyboard::seen(button)
                || !button.state().events.contains(EventKind::Press)
            {
                return false;
            }
        } else if !input.command_ready() {
            return false;
        }
        input
            .check(ticket, Access::Host, Some(self.eligible.as_ref()))
            .is_ok()
    }
}

fn eye_state(input: &InputState, eye: &NshView) -> Option<SensitiveState> {
    let group = input.group.get()?;
    let surface = Surface::by_key(input.surface)?;
    if !group.root.ptr_eq(&live_root(&surface, eye)?) || !crate::keyboard::seen(eye) {
        return None;
    }
    let state = input.sensitive.get()?;
    let pressed = if state.shown {
        Checked::True
    } else {
        Checked::False
    };
    let props = eye.try_state()?;
    let a = &props.props.accessibility.state;
    (state.filled
        && !a.disabled
        && a.pressed == Some(pressed)
        && group.eye.ptr_eq(eye)
        && (state.shown
            || (!input.paste_pending()
                && (group.eligible)()
                && group.presented.load(Ordering::Acquire) == state.epoch)))
        .then_some(state)
}

fn presented(input: &InputState, eye: &NshView) -> Option<SensitiveState> {
    let state = eye_state(input, eye)?;
    let group = input.group.get()?;
    (group.presented.load(Ordering::Acquire) == state.epoch && (!state.shown || (group.eligible)()))
        .then_some(state)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PressFocus {
    Normal,
    Keep,
    Refuse,
}

pub(crate) fn button_down(surface: &Surface, target: &NshView, generation: u64) -> PressFocus {
    let Some(weak) = target.state().sensitive_owner.clone() else {
        return PressFocus::Normal;
    };
    let Some(input) = weak.upgrade() else {
        return PressFocus::Refuse;
    };
    let Some(group) = input.group.get() else {
        return PressFocus::Refuse;
    };
    if group.submit.ptr_eq(target) {
        let Some(ticket) = input
            .submit_ticket()
            .filter(|&t| group.can_submit(surface, &input, Some(target), t))
        else {
            return PressFocus::Refuse;
        };
        group.submit_down.set(Some((generation, ticket)));
        return PressFocus::Keep;
    }
    group.press.set(
        eye_state(&input, target)
            .filter(|_| input.surface == surface.key() && input.allows(Access::Host))
            .map(|s| (generation, s)),
    );
    if input.focused.get() && input.surface == surface.key() {
        PressFocus::Keep
    } else {
        PressFocus::Normal
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Activation {
    Press,
    Handled,
    Refused,
}

pub(crate) fn activate_button(
    surface: &Surface,
    button: &NshView,
    pointer: Option<u64>,
) -> Activation {
    use Activation::{Handled, Press, Refused};
    let Some(weak) = button.state().sensitive_owner.clone() else {
        return Press;
    };
    let Some(input) = weak.upgrade() else {
        return Refused;
    };
    let Some(group) = input.group.get() else {
        return Refused;
    };
    if group.submit.ptr_eq(button) {
        let original = match pointer {
            Some(id) => group
                .submit_down
                .take()
                .filter(|(generation, _)| *generation == id)
                .map(|(_, ticket)| ticket),
            None => input.submit_ticket(),
        };
        let Some(ticket) = original else {
            return Refused;
        };
        if !group.accept_submit(surface, &input, Some(button), ticket) {
            return Refused;
        }
        group.submit_down.take();
        return Press;
    }
    let eye = button;
    let original = match pointer {
        Some(id) => group
            .press
            .take()
            .filter(|(generation, _)| *generation == id)
            .map(|(_, state)| state),
        None => eye_state(&input, eye),
    };
    let Some(state) = original else {
        return Refused;
    };
    if input.surface != surface.key() || !input.allows(Access::Host) {
        return Refused;
    }
    if !input.allows(Access::Pair) {
        let Some(s) = Surface::by_key(input.surface) else {
            return Refused;
        };
        if !crate::keyboard::focus_control(&s, eye) {
            return Refused;
        }
    }
    if !input.allows(Access::Pair) || !input.binding_live() {
        return Refused;
    }
    let Some(current) = eye_state(&input, eye) else {
        return Refused;
    };
    if current != state || group.presented.load(Ordering::Acquire) != state.epoch {
        if state.shown && current.shown {
            input.announce(Some(false));
            return Handled;
        }
        return Refused;
    }
    let accepted = (group.intent)(state);
    if state.shown {
        input.announce(Some(false));
    }
    if accepted {
        Press
    } else if state.shown {
        Handled
    } else {
        Refused
    }
}

pub(crate) fn eye_left(eye: &NshView) {
    let owner = eye
        .state()
        .sensitive_owner
        .as_ref()
        .and_then(std::rc::Weak::upgrade);
    if let Some(input) = owner
        && input.group.get().is_some_and(|g| g.eye.ptr_eq(eye))
    {
        input.announce(Some(false));
    }
}

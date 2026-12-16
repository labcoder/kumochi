// Added for Kumochi: sensitive input focus groups (docs/development/shell-nsh.md).
use super::*;
use objc2_app_kit::NSWindow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak as Lease};

type PasteCommand = dyn Fn(u64, Lease<()>) -> Option<Lease<()>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Intent {
    Hide,
    Show(SensitiveState),
    Submit(Ticket),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Activation {
    Press,
    Handled,
    Refused,
}

pub(super) struct Group {
    window: Option<objc2::rc::Weak<NSWindow>>,
    eye: objc2::rc::Weak<NSView>,
    submit: objc2::rc::Weak<NSView>,
    submit_id: nsh_core::NodeId,
    available: Box<dyn Fn() -> bool>,
    publish: Box<dyn Fn(Ticket) -> bool>,
    presented: Arc<AtomicU64>,
    host: Box<dyn Fn(&NSWindow) -> bool>,
    remount_on_hide: bool,
    live: Box<dyn Fn() -> bool>,
    retired: Cell<bool>,
    paste: Box<PasteCommand>,
    pending: RefCell<Lease<()>>,
    selection: RefCell<Option<Arc<()>>>,
    press: Cell<Option<(u64, Intent)>>,
    intent: Box<dyn Fn(SensitiveState) -> bool>,
}

/// Bind before enabling the field. `host` must check the live opening and app's authority
/// over this window, not just whether the window is visible. Opt into retirement on hide
/// only if the window's state listener mounts a new editor when it becomes visible again.
pub fn bind_sensitive(
    _: MainThreadMarker,
    ticket: Ticket,
    ((eye, presented), (submit, available, publish)): (
        (nsh_core::NodeId, Arc<AtomicU64>),
        (
            nsh_core::NodeId,
            impl Fn() -> bool + 'static,
            impl Fn(Ticket) -> bool + 'static,
        ),
    ),
    host: (impl Fn(&NSWindow) -> bool + 'static, bool),
    live: impl Fn() -> bool + 'static,
    paste: impl Fn(u64, Lease<()>) -> Option<Lease<()>> + 'static,
    intent: impl Fn(SensitiveState) -> bool + 'static,
) -> Result<(), Refused> {
    let field = resolve(ticket)?;
    let (surface, _, input) = field.ivars().cx.get().ok_or(Refused::Stale)?;
    let (button, submit) = {
        let m = surface.mounter.try_borrow().map_err(|_| Refused::Stale)?;
        let control = |id| m.views.get(&id).cloned().ok_or(Refused::Stale);
        (control(eye)?, control(submit)?)
    };
    if input.config.borrow().editable
        || button == submit
        || [&button, &submit]
            .into_iter()
            .any(|v| ticket.node == v.id() || !admitted(v) || v.ns().window() != field.window())
        || !field.ivars().draft.borrow().matches(ticket.epoch)
    {
        return Err(Refused::Stale);
    }
    field.bind_controls(
        (&button, presented),
        (submit, available, publish),
        host,
        live,
        paste,
        intent,
    )
}

impl Field {
    pub(super) fn bind_controls(
        &self,
        (eye, presented): (&NshView, Arc<AtomicU64>),
        (submit, available, publish): (
            NshView,
            impl Fn() -> bool + 'static,
            impl Fn(Ticket) -> bool + 'static,
        ),
        (host, remount_on_hide): (impl Fn(&NSWindow) -> bool + 'static, bool),
        live: impl Fn() -> bool + 'static,
        paste: impl Fn(u64, Lease<()>) -> Option<Lease<()>> + 'static,
        intent: impl Fn(SensitiveState) -> bool + 'static,
    ) -> Result<(), Refused> {
        let (surface, _, input) = self.ivars().cx.get().ok_or(Refused::Stale)?;
        let ids = [eye.id(), submit.id()];
        let window = self.window().as_deref().map(objc2::rc::Weak::new);
        let mut controls = surface.input.sensitive_controls.borrow_mut();
        if !live()
            || ids
                .iter()
                .any(|id| controls.get(id).and_then(Weak::upgrade).is_some())
        {
            return Err(Refused::Stale);
        }
        self.ivars()
            .group
            .set(Group {
                window,
                eye: objc2::rc::Weak::new(eye.ns()),
                submit: objc2::rc::Weak::new(submit.ns()),
                submit_id: submit.id(),
                available: Box::new(available),
                publish: Box::new(publish),
                presented,
                host: Box::new(host),
                remount_on_hide,
                live: Box::new(live),
                retired: Cell::new(false),
                paste: Box::new(paste),
                pending: RefCell::default(),
                selection: RefCell::default(),
                press: Cell::default(),
                intent: Box::new(intent),
            })
            .map_err(|_| Refused::Stale)?;
        for id in ids {
            controls.insert(id, Rc::downgrade(&input));
        }
        Ok(())
    }

    pub(crate) fn binding_live(&self) -> bool {
        self.ivars()
            .group
            .get()
            .is_none_or(|g| !g.retired.get() && (g.live)())
    }

    pub(in crate::text_input) fn retire_on_hide(&self) -> bool {
        self.ivars()
            .group
            .get()
            .is_some_and(|g| g.remount_on_hide && !g.retired.replace(true))
    }

    pub(super) fn cancel_read(&self) {
        if let Some(group) = self.ivars().group.get() {
            group.selection.take();
            group.pending.take();
        }
    }

    pub(super) fn paste_pending(&self) -> bool {
        self.ivars()
            .group
            .get()
            .is_some_and(|g| g.pending.borrow().strong_count() != 0)
    }

    pub(super) fn capture_paste(&self, epoch: u64) -> bool {
        let Some(group) = self.ivars().group.get() else {
            return true;
        };
        let Some(surface) = self.ivars().cx.surface.upgrade() else {
            return false;
        };
        if !self.binding_live()
            || self.paste_pending()
            || surface.has_test_agent()
            || crate::view::scripted_type().is_some()
        {
            return false;
        }
        if !matches!(group.press.get(), Some((_, Intent::Hide))) {
            group.press.take();
        }
        let capturing = Arc::new(());
        group.pending.replace(Arc::downgrade(&capturing));
        let selection = Arc::new(());
        let lease = Arc::downgrade(&selection);
        group.selection.replace(Some(selection));
        let Some(pending) = (group.paste)(epoch, lease) else {
            return false;
        };
        group.pending.replace(pending);
        true
    }

    fn submit_ticket(&self) -> Option<Ticket> {
        let group = self.ivars().group.get()?;
        let (_, view, _) = self.ivars().cx.get()?;
        if self.paste_pending() || !(group.available)() || self.editable().is_none() {
            return None;
        }
        let state = self.ivars().draft.borrow().state();
        state.filled.then_some(Ticket {
            node: view.id(),
            epoch: state.epoch,
        })
    }

    pub(in crate::text_input) fn accept_submit(&self) -> bool {
        let Some(group) = self.ivars().group.get() else {
            return true;
        };
        let Some(ticket) = self.submit_ticket() else {
            return false;
        };
        self.allows(Access::Field) && group.publish_submit(self, ticket)
    }

    pub(super) fn check(
        &self,
        epoch: u64,
        access: Access,
        live: Permit<'_>,
    ) -> Result<(), Refused> {
        let admitted = match live {
            Some(_) => self.allows(access),
            None => self.ivars().group.get().is_none(),
        };
        if !admitted
            || self.editable().is_none()
            || !self.ivars().draft.borrow().matches(epoch)
            || live.is_some_and(|current| !current())
        {
            return Err(Refused::Stale);
        }
        Ok(())
    }

    pub(super) fn allows(&self, access: Access) -> bool {
        let Some(group) = self.ivars().group.get() else {
            return false;
        };
        let Some(window) = group.window.as_ref().and_then(|w| w.load()) else {
            return false;
        };
        if !self.binding_live()
            || !window.isVisible()
            || !window.isKeyWindow()
            || self.window().as_deref() != Some(&window)
            || self.isHiddenOrHasHiddenAncestor()
            || !(group.host)(&window)
        {
            return false;
        }
        if matches!(access, Access::Host) {
            return true;
        }
        let Some(responder) = window.firstResponder() else {
            return false;
        };
        if std::ptr::eq(&*responder, self as &NSResponder) {
            return true;
        }
        matches!(access, Access::Pair)
            && group.eye.load().is_some_and(|eye| {
                std::ptr::eq(&*responder, &*eye as &NSResponder)
                    && eye.window().as_deref() == Some(&window)
                    && !eye.isHiddenOrHasHiddenAncestor()
                    && NshView::from_ns(&eye).is_some_and(|v| admitted(&v) && v.can_target())
            })
    }
}

pub(crate) fn retire_revoked(surface: &Surface) {
    loop {
        let revoked = surface
            .input
            .sensitive_controls
            .borrow()
            .values()
            .find_map(|weak| {
                let input = weak.upgrade()?;
                let Editor::Sensitive(field) = input.editor.borrow().clone() else {
                    return None;
                };
                let group = field.ivars().group.get()?;
                (!field.binding_live() && !group.retired.replace(true)).then_some((input, field))
            });
        let Some((input, field)) = revoked else {
            return;
        };
        super::super::retire_pad(&input, &field);
        input.cx.unfocus();
    }
}

#[derive(Clone, Copy)]
pub(super) enum Access {
    Host,
    Field,
    Pair,
}

fn owner(surface: &Surface, id: nsh_core::NodeId) -> Option<Retained<Field>> {
    let input = surface
        .input
        .sensitive_controls
        .borrow()
        .get(&id)?
        .upgrade()?;
    let Editor::Sensitive(field) = input.editor.borrow().clone() else {
        return None;
    };
    Some(field)
}

pub(crate) fn eye_resigned(surface: &Surface, id: nsh_core::NodeId) {
    if let Some(field) = owner(surface, id)
        && field
            .ivars()
            .group
            .get()
            .is_some_and(|group| group.submit_id != id)
    {
        field.end_admission();
    }
}

pub(super) fn presented(field: &Field, button: &NshView) -> Option<SensitiveState> {
    let props = button.try_state()?;
    let a = &props.props().accessibility.state;
    let state = field.ivars().draft.borrow().state();
    let pressed = if state.shown {
        nsh_core::Checked::True
    } else {
        nsh_core::Checked::False
    };
    let group = field.ivars().group.get()?;
    (state.filled
        && !a.disabled
        && a.pressed == Some(pressed)
        && group.presented.load(Ordering::Acquire) == state.epoch)
        .then_some(state)
}

impl Group {
    pub(super) fn publish_submit(&self, field: &Field, ticket: Ticket) -> bool {
        if field.submit_ticket() != Some(ticket) {
            return false;
        }
        let (_, masked) = field.update(|draft| {
            if draft.shown {
                draft.show(false);
            }
        });
        let ticket = Ticket {
            epoch: masked.epoch,
            ..ticket
        };
        field.submit_ticket() == Some(ticket) && (self.publish)(ticket)
    }

    fn intent_for(&self, field: &Field, button: &NshView) -> Option<Intent> {
        let submit = button.id() == self.submit_id;
        let bound = if submit { &self.submit } else { &self.eye };
        let intent = if submit {
            Intent::Submit(field.submit_ticket()?)
        } else if button.state().props().accessibility.state.pressed
            == Some(nsh_core::Checked::True)
        {
            Intent::Hide
        } else {
            Intent::Show(presented(field, button).filter(|s| !s.shown && !field.paste_pending())?)
        };
        if bound.load().as_deref() != Some(button.ns())
            || !admitted(button)
            || !button.can_target()
            || button.ns().isHiddenOrHasHiddenAncestor()
            || button.ns().window() != field.window()
            || self.window.as_ref().is_some_and(|window| {
                window
                    .load()
                    .is_none_or(|w| field.window().as_deref() != Some(&w))
            })
            || button.state().props().accessibility.state.disabled
            || !field.binding_live()
        {
            return None;
        }
        Some(intent)
    }

    pub(super) fn start_press(&self, field: &Field, button: &NshView, generation: u64) -> bool {
        let intent = self.intent_for(field, button);
        self.press.set(intent.map(|i| (generation, i)));
        intent.is_some()
    }

    pub(super) fn activation(
        &self,
        field: &Field,
        button: &NshView,
        pointer: Option<u64>,
    ) -> Option<Intent> {
        if let Some(generation) = pointer {
            let (down, intent) = self.press.take()?;
            return (down == generation && self.intent_for(field, button) == Some(intent))
                .then_some(intent);
        }
        self.intent_for(field, button)
    }
}

pub(crate) fn control_down(surface: &Surface, views: &[NshView], generation: u64) -> bool {
    if surface.input.sensitive_controls.borrow().is_empty() {
        return true;
    }
    for view in views {
        if let Some(field) = owner(surface, view.id())
            && let Some(group) = field.ivars().group.get()
        {
            if !group.start_press(&field, view, generation) {
                return false;
            }
            if group.submit_id == view.id() && !field.allows(Access::Host) {
                group.press.take();
                return false;
            }
            return true;
        }
    }
    true
}

pub(crate) fn activate_control(
    surface: &Surface,
    button: &NshView,
    pointer: Option<u64>,
) -> Activation {
    use Activation::{Handled, Press, Refused};
    let Some(field) = owner(surface, button.id()) else {
        return Press;
    };
    let Some(group) = field.ivars().group.get() else {
        return Refused;
    };
    let Some(intent) = group.activation(&field, button, pointer) else {
        return Refused;
    };
    let dispatch = match intent {
        Intent::Hide => {
            let state = field.ivars().draft.borrow().state();
            if !state.shown {
                return Handled;
            }
            field.update(|draft| draft.show(false));
            return if (group.intent)(state) {
                Press
            } else {
                Handled
            };
        }
        Intent::Submit(ticket) => {
            field.allows(Access::Host)
                && group.intent_for(&field, button) == Some(intent)
                && group.publish_submit(&field, ticket)
        }
        Intent::Show(state) => {
            if !field.allows(Access::Pair) {
                if !field.allows(Access::Host) {
                    return Refused;
                }
                crate::input::focus_control(surface, button);
            }
            if !field.allows(Access::Pair)
                || field.editable().is_none()
                || group.intent_for(&field, button) != Some(intent)
                || !field.ivars().draft.borrow().matches(state.epoch)
            {
                return Refused;
            }
            (group.intent)(state)
        }
    };
    if dispatch { Press } else { Refused }
}

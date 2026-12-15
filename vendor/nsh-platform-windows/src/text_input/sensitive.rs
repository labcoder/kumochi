// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
//! Windows' [`Editors`]. RichEdit owns the draft; the app receives state, never text events.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use nsh_core::{
    EventKind,
    sensitive::{self, Editors, Refused, SensitiveState, SensitiveText, Ticket, wipe, wipe_units},
};
use windows::Win32::UI::{
    Controls::RichEdit::{EM_SETEDITSTYLE, EM_SETUNDOLIMIT, SES_USECTF},
    Input::Ime::CPS_CANCEL,
};

use super::{InputState, char_count, make_editor, notify_composition, report_caret, send};
use crate::{
    richedit::{Editor, Notes},
    surface::Surface,
    view::{NshView, WeakView},
};

pub(super) struct Admission {
    root: WeakView,
    generation: u64,
    observed: bool,
}

thread_local! {
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
    static INPUTS: RefCell<Rc<[Weak<InputState>]>> = RefCell::default();
}

/// Installs Windows' editors on this UI thread, once.
pub(crate) fn install() {
    if !INSTALLED.replace(true) {
        sensitive::install(Rc::new(WindowsEditors));
    }
}

fn inputs() -> impl Iterator<Item = Rc<InputState>> {
    let fields = INPUTS.with_borrow(Rc::clone);
    (0..fields.len()).filter_map(move |i| fields[i].upgrade())
}

impl InputState {
    pub(super) fn is_sensitive(&self) -> bool {
        self.sensitive.get().is_some()
    }

    pub(super) fn become_sensitive(&self, surface: &Surface) {
        if self.is_sensitive() {
            return;
        }
        let composing = self.is_composing();
        self.sensitive.set(Some(SensitiveState::default()));
        if composing {
            notify_composition(surface, CPS_CANCEL);
        }
        let was_gdi = self.use_gdi.replace(false);
        if composing || was_gdi {
            // Neither a pending TSF composition nor the GDI raster path can carry over.
            self.editor.replace(make_editor(
                surface.hwnd(),
                self.id,
                self.view.clone(),
                self.me.clone(),
                self.bits(),
            ));
            self.applied_lcid.set(None);
        }
        self.composing.set(None);
        if let Some(text) = self.composed.take() {
            wipe(&mut text.into_bytes());
        }
        if let Some((text, _)) = self.pending.take() {
            wipe(&mut text.into_bytes());
        }
        self.count.set(0);
        self.reported.set((0, 0));
        self.pending_inserted.set(None);
        wipe(&mut self.reported_text.take().into_bytes());
        self.with_editor(|e| {
            e.send(EM_SETUNDOLIMIT, 0, 0);
            e.send(EM_SETEDITSTYLE, 0, SES_USECTF as isize);
            if (composing || was_gdi) && self.focused.get() && self.active.get() {
                e.set_focus(true);
            }
        });
        INPUTS.set(
            inputs()
                .map(|i| i.me.clone())
                .chain([self.me.clone()])
                .collect(),
        );
        self.empty();
    }

    fn moved(&self, shown: Option<bool>) -> SensitiveState {
        let old = self.sensitive.get().unwrap_or_default();
        let state = SensitiveState {
            filled: !self.with_editor(Editor::is_empty).unwrap_or(true),
            shown: shown.unwrap_or(old.shown),
            epoch: sensitive::next_epoch(),
        };
        self.sensitive.set(Some(state));
        if state.shown != old.shown {
            self.drawn.borrow_mut().take();
            self.apply_formats();
        }
        state
    }

    pub(super) fn announce(&self, shown: Option<bool>) {
        let state = self.moved(shown);
        if let (Some(surface), Some(view)) = (Surface::by_key(self.surface), self.view.upgrade())
            && self.admitted(&surface, &view).is_some()
        {
            send(&surface, &view, EventKind::SensitiveChange, || {
                state.to_payload()
            });
            view.changed();
        }
    }

    pub(super) fn empty(&self) -> bool {
        let emptied = self
            .with_editor(|e| {
                let emptied = e.try_set_text("") && e.text_len() == Some(0);
                e.take_notes();
                emptied
            })
            .unwrap_or(false);
        self.drawn.borrow_mut().take();
        if !emptied {
            self.editor.replace(None);
            self.admission.take();
        }
        emptied
    }

    fn admitted(&self, surface: &Surface, view: &NshView) -> Option<u64> {
        let admission = self.admission.borrow();
        let admission = admission.as_ref()?;
        let root = live_root(surface, view)?;
        admission.root.ptr_eq(&root).then_some(admission.generation)
    }

    fn retire(&self, surface: &Surface, view: &NshView) {
        self.pending_focus.set(false);
        self.admission.take();
        if self.focused.get() {
            super::drop_quietly(surface, view);
            crate::input::set_state(surface, view, super::state::FOCUSED, false);
        }
        self.empty();
        self.moved(Some(false));
        view.changed();
    }
}

/// [`super::process`] for a sensitive field: what RichEdit noted becomes a state report.
pub(super) fn process(
    surface: &Surface,
    view: &NshView,
    input: &InputState,
    notes: &Notes,
) -> bool {
    let changed = notes.changed || notes.composition_end;
    if changed {
        input.with_editor(Editor::invalidate_empty);
        input.follow_limit();
    }
    input.keep_left();
    if changed || notes.selection {
        input.wake_caret();
        input.announce(None);
    }
    report_caret(surface, view, input);
    input.report_scroll();
    view.changed();
    changed
}

impl Drop for InputState {
    fn drop(&mut self) {
        if self.is_sensitive() {
            self.empty();
        }
    }
}

fn live_root(surface: &Surface, view: &NshView) -> Option<NshView> {
    let mut root = view.clone();
    loop {
        let state = root.state();
        if state.style.hidden
            || state.concealed
            || state.popping
            || state.live.as_ref().is_some_and(|l| l.dying())
        {
            return None;
        }
        drop(state);
        match root.parent_view() {
            Some(parent) => root = parent,
            None => break,
        }
    }
    if !view.attached() || !crate::app_window::accepts_selection(surface, &root) {
        return None;
    }
    if root == surface.root
        && surface
            .environment
            .get()
            .window_state
            .is_some_and(|s| !s.visible || s.minimized)
    {
        return None;
    }
    let hwnd = crate::app_window::hwnd_showing(surface, &root);
    (hwnd.is_invalid() || crate::window::is_paintable(hwnd)).then_some(root)
}

pub(super) fn live(surface: &Surface, view: &NshView) -> bool {
    super::input_of(view)
        .and_then(|i| i.admitted(surface, view))
        .is_some()
}

pub(crate) fn key_owner(surface: &Surface, window: nsh_core::NodeId) -> Option<u64> {
    let field = super::focused(surface)?;
    let input = super::input_of(&field)?;
    let admission = input.admission.borrow();
    let owner = admission.as_ref()?;
    (owner.root.upgrade()?.id() == window).then_some(owner.generation)
}

pub(crate) fn sync(surface: &Surface) {
    for input in inputs() {
        if input.surface != surface.key() {
            continue;
        }
        let Some(field) = input.view.upgrade() else {
            continue;
        };
        let root = live_root(surface, &field);
        if input
            .admission
            .borrow()
            .as_ref()
            .is_some_and(|old| root.as_ref().is_none_or(|r| !old.root.ptr_eq(r)))
        {
            input.retire(surface, &field);
        }
        let Some(root) = root.filter(|_| input.editor.borrow().is_some()) else {
            continue;
        };
        let observing = field.state().events.contains(EventKind::SensitiveChange);
        let changed = {
            let mut slot = input.admission.borrow_mut();
            let current = slot.get_or_insert_with(|| Admission {
                root: root.downgrade(),
                generation: sensitive::next_epoch(),
                observed: false,
            });
            std::mem::replace(&mut current.observed, observing) != observing
        };
        if changed {
            input.announce(None);
        }
        if input.pending_focus.take() {
            super::focus(&field);
        }
    }
}

pub(crate) fn within(
    surface: &Surface,
    view: &NshView,
) -> impl Iterator<Item = (Rc<InputState>, NshView)> {
    inputs()
        .filter(move |i| i.surface == surface.key())
        .filter_map(move |input| {
            let field = input.view.upgrade()?;
            crate::input::holds(view, &field).then_some((input, field))
        })
}

pub(crate) fn retire_within(surface: &Surface, view: &NshView) {
    for (input, field) in within(surface, view) {
        input.retire(surface, &field);
    }
}

pub(crate) fn reparented(surface: &Surface, view: &NshView) {
    for (input, field) in within(surface, view) {
        if input.admission.borrow().is_some() && input.admitted(surface, &field).is_none() {
            input.retire(surface, &field);
        }
    }
}

pub(super) fn window_left(surface: &Surface) {
    for (input, _) in within(surface, &surface.input_root()) {
        input.announce(Some(false));
    }
}

fn find(ticket: Ticket) -> Result<(NshView, Rc<InputState>), Refused> {
    inputs()
        .filter(|input| input.id == ticket.node)
        .find_map(|input| {
            if input.sensitive.get()?.epoch != ticket.epoch
                || !input.admission.borrow().as_ref()?.observed
            {
                return None;
            }
            let surface = Surface::by_key(input.surface)?;
            let view = input
                .view
                .upgrade()
                .filter(|view| input.admitted(&surface, view).is_some())?;
            let notes = input.with_editor(Editor::take_notes)?;
            if notes.changed || notes.selection || notes.composition_end {
                process(&surface, &view, &input, &notes);
                return None;
            }
            Some((view, input))
        })
        .ok_or(Refused::Stale)
}

pub(super) struct WindowsEditors;

impl Editors for WindowsEditors {
    fn take(&self, ticket: Ticket) -> Result<(SensitiveText, SensitiveState), Refused> {
        let (view, input) = find(ticket)?;
        let text = input
            .with_editor(Editor::sensitive_text)
            .flatten()
            .ok_or(Refused::Stale)?;
        consume(&view, &input).map(|state| (text, state))
    }

    fn fill(&self, ticket: Ticket, text: &SensitiveText) -> Result<SensitiveState, Refused> {
        let (view, input) = find(ticket)?;
        let (editable, multiline, max) = {
            let c = input.config.borrow();
            (c.editable, c.multiline, c.max_length)
        };
        if !editable
            || text.as_str().contains(['\0', '\r'])
            || (!multiline && text.as_str().contains('\n'))
        {
            return Err(Refused::Stale);
        }
        let mut lost = false;
        let result = input
            .with_editor(|e| {
                e.with_text_wiped(|old| {
                    let (a, b) = e.try_selection(old.len()).ok_or(Refused::Stale)?;
                    let (left, right) = (&old[..a as usize], &old[b as usize..]);
                    if max.is_some_and(|max| {
                        char_count(left) + text.as_str().chars().count() + char_count(right)
                            > max as usize
                    }) {
                        return Err(Refused::TooLong);
                    }
                    let mut wide = Vec::with_capacity(old.len() + text.as_str().len() + 1);
                    wide.extend_from_slice(left);
                    wide.extend(
                        text.as_str()
                            .encode_utf16()
                            .map(|u| if u == 10 { 13 } else { u }),
                    );
                    let caret = wide.len() as u32;
                    wide.extend_from_slice(right);
                    wide.push(0);
                    let _drawing = e.drawing();
                    let accepted = e.try_set_units(&wide)
                        && e.try_set_selection(caret, caret)
                        && e.with_text_wiped(|units| units == &wide[..wide.len() - 1])
                            == Some(true);
                    if !accepted {
                        wide.clear();
                        wide.extend_from_slice(old);
                        wide.push(0);
                        lost = !e.try_set_units(&wide) || !e.try_set_selection(a, b);
                    }
                    wipe_units(&mut wide);
                    e.take_notes();
                    accepted.then_some(()).ok_or(Refused::Stale)
                })
            })
            .flatten()
            .ok_or(Refused::Stale)?;
        if lost {
            input.editor.replace(None);
            input.admission.take();
            input.drawn.borrow_mut().take();
            view.changed();
        }
        result?;
        input.follow_limit();
        let state = input.moved(Some(false));
        view.changed();
        Ok(state)
    }

    fn show(&self, ticket: Ticket, shown: bool) -> Result<SensitiveState, Refused> {
        let (view, input) = find(ticket)?;
        let state = input.moved(Some(shown));
        view.changed();
        Ok(state)
    }

    fn clear(&self, ticket: Ticket) -> Result<SensitiveState, Refused> {
        let (view, input) = find(ticket)?;
        consume(&view, &input)
    }
}

fn consume(view: &NshView, input: &InputState) -> Result<SensitiveState, Refused> {
    let emptied = input.empty();
    let state = input.moved(Some(false));
    view.changed();
    emptied.then_some(state).ok_or(Refused::Stale)
}

#[cfg(test)]
mod tests;

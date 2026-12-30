// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
//! Windows' [`Editors`]. RichEdit owns the draft; the app receives state, never text events.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use nsh_core::{
    EventKind,
    sensitive::{
        self, Editors, Refused, SensitiveState, SensitiveText, Ticket, Took, wipe, wipe_units,
    },
};
use windows::Win32::UI::{
    Controls::{
        EM_EMPTYUNDOBUFFER,
        RichEdit::{EM_SETEDITSTYLE, EM_SETUNDOLIMIT, SES_USECTF, TXTBIT_MAXLENGTHCHANGE},
    },
    Input::Ime::CPS_CANCEL,
};

use super::{InputState, char_count, make_editor, notify_composition, report_caret, send};
use crate::{
    richedit::{Editor, Notes},
    surface::Surface,
    view::{NshView, WeakView},
};

mod group;
pub(crate) mod turn;
use group::Access;
pub(super) use group::Group;
pub use group::bind_sensitive;
pub(crate) use group::{Activation, PressFocus, activate_button, button_down, eye_left};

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

/// Whether a sensitive input may live on this thread, as the thread's hook may read it: true
/// while the list is being changed.
pub(crate) fn any_input() -> bool {
    INPUTS.with(|fields| {
        fields
            .try_borrow()
            .map_or(true, |fields| fields.iter().any(|f| f.strong_count() > 0))
    })
}

fn inputs() -> impl Iterator<Item = Rc<InputState>> {
    let fields = INPUTS.with_borrow(Rc::clone);
    (0..fields.len()).filter_map(move |i| fields[i].upgrade())
}

impl InputState {
    /// A new focus interval: the field's generation moves on, and every key turn of the old one
    /// ends here, once ([`turn::cancel`]).
    pub(super) fn entered_focus(&self) {
        turn::cancel();
        if let Some(admission) = self.admission.borrow_mut().as_mut() {
            admission.generation = sensitive::next_epoch();
        }
    }

    /// The most text RichEdit may hold now, in UTF-16 units: a masked key's limit is RichEdit's
    /// own, so a character over it never goes in and the key is not read back to cut it.
    pub(super) fn limit_of(&self, e: &Editor) -> u32 {
        let Some(max) = self.config.borrow().max_length else {
            return i32::MAX as u32;
        };
        let (units, chars) = e
            .with_text_wiped(|units| (units.len(), char_count(units)))
            .unwrap_or((0, 0));
        let room = (max as usize).saturating_sub(chars);
        (units + room).min(i32::MAX as usize) as u32
    }

    /// Sets RichEdit's limit for the text it holds now ([`Self::limit_of`]).
    fn follow_limit(&self) {
        if self.config.borrow().max_length.is_none() {
            return;
        }
        self.with_editor(|e| {
            let units = self.limit_of(e);
            if e.props().max_length != units {
                e.update(|p| p.max_length = units, TXTBIT_MAXLENGTHCHANGE);
            }
        });
    }

    pub(super) fn is_sensitive(&self) -> bool {
        self.sensitive.get().is_some()
    }

    pub(super) fn become_sensitive(&self, surface: &Surface) {
        if self.is_sensitive() {
            return;
        }
        let composing = self.is_composing();
        self.sensitive.set(Some(SensitiveState {
            visit: sensitive::next_epoch(),
            epoch: sensitive::next_epoch(),
            ..Default::default()
        }));
        if composing && let Some(view) = self.view.upgrade() {
            notify_composition(surface, &view, CPS_CANCEL);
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
        if let Some((text, _, _)) = self.pending.take() {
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
        self.publish(!self.with_editor(Editor::is_empty).unwrap_or(true), shown)
    }

    fn publish(&self, filled: bool, shown: Option<bool>) -> SensitiveState {
        let old = self.sensitive.get().unwrap_or_default();
        let state = SensitiveState {
            visit: old.visit,
            filled,
            shown: filled && shown.unwrap_or(old.shown),
            epoch: sensitive::next_epoch(),
        };
        self.invalidate_selection(old.shown && state.shown && filled);
        self.sensitive.set(Some(state));
        if state.shown != old.shown {
            self.drawn.borrow_mut().take();
            self.apply_formats();
        }
        state
    }

    pub(super) fn announce(&self, shown: Option<bool>) -> SensitiveState {
        let state = self.moved(shown);
        if let (Some(surface), Some(view)) = (Surface::by_key(self.surface), self.view.upgrade())
            && self.admitted(&surface, &view).is_some()
        {
            send(&surface, &view, EventKind::SensitiveChange, || {
                state.to_payload()
            });
            view.changed();
        }
        state
    }

    pub(super) fn empty(&self) -> bool {
        self.invalidate_selection(false);
        let emptied = self
            .with_editor(|e| {
                let emptied = e.try_set_text("") && e.text_len() == Some(0);
                e.send(EM_EMPTYUNDOBUFFER, 0, 0);
                e.take_notes();
                emptied
            })
            .unwrap_or(false);
        self.drawn.borrow_mut().take();
        if !emptied {
            self.discard_editor();
        }
        emptied
    }

    fn discard_editor(&self) {
        if self.editor.take().is_none() {
            return;
        }
        self.renew_visit();
        self.announce(Some(false));
        self.admission.take();
        self.end_binding();
    }

    fn renew_visit(&self) {
        if let Some(mut state) = self.sensitive.get() {
            state.visit = sensitive::next_epoch();
            self.sensitive.set(Some(state));
        }
    }

    fn admitted(&self, surface: &Surface, view: &NshView) -> Option<u64> {
        if !self.binding_live() {
            return None;
        }
        let admission = self.admission.borrow();
        let admission = admission.as_ref()?;
        let root = live_root(surface, view)?;
        admission.root.ptr_eq(&root).then_some(admission.generation)
    }

    fn retire(&self, surface: &Surface, view: &NshView) {
        self.end_binding();
        super::cancel_pending(surface, view);
        self.awaiting_first_admission.set(false);
        self.admission.take();
        if self.focused.get() {
            super::drop_quietly(surface, view);
            crate::input::set_state(surface, view, super::state::FOCUSED, false);
        }
        if self.empty() {
            self.renew_visit();
            self.moved(Some(false));
        }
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

pub(super) fn live_root(surface: &Surface, view: &NshView) -> Option<NshView> {
    let mut root = view.clone();
    loop {
        let state = root.state();
        if state.style.hidden
            || state.concealed
            || state.inactive_screen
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

/// The focus a key removed for `window` finds, read without side effects for the thread's hook:
/// `Ok(None)` when no sensitive field of that root has the focus, else the generation of its live
/// focus interval, if it is live. `Err` when that state is being changed right now.
pub(crate) fn focus_at_removal(
    surface: &Surface,
    window: nsh_core::NodeId,
) -> Result<Option<Option<u64>>, ()> {
    let view = super::FOCUS
        .with(|f| {
            f.try_borrow()
                .map(|f| f.get(&surface.key()).and_then(|f| f.view.clone()))
        })
        .map_err(drop)?;
    let Some(view) = view else {
        return Ok(None);
    };
    let Some(input) = view.try_state().ok_or(())?.input.clone() else {
        return Ok(None);
    };
    if !input.is_sensitive() {
        return Ok(None);
    }
    let mut top = view;
    while let Some(parent) = top.parent_view() {
        top = parent;
    }
    let root = if top == surface.root {
        nsh_core::ROOT_ID
    } else {
        top.try_state().ok_or(())?.id
    };
    if root != window {
        return Ok(None);
    }
    let admission = input.admission.try_borrow().map_err(drop)?;
    Ok(Some(
        admission
            .as_ref()
            .filter(|a| input.active.get() && a.root.ptr_eq(&top))
            .map(|a| a.generation),
    ))
}

/// Types a field key's `units`, `count` times, as one edit: only into the field whose focus
/// interval `owner` the key went down in, while it still owns its keys, whole or not at all. A
/// key that types nothing holds its press ended.
pub(super) fn type_turn(
    surface: &Rc<Surface>,
    owner: Option<u64>,
    units: &[u16],
    count: usize,
    event: &crate::input::KeyEvent,
) {
    let typed = owner.is_some_and(|generation| {
        let Some(view) = super::receiving(surface) else {
            return false;
        };
        let Some(input) = super::input_of(&view) else {
            return false;
        };
        input.type_units(surface, &view, generation, units, count)
    });
    if !typed {
        crate::input::hold_edit_key(surface, event);
    }
}

impl InputState {
    fn type_units(
        &self,
        surface: &Rc<Surface>,
        view: &NshView,
        generation: u64,
        units: &[u16],
        count: usize,
    ) -> bool {
        let owns = || self.owns_turn(surface, view, generation);
        if !owns() {
            return false;
        }
        crate::input::key_typed(surface);
        if let Some(notes) = self.with_editor(Editor::take_notes)
            && (notes.changed || notes.selection || notes.composition_end)
        {
            process(surface, view, self, &notes);
        }
        let mut text = Vec::with_capacity(units.len() * count);
        for _ in 0..count {
            text.extend_from_slice(units);
        }
        let max = self.config.borrow().max_length;
        let before = || {
            let quiet = self.with_editor(Editor::has_sensitive_notes) == Some(false);
            (quiet && owns()).then_some(()).ok_or(Refused::Stale)
        };
        let result = self.splice(view, &text, max, &before, &owns);
        wipe_units(&mut text);
        if result.is_err() {
            return false;
        }
        self.typed(surface, view);
        true
    }

    /// After a typing edit went in: the shown state is kept, the new state published, and the
    /// caret and scroll follow.
    fn typed(&self, surface: &Surface, view: &NshView) {
        self.with_editor(Editor::invalidate_empty);
        self.follow_limit();
        self.wake_caret();
        self.announce(None);
        process(surface, view, self, &Notes::default());
    }

    /// Puts `insert` in place of the selection, whole or not at all: refused when the result would
    /// pass `max` characters, when `before` refuses just before the write, or when `during` stops
    /// holding as it is written; a failed write puts the old draft and selection back. The one
    /// writer of a sensitive draft's text: `fill` and typing.
    fn splice(
        &self,
        view: &NshView,
        insert: &[u16],
        max: Option<u32>,
        before: &dyn Fn() -> Result<(), Refused>,
        during: &dyn Fn() -> bool,
    ) -> Result<(), Refused> {
        let mut lost = false;
        let result = self
            .with_editor(|e| {
                e.with_text_wiped(|old| {
                    let (a, b) = e.try_selection(old.len()).ok_or(Refused::Stale)?;
                    let (left, right) = (&old[..a as usize], &old[b as usize..]);
                    if max.is_some_and(|max| {
                        char_count(left) + char_count(insert) + char_count(right) > max as usize
                    }) {
                        return Err(Refused::TooLong);
                    }
                    let mut wide = Vec::with_capacity(old.len() + insert.len() + 1);
                    wide.extend_from_slice(left);
                    wide.extend_from_slice(insert);
                    let caret = wide.len() as u32;
                    wide.extend_from_slice(right);
                    wide.push(0);
                    let _drawing = e.drawing();
                    if let Err(error) = before() {
                        wipe_units(&mut wide);
                        return Err(error);
                    }
                    let epoch = self.sensitive.get().map(|s| s.epoch);
                    let accepted = e.try_set_units(&wide)
                        && during()
                        && e.try_set_selection(caret, caret)
                        && e.with_text_wiped(|units| units == &wide[..wide.len() - 1])
                            == Some(true);
                    if !during() {
                        wipe_units(&mut wide);
                        lost = epoch.is_some() && self.sensitive.get().map(|s| s.epoch) == epoch;
                        return Err(Refused::Stale);
                    }
                    if !accepted {
                        wipe_units(&mut wide);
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
            self.discard_editor();
            self.drawn.borrow_mut().take();
            view.changed();
        }
        result
    }
}

pub(crate) fn key_owner(surface: &Surface, window: nsh_core::NodeId) -> Option<u64> {
    let field = super::focused(surface)?;
    let input = super::input_of(&field)?;
    let admission = input.admission.borrow();
    let owner = admission.as_ref()?;
    (input.active.get() && owner.root.upgrade()?.id() == window).then_some(owner.generation)
}

pub(crate) struct EditTarget {
    input: Weak<InputState>,
    draft: Option<(Ticket, u64)>,
    spent: Cell<bool>,
}

impl EditTarget {
    pub(super) fn capture(surface: &Surface, input: &InputState) -> Option<Self> {
        let draft = if let Some(state) = input.sensitive.get() {
            let ticket = Ticket {
                node: input.id,
                epoch: state.epoch,
            };
            let generation = key_owner(surface, surface.input_root().id())?;
            Some((ticket, generation))
        } else {
            None
        };
        let target = Self {
            input: input.me.clone(),
            draft,
            spent: Cell::new(false),
        };
        target.current(surface).then_some(target)
    }

    pub(crate) fn current(&self, surface: &Surface) -> bool {
        let Some(input) = self.input.upgrade() else {
            return false;
        };
        if input.surface != surface.key() || self.spent.get() {
            return false;
        }
        let Some(view) = input.view.upgrade() else {
            return false;
        };
        if !super::input_of(&view).is_some_and(|current| Rc::ptr_eq(&input, &current)) {
            return false;
        }
        let Some((ticket, generation)) = self.draft else {
            return view.attached() && !input.is_sensitive();
        };
        input.focused.get()
            && input.config.borrow().editable
            && !crate::system::dialog_shown(surface)
            && input.command_ready()
            && key_owner(surface, surface.input_root().id()) == Some(generation)
            && find(ticket).is_ok_and(|(current, _)| current == view)
    }

    pub(crate) fn choose(&self, surface: &Surface) -> bool {
        self.current(surface) && !self.spent.replace(true)
    }
}

pub(crate) fn retire_revoked(surface: &Surface) {
    for input in inputs() {
        if input.surface == surface.key()
            && !input.binding_live()
            && input.admission.borrow().is_some()
            && let Some(field) = input.view.upgrade()
        {
            input.retire(surface, &field);
        }
    }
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
        if input.admission.borrow().as_ref().is_some_and(|old| {
            !input.binding_live() || root.as_ref().is_none_or(|r| !old.root.ptr_eq(r))
        }) {
            input.retire(surface, &field);
        }
        if !input.binding_live() {
            continue;
        }
        let Some(root) = root.filter(|_| input.editor.borrow().is_some()) else {
            continue;
        };
        input.awaiting_first_admission.set(false);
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
    }
    super::admit_focus(surface);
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

pub(crate) fn leave_screen(surface: &Surface, screen: &NshView) {
    for (input, field) in within(surface, screen) {
        let focused = input.focused.get();
        input.retire(surface, &field);
        if focused {
            send(surface, &field, EventKind::Blur, || {
                nsh_core::EventPayload::None
            });
        }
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

pub(crate) fn covered(surface: &Surface, root: &NshView) {
    for (input, _) in within(surface, root) {
        if input.group.get().is_some() {
            input.announce(Some(false));
        }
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

type Permit<'a> = Option<&'a dyn Fn() -> bool>;

impl WindowsEditors {
    fn take_draft(
        ticket: Ticket,
        permit: Permit<'_>,
        into: &mut [u8],
    ) -> Result<(Took, SensitiveState), Refused> {
        let (view, input) = find(ticket)?;
        input.check(ticket, Access::Host, permit)?;
        if input.paste_pending() || input.is_composing() {
            return Err(Refused::Stale);
        }
        let took = input
            .with_editor(|e| e.with_text_wiped(|units| write_draft(units, into)))
            .flatten()
            .ok_or(Refused::Stale)??;
        let clear = || {
            if input.paste_pending() || input.is_composing() {
                return Err(Refused::Stale);
            }
            input.check(ticket, Access::Host, permit)?;
            consume(&view, &input)
        };
        clear()
            .map(|state| (took, state))
            .inspect_err(|_| into.fill(0))
    }

    fn fill_draft(
        ticket: Ticket,
        text: &SensitiveText,
        permit: Permit<'_>,
    ) -> Result<SensitiveState, Refused> {
        let (view, input) = find(ticket)?;
        input.check(ticket, Access::Field, permit)?;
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
        let mut insert = draft_units(text.as_str());
        let result = input.splice(
            &view,
            &insert,
            max,
            &|| input.check(ticket, Access::Field, permit),
            &|| input.authorize(ticket, Access::Field, permit).is_ok(),
        );
        wipe_units(&mut insert);
        result?;
        input.follow_limit();
        let state = input.moved(Some(false));
        view.changed();
        Ok(state)
    }

    fn show_draft(
        ticket: Ticket,
        shown: bool,
        permit: Permit<'_>,
    ) -> Result<SensitiveState, Refused> {
        let (view, input) = find(ticket)?;
        let access = if shown { Access::Pair } else { Access::Host };
        input.check(ticket, access, permit)?;
        let filled = !input.with_editor(Editor::is_empty).ok_or(Refused::Stale)?;
        if shown && (!filled || input.paste_pending()) {
            return Err(Refused::Stale);
        }
        input.check(ticket, access, permit)?;
        let state = input.publish(filled, Some(shown));
        view.changed();
        Ok(state)
    }
}

impl Editors for WindowsEditors {
    fn take_into_if(
        &self,
        ticket: Ticket,
        into: &mut [u8],
        live: &dyn Fn() -> bool,
    ) -> Result<(Took, SensitiveState), Refused> {
        Self::take_draft(ticket, Some(live), into)
    }
    fn fill(&self, ticket: Ticket, text: &SensitiveText) -> Result<SensitiveState, Refused> {
        Self::fill_draft(ticket, text, None)
    }
    fn fill_if(
        &self,
        ticket: Ticket,
        text: &SensitiveText,
        live: &dyn Fn() -> bool,
    ) -> Result<SensitiveState, Refused> {
        Self::fill_draft(ticket, text, Some(live))
    }
    fn show(&self, ticket: Ticket, shown: bool) -> Result<SensitiveState, Refused> {
        Self::show_draft(ticket, shown, None)
    }
    fn show_if(
        &self,
        ticket: Ticket,
        shown: bool,
        live: &dyn Fn() -> bool,
    ) -> Result<SensitiveState, Refused> {
        Self::show_draft(ticket, shown, Some(live))
    }

    fn clear(&self, ticket: Ticket) -> Result<SensitiveState, Refused> {
        let (view, input) = find(ticket)?;
        consume(&view, &input)
    }
}

fn write_draft(units: &[u16], into: &mut [u8]) -> Result<Took, Refused> {
    let scalars = || char::decode_utf16(units.iter().copied());
    let len = scalars().try_fold(0, |n, c| {
        c.map(|c| n + c.len_utf8()).map_err(|_| Refused::Stale)
    })?;
    if len > into.len() {
        into.fill(0);
        return Ok(Took::TooLong);
    }
    let mut at = 0;
    for c in scalars().flatten() {
        let c = if c == '\r' { '\n' } else { c };
        at += c.encode_utf8(&mut into[at..]).len();
    }
    Ok(Took::Draft { len })
}

/// `text` as the field's UTF-16, a line feed as RichEdit's carriage return, in one allocation
/// made before any unit is written, so no grown-out copy of a key is left unwiped.
fn draft_units(text: &str) -> Vec<u16> {
    // UTF-16 never takes more units than UTF-8 takes bytes.
    let mut units = Vec::with_capacity(text.len());
    units.extend(text.encode_utf16().map(|u| if u == 10 { 13 } else { u }));
    units
}

/// Takes or clears the draft: every key turn of the field's interval ends with it, so a key
/// removed or held before cannot type into the next draft.
fn consume(view: &NshView, input: &InputState) -> Result<SensitiveState, Refused> {
    turn::cancel();
    if !input.empty() {
        view.changed();
        return Err(Refused::Stale);
    }
    let state = input.moved(Some(false));
    view.changed();
    Ok(state)
}

#[cfg(test)]
pub(crate) mod tests;

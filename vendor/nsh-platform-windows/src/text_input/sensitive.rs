// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
//! Windows' editors of sensitive inputs ([`nsh_core::sensitive`]). A sensitive field keeps its
//! text in RichEdit only: it reports [`EventKind::SensitiveChange`] (filled, shown, epoch) where
//! another field reports its text, keeps no undo, runs no text service or IME, asks the app for a
//! paste ([`EventKind::PasteRequest`]) without touching the clipboard, and never copies or cuts.
//! Its text leaves RichEdit only through [`Editors::take`], into a wiped buffer.

use std::{cell::Cell, rc::Rc};

use nsh_core::{
    EventKind,
    sensitive::{self, Editors, Refused, SensitiveState, SensitiveText, Ticket, wipe_units},
};
use windows::Win32::UI::Controls::RichEdit::{EM_SETEDITSTYLE, EM_SETUNDOLIMIT, SES_USECTF};

use super::{EM_REPLACESEL, InputState, input_of, report_caret, send};
use crate::{
    richedit::{Editor, Notes},
    surface::Surface,
    view::NshView,
};

/// RichEdit's limit for a sensitive input's \`maxLength\`.
// shortcut: counts UTF-16 units, so a character outside the BMP takes two; counting characters
// would read the text after every edit. Upgrade if a secret format needs such characters.
pub(super) fn limit(max: u32) -> u32 {
    max.min(i32::MAX as u32)
}

thread_local! {
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}

/// Installs Windows' editors on this UI thread, once.
pub(crate) fn install() {
    if !INSTALLED.replace(true) {
        sensitive::install(Rc::new(WindowsEditors));
    }
}

impl InputState {
    pub(super) fn is_sensitive(&self) -> bool {
        self.sensitive.get().is_some()
    }

    /// Turns the field sensitive, once: no undo and no text services from now on, empty, hidden,
    /// with a fresh epoch.
    pub(super) fn become_sensitive(&self) {
        if self.is_sensitive() {
            return;
        }
        self.with_editor(|e| {
            e.send(EM_SETUNDOLIMIT, 0, 0);
            e.send(EM_SETEDITSTYLE, 0, SES_USECTF as isize);
            e.set_text("");
            e.take_notes();
        });
        self.sensitive.set(Some(SensitiveState {
            filled: false,
            shown: false,
            epoch: sensitive::next_epoch(),
        }));
        self.drawn.borrow_mut().take();
    }

    /// A change the contract lists: a fresh epoch, whether it holds text, and \`shown\` when it
    /// changes.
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

    /// Replaces the text with nothing, without a word.
    fn empty(&self) {
        self.with_editor(|e| {
            e.set_text("");
            e.take_notes();
        });
    }
}

/// Reports a changed sensitive field: its state, never its text.
pub(super) fn report(surface: &Surface, view: &NshView, input: &InputState) {
    let state = input.moved(None);
    send(surface, view, EventKind::SensitiveChange, || {
        state.to_payload()
    });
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
    }
    input.keep_left();
    if changed || notes.selection {
        input.wake_caret();
        report(surface, view, input);
    }
    report_caret(surface, view, input);
    input.report_scroll();
    view.changed();
    changed
}

/// Asks the app for a paste ([`nsh_core::PasteBehavior::Request`]): nothing reads the clipboard.
pub(super) fn paste_requested(surface: &Surface, view: &NshView) {
    send(surface, view, EventKind::PasteRequest, || {
        nsh_core::EventPayload::None
    });
}

impl Drop for InputState {
    fn drop(&mut self) {
        if self.is_sensitive() {
            self.empty();
        }
    }
}

/// Finds the field a ticket is for, on any surface of this thread, while its epoch is the ticket's.
fn find(ticket: Ticket) -> Result<(NshView, Rc<InputState>), Refused> {
    Surface::all()
        .iter()
        .filter_map(|surface| surface.view(ticket.node))
        .find_map(|view| {
            let input = input_of(&view)?;
            let current = input.sensitive.get()?.epoch == ticket.epoch;
            current.then_some((view, input))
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
        input.empty();
        let state = input.moved(Some(false));
        view.changed();
        Ok((text, state))
    }

    fn fill(&self, ticket: Ticket, text: &SensitiveText) -> Result<SensitiveState, Refused> {
        let (view, input) = find(ticket)?;
        // A UTF-16 unit per byte at most: the buffer never reallocates.
        let mut wide = Vec::with_capacity(text.as_str().len() + 1);
        wide.extend(text.as_str().encode_utf16().chain(Some(0)));
        let max = input.config.borrow().max_length;
        if let Some(max) = max {
            let len = input.with_editor(Editor::text_len).flatten().unwrap_or(0);
            let (start, end) = input.selection();
            let kept = len.saturating_sub((end - start) as usize);
            if kept + wide.len() - 1 > limit(max) as usize {
                wipe_units(&mut wide);
                return Err(Refused::TooLong);
            }
        }
        input.moved(Some(false));
        // No undo step: the text goes in as the field's own.
        input.with_editor(|e| {
            e.send(EM_REPLACESEL, 0, wide.as_ptr() as isize);
            e.take_notes();
            e.invalidate_empty();
        });
        wipe_units(&mut wide);
        let state = input.moved(None);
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
        input.empty();
        let state = input.moved(Some(false));
        view.changed();
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        EventPayload, InputConfig, MountItem, NodeId,
        geometry::{Bounds, Point, Points, Size},
    };
    use windows::Win32::UI::Controls::RichEdit::TXTBIT_USEPASSWORD;

    use super::{
        super::{EM_CANUNDO, blur_all, char_input, focus, paste, submit},
        *,
    };

    const MARKER: &str = "zq7Kx";

    /// A focused sensitive input on `surface`, listening to every event it may send.
    fn sensitive_input(
        surface: &Rc<Surface>,
        id: NodeId,
        max_length: Option<u32>,
    ) -> (NshView, Rc<InputState>) {
        let config = InputConfig {
            sensitive: true,
            secure: true,
            max_length,
            ..Default::default()
        };
        let mut m = surface.mounter.borrow_mut();
        for item in [
            MountItem::Create {
                id,
                kind: nsh_core::ViewKind::Input,
            },
            MountItem::Insert {
                parent: nsh_core::ROOT_ID,
                child: id,
                before: None,
            },
            MountItem::Input {
                id,
                config: Box::new(config),
            },
            MountItem::InputContent {
                id,
                content: Bounds::new(Point::default(), Size::new(Points(200.0), Points(40.0))),
            },
        ] {
            m.apply(surface, &item);
        }
        m.end_batch(surface);
        drop(m);
        let view = surface.view(id).expect("view");
        for kind in [
            EventKind::SensitiveChange,
            EventKind::ChangeText,
            EventKind::KeyPress,
            EventKind::SubmitEditing,
            EventKind::Paste,
            EventKind::PasteRequest,
            EventKind::SelectionChange,
        ] {
            view.state_mut().events.set(kind, true);
        }
        let input = input_of(&view).expect("input");
        focus(&view);
        (view, input)
    }

    fn ticket(id: NodeId, input: &InputState) -> Ticket {
        Ticket {
            node: id,
            epoch: input.sensitive.get().expect("sensitive").epoch,
        }
    }

    #[test]
    fn a_sensitive_input_reports_its_state_and_never_its_text() {
        let surface = Surface::new(Default::default());
        let (view, input) = sensitive_input(&surface, 40, None);
        surface.record_events();
        char_input(&surface, MARKER);
        submit(&surface, &view, &input, false);
        paste(&surface, &view, &input);
        let events = surface.take_events();
        let kinds: Vec<_> = events.iter().map(|(_, kind, _)| *kind).collect();
        assert_eq!(
            kinds,
            [
                EventKind::SensitiveChange,
                EventKind::KeyPress,
                EventKind::SubmitEditing,
                EventKind::PasteRequest,
            ]
        );
        let state = SensitiveState::from_payload(&events[0].2).expect("a state");
        assert_eq!((state.filled, state.shown), (true, false));
        assert_eq!(
            events[2].2,
            EventPayload::Text {
                text: String::new(),
                count: 0
            }
        );
        let printed = format!("{events:?}");
        assert!(!printed.contains(MARKER), "{printed}");
        assert_eq!(input.text(), "");
        assert_eq!(
            input.send(EM_CANUNDO, 0, 0).0.0,
            0,
            "an undo step keeps the text"
        );
        blur_all(&surface);
    }

    #[test]
    fn windows_editors_take_fill_show_and_clear_only_the_current_epoch() {
        let surface = Surface::new(Default::default());
        let (_view, input) = sensitive_input(&surface, 41, Some(6));
        let editors = WindowsEditors;
        char_input(&surface, "abc");
        let stale = ticket(41, &input);
        char_input(&surface, "d");
        assert_eq!(editors.take(stale).map(|_| ()), Err(Refused::Stale));
        let (text, state) = editors.take(ticket(41, &input)).expect("take");
        assert_eq!(text.as_str(), "abcd");
        assert_eq!((state.filled, state.shown), (false, false));
        assert!(input.with_editor(Editor::is_empty).expect("editor"));

        let state = editors
            .fill(ticket(41, &input), &SensitiveText::new("sk-12".into()))
            .expect("fill");
        assert!(state.filled);
        let over = SensitiveText::new("xy".into());
        assert_eq!(
            editors.fill(ticket(41, &input), &over).map(|_| ()),
            Err(Refused::TooLong)
        );
        let at_limit = SensitiveText::new("z".into());
        editors
            .fill(ticket(41, &input), &at_limit)
            .expect("the limit fits");

        let password = || {
            input
                .with_editor(|e| e.props().bits & TXTBIT_USEPASSWORD)
                .expect("editor")
        };
        assert_ne!(password(), 0);
        assert!(editors.show(ticket(41, &input), true).expect("show").shown);
        assert_eq!(password(), 0);
        assert!(!editors.show(ticket(41, &input), false).expect("hide").shown);
        assert_ne!(password(), 0);

        let (text, _) = editors.take(ticket(41, &input)).expect("take");
        assert_eq!(text.as_str(), "sk-12z");
        editors
            .fill(ticket(41, &input), &SensitiveText::new("again".into()))
            .expect("fill");
        let state = editors.clear(ticket(41, &input)).expect("clear");
        assert!(!state.filled);
        assert!(input.with_editor(Editor::is_empty).expect("editor"));
        assert_eq!(
            editors.show(
                Ticket {
                    node: 99,
                    epoch: state.epoch
                },
                true
            ),
            Err(Refused::Stale)
        );
        blur_all(&surface);
    }
}

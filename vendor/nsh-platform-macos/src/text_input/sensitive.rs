// Added for Kumochi: sensitive inputs (docs/development/shell-nsh.md).
//! A single-line responder without a field editor, undo storage or a text input client.

use super::*;
use nsh_core::{
    sensitive::{Editors, Refused, SensitiveState, SensitiveText, Ticket, Took, next_epoch},
    text_edit::{byte_to_utf16, next_cluster, prev_cluster, utf16_to_byte, word_left, word_right},
};
use objc2_core_graphics::CGContext;
use objc2_core_text::CTLine;
use std::ops::Range;

pub(crate) mod group;
use group::Access;
pub use group::bind_sensitive;

struct Draft {
    text: SensitiveText,
    anchor: usize,
    caret: usize,
    shown: bool,
    taken: bool,
    epoch: u64,
}

impl Draft {
    fn new() -> Self {
        Self {
            text: SensitiveText::new(String::new()),
            anchor: 0,
            caret: 0,
            shown: false,
            taken: false,
            epoch: next_epoch(),
        }
    }

    fn state(&self, visit: u64) -> SensitiveState {
        SensitiveState {
            visit,
            filled: !self.text.as_str().is_empty(),
            shown: self.shown,
            epoch: self.epoch,
        }
    }

    fn matches(&self, epoch: u64) -> bool {
        epoch == self.epoch
    }

    fn show(&mut self, shown: bool) -> bool {
        if shown && self.text.as_str().is_empty() {
            return false;
        }
        self.shown = shown;
        self.epoch = next_epoch();
        true
    }

    fn take(&mut self) -> SensitiveText {
        std::mem::replace(self, Self::new()).text
    }

    fn take_into(&mut self, into: &mut [u8], live: &dyn Fn() -> bool) -> Result<Took, Refused> {
        let bytes = self.text.as_str().as_bytes();
        let len = bytes.len();
        let took = if let Some(target) = into.get_mut(..len) {
            target.copy_from_slice(bytes);
            Took::Draft { len }
        } else {
            into.fill(0);
            Took::TooLong
        };
        if !live() {
            into.fill(0);
            return Err(Refused::Stale);
        }
        self.clear();
        self.taken = true;
        Ok(took)
    }

    fn clear(&mut self) {
        drop(self.take());
    }

    fn display(&self) -> Retained<NSString> {
        let text = self.text.as_str();
        if self.shown {
            NSString::from_str(text)
        } else {
            NSString::from_str(&"•".repeat(utf16_len(text)))
        }
    }

    fn range(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn selection(&self) -> (u32, u32) {
        let text = self.text.as_str();
        (
            byte_to_utf16(text, self.anchor),
            byte_to_utf16(text, self.caret),
        )
    }

    fn select(&mut self, anchor: u32, caret: u32) {
        let text = self.text.as_str();
        let endpoint = |units| cluster_edge(text, utf16_to_byte(text, units), true);
        self.set_range(endpoint(anchor), endpoint(caret));
    }

    fn set_range(&mut self, anchor: usize, caret: usize) {
        if (anchor, caret) != (self.anchor, self.caret) {
            self.anchor = anchor;
            self.caret = caret;
            self.epoch = next_epoch();
        }
    }

    fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        max: Option<u32>,
    ) -> Result<(), Refused> {
        let old = self.text.as_str();
        let (before, after) = (&old[..range.start], &old[range.end..]);
        if max.is_some_and(|max| char_len(before) + char_len(after) + char_len(text) > max as usize)
        {
            return Err(Refused::TooLong);
        }
        // Never grow a buffer containing the draft: the old allocation would escape the wipe.
        let mut next = String::with_capacity(before.len() + text.len() + after.len());
        next.push_str(before);
        next.push_str(text);
        let at = next.len();
        next.push_str(after);
        // The splice can join the replacement and its right neighbor into one cluster.
        self.caret = cluster_edge(&next, at, true);
        self.anchor = self.caret;
        self.shown &= !next.is_empty();
        self.taken = false;
        self.text = SensitiveText::new(next);
        self.epoch = next_epoch();
        Ok(())
    }

    fn fill(&mut self, text: &str, max: Option<u32>) -> Result<(), Refused> {
        self.replace(self.range(), text, max)?;
        self.shown = false;
        Ok(())
    }

    fn type_text(&mut self, chars: &NSString, max: Option<u32>) {
        let len = chars.length();
        if len == 0 || max.is_some_and(|m| len > 2 * m as usize) {
            return;
        }
        let mut text = String::with_capacity(3 * len);
        for scalar in char::decode_utf16((0..len).map(|i| chars.characterAtIndex(i))) {
            match scalar {
                Ok(c) if !c.is_control() && !matches!(c, '\u{f700}'..='\u{f8ff}') => text.push(c),
                _ => return drop(SensitiveText::new(text)),
            }
        }
        let text = SensitiveText::new(text);
        // Refuse a typing edit whole rather than clip it to a different character.
        self.replace(self.range(), text.as_str(), max).ok();
    }

    fn move_by(&mut self, key: &str, flags: NSEventModifierFlags) {
        let text = self.text.as_str();
        let range = self.range();
        let extend = flags.contains(NSEventModifierFlags::Shift);
        let forward = match key {
            "ArrowRight" | "End" | "ArrowDown" | "Delete" => true,
            "ArrowLeft" | "Home" | "ArrowUp" | "Backspace" => false,
            _ => return,
        };
        let to = if flags.contains(NSEventModifierFlags::Command)
            || matches!(key, "Home" | "End" | "ArrowUp" | "ArrowDown")
        {
            if forward { text.len() } else { 0 }
        } else if flags.contains(NSEventModifierFlags::Option) {
            if forward {
                cluster_edge(text, word_right(text, self.caret), true)
            } else {
                cluster_edge(text, word_left(text, self.caret), false)
            }
        } else if !extend && !range.is_empty() {
            if forward { range.end } else { range.start }
        } else if forward {
            next_cluster(text, self.caret)
        } else {
            prev_cluster(text, self.caret)
        };
        if matches!(key, "Backspace" | "Delete") {
            let delete = if range.is_empty() {
                self.caret.min(to)..self.caret.max(to)
            } else {
                range
            };
            if !delete.is_empty() {
                // Deleting can only shrink the draft, even after a lower maxLength.
                self.replace(delete, "", None)
                    .expect("deletion has no limit");
            }
        } else {
            self.set_range(if extend { self.anchor } else { to }, to);
        }
    }
}

fn cluster_edge(text: &str, at: usize, forward: bool) -> usize {
    if at == 0 || at == text.len() {
        return at;
    }
    let start = prev_cluster(text, at);
    let end = next_cluster(text, start);
    if forward || at == end { end } else { start }
}

#[derive(Debug, PartialEq)]
enum KeyAction {
    Ignore,
    Type,
    Paste,
    SelectAll,
    Named(&'static str),
}

fn key_action(code: u16, mods: NSEventModifierFlags, shortcut: Option<char>) -> KeyAction {
    // PC Insert occupies the Mac Help key's slot.
    if code == 114 && mods.contains(NSEventModifierFlags::Shift) {
        return KeyAction::Paste;
    }
    if let Some(name) = crate::keyboard::named_name(code) {
        if name == "Enter"
            && mods.intersects(
                NSEventModifierFlags::Shift
                    | NSEventModifierFlags::Command
                    | NSEventModifierFlags::Option
                    | NSEventModifierFlags::Control
                    | NSEventModifierFlags::Function,
            )
        {
            return KeyAction::Ignore;
        }
        return KeyAction::Named(name);
    }
    if mods.contains(NSEventModifierFlags::Command) {
        return match shortcut {
            Some('a' | 'A') => KeyAction::SelectAll,
            Some('v' | 'V') => KeyAction::Paste,
            _ => KeyAction::Ignore,
        };
    }
    if mods.contains(NSEventModifierFlags::Control) {
        KeyAction::Ignore
    } else {
        KeyAction::Type
    }
}

struct MacEditors;

pub(crate) fn install() {
    nsh_core::sensitive::install(Rc::new(MacEditors));
}

pub(crate) fn focused(window: &objc2_app_kit::NSWindow) -> Option<u64> {
    let responder = crate::popup::focus_window(window).firstResponder()?;
    Some(responder.downcast_ref::<Field>()?.ivars().admission.get())
}

fn mounted(view: &NshView, epoch: u64) -> Option<Retained<Field>> {
    let input = view.try_state()?.input.clone()?;
    let editor = input.editor.try_borrow().ok()?;
    let Editor::Sensitive(field) = &*editor else {
        return None;
    };
    (admitted(view) && field.ivars().draft.try_borrow().ok()?.matches(epoch)).then(|| field.clone())
}

fn resolve(ticket: Ticket) -> Result<Retained<Field>, Refused> {
    Surface::find_view(ticket.node, |view| mounted(view, ticket.epoch))
        .filter(|field| {
            !field.isHiddenOrHasHiddenAncestor() && field.window().is_some_and(|w| w.isVisible())
        })
        .ok_or(Refused::Stale)
}

type Permit<'a> = Option<&'a dyn Fn() -> bool>;

fn checked(ticket: Ticket, access: Access, live: Permit<'_>) -> Result<Retained<Field>, Refused> {
    let field = resolve(ticket)?;
    field.check(ticket.epoch, access, live)?;
    Ok(field)
}

fn fill(ticket: Ticket, text: &SensitiveText, live: Permit<'_>) -> Result<SensitiveState, Refused> {
    let field = checked(ticket, Access::Field, live)?;
    let input = field.ivars().cx.input.upgrade().ok_or(Refused::Stale)?;
    let max = input.config.borrow().max_length;
    let (result, state) = field.update(|draft| draft.fill(text.as_str(), max));
    result.map(|()| state)
}

fn show(ticket: Ticket, shown: bool, live: Permit<'_>) -> Result<SensitiveState, Refused> {
    let field = checked(
        ticket,
        if shown { Access::Pair } else { Access::Host },
        live,
    )?;
    if shown && field.paste_pending() {
        return Err(Refused::Stale);
    }
    let (accepted, state) = field.update(|draft| draft.show(shown));
    accepted.then_some(state).ok_or(Refused::Stale)
}

impl Editors for MacEditors {
    fn take_into_if(
        &self,
        ticket: Ticket,
        into: &mut [u8],
        live: &dyn Fn() -> bool,
    ) -> Result<(Took, SensitiveState), Refused> {
        let field = checked(ticket, Access::Host, Some(live))?;
        if field.paste_pending() {
            return Err(Refused::Stale);
        }
        let (took, state) = field.update(|draft| draft.take_into(into, live));
        Ok((took?, state))
    }

    fn fill(&self, ticket: Ticket, text: &SensitiveText) -> Result<SensitiveState, Refused> {
        fill(ticket, text, None)
    }

    fn fill_if(
        &self,
        ticket: Ticket,
        text: &SensitiveText,
        live: &dyn Fn() -> bool,
    ) -> Result<SensitiveState, Refused> {
        fill(ticket, text, Some(live))
    }

    fn show(&self, ticket: Ticket, shown: bool) -> Result<SensitiveState, Refused> {
        show(ticket, shown, None)
    }

    fn show_if(
        &self,
        ticket: Ticket,
        shown: bool,
        live: &dyn Fn() -> bool,
    ) -> Result<SensitiveState, Refused> {
        show(ticket, shown, Some(live))
    }

    fn clear(&self, ticket: Ticket) -> Result<SensitiveState, Refused> {
        Ok(resolve(ticket)?.update(Draft::clear).1)
    }
}

pub(super) fn configure(
    surface: &Rc<Surface>,
    view: &NshView,
    input: &Rc<InputState>,
    config: &InputConfig,
) {
    let old = input.editor.borrow().clone();
    let disabling = matches!(&old, Editor::Sensitive(_)) && input.config.borrow().editable;
    let field = if let Editor::Sensitive(field) = old {
        if !config.sensitive {
            return;
        }
        *input.config.borrow_mut() = config.clone();
        field
    } else {
        let focused = old.focused();
        *input.config.borrow_mut() = config.clone();
        drop(SensitiveText::new(input.known.take()));
        if let Some((text, _, _)) = input.pending_value.take() {
            drop(SensitiveText::new(text));
        }
        if let Some((_, text)) = input.composition.take() {
            drop(SensitiveText::new(text));
        }
        input.pending_selection.take();
        input.count.set(0);
        // The ordinary field editor and its undo target disappear on blur.
        input.clear_undo(&old);
        old.set_text("");
        input.cx.unfocus();
        old.host().removeFromSuperview();
        input.placeholder.removeFromSuperview();
        input.pad.setWantsLayer(true);
        let field = Field::create(surface.mtm, input.cx.clone());
        *input.editor.borrow_mut() = Editor::Sensitive(field.clone());
        let initial = field.state();
        field.report(initial);
        place(view, input);
        if focused {
            input.focus_editor(false);
        }
        field
    };
    if config.editable && !disabling {
        field.ivars().draft.borrow_mut().taken = false;
    }
    if !config.editable && !(field.holds_submission() && field.allows(Access::Field)) {
        input.cx.unfocus();
        if disabling {
            field.clear();
        }
    }
    if !input.configured.replace(true) && config.auto_focus {
        auto_focus(surface, input);
    }
    field.setNeedsDisplay(true);
}

pub(super) struct FieldState {
    cx: Ctx,
    group: OnceCell<group::Group>,
    draft: RefCell<Draft>,
    visit: Cell<u64>,
    admission: Cell<u64>,
    offset: Cell<f64>,
}

struct PasteOrigin {
    field: objc2::rc::Weak<Field>,
    admission: u64,
    epoch: Cell<Option<u64>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PasteOrigin]
    #[name = "NshSensitivePasteTarget"]
    struct PasteTarget;

    // SAFETY: inherits NSObject's protocol implementation.
    unsafe impl NSObjectProtocol for PasteTarget {}

    impl PasteTarget {
        #[unsafe(method(nshPasteSelection:))]
        fn chosen(&self, _: Option<&AnyObject>) {
            let origin = self.ivars();
            if let Some(epoch) = origin.epoch.take()
                && let Some(field) = origin.field.load()
            {
                field.paste_at(origin.admission, epoch);
            }
        }
    }
);

impl PasteTarget {
    fn for_field(field: &Field, mtm: MainThreadMarker) -> Retained<Self> {
        let target = Self::alloc(mtm).set_ivars(PasteOrigin {
            field: objc2::rc::Weak::new(field),
            admission: field.ivars().admission.get(),
            epoch: Cell::new(Some(field.ivars().draft.borrow().epoch)),
        });
        // SAFETY: NSObject's initializer.
        unsafe { msg_send![super(target), init] }
    }
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = FieldState]
    #[name = "NshSensitiveField"]
    pub(super) struct Field;

    // SAFETY: inherits NSObject's protocol implementation.
    unsafe impl NSObjectProtocol for Field {}

    impl Field {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.editable().is_some()
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            if self.editable().is_some() {
                self.ivars().cx.focus_changed(true);
                self.setNeedsDisplay(true);
                true
            } else {
                false
            }
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            self.end_admission();
            self.ivars().cx.focus_changed(false);
            true
        }

        #[unsafe(method(nshWindowResigned:))]
        fn window_resigned(&self, notification: &NSNotification) {
            if let Some(window) = self.window()
                && notification.object().is_some_and(|object| std::ptr::eq(&*object, &*window as &AnyObject))
            {
                self.end_admission();
            }
        }

        #[unsafe(method(nshApplicationResigned:))]
        fn application_resigned(&self, _: Option<&NSNotification>) {
            self.end_admission();
        }

        #[unsafe(method(isAccessibilityElement))]
        fn accessibility_element(&self) -> bool { true }

        #[unsafe(method_id(accessibilityRole))]
        fn accessibility_role(&self) -> Retained<NSString> { NSString::from_str("AXTextField") }

        #[unsafe(method_id(accessibilitySubrole))]
        fn accessibility_subrole(&self) -> Retained<NSString> { NSString::from_str("AXSecureTextField") }

        #[unsafe(method_id(accessibilityValue))]
        fn accessibility_value(&self) -> Retained<NSString> { NSString::new() }

        #[unsafe(method_id(accessibilityPlaceholderValue))]
        fn accessibility_placeholder(&self) -> Option<Retained<NSString>> {
            self.ivars().cx.input.upgrade().and_then(|input| {
                let config = input.config.try_borrow().ok()?;
                let draft = self.ivars().draft.try_borrow().ok()?;
                (draft.text.as_str().is_empty() && !config.placeholder.is_empty())
                    .then(|| NSString::from_str(&config.placeholder))
            })
        }

        #[unsafe(method_id(accessibilityLabel))]
        fn accessibility_label(&self) -> Option<Retained<NSString>> {
            self.ivars().cx.get()
                .and_then(|(_, view, _)| crate::access::editor_field(&view)?.label)
                .map(|label| NSString::from_str(&label))
        }

        #[unsafe(method(isAccessibilityEnabled))]
        fn accessibility_enabled(&self) -> bool { self.editable().is_some() }

        #[unsafe(method(accessibilityPerformConfirm))]
        fn confirm(&self) -> bool {
            !self.paste_pending() && (self.ivars().group.get().is_none() || self.allows(Access::Field))
                && self.ivars().cx.confirm()
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let input = self.editable().or_else(|| {
                if self.submission_key(event.keyCode()) && self.allows(Access::Field) {
                    return self.ivars().cx.input.upgrade();
                }
                None
            });
            let Some(input) = input else { return };
            if self.ivars().group.get().is_some() && !self.allows(Access::Field) {
                return;
            }
            let cx = &self.ivars().cx;
            if let Some(surface) = cx.surface.upgrade() {
                surface.control(|c| c.set_input_modality(nsh_core::platform::InputModality::Keyboard));
            }
            let mods = event.modifierFlags();
            let shortcut = if mods.contains(NSEventModifierFlags::Command) {
                event.charactersIgnoringModifiers()
                    .filter(|s| s.length() == 1)
                    .and_then(|s| char::from_u32(u32::from(s.characterAtIndex(0))))
            } else { None };
            let max = input.config.borrow().max_length;
            match key_action(event.keyCode(), mods, shortcut) {
                KeyAction::Type => {
                    if let Some(chars) = event.characters() {
                        self.update(|draft| draft.type_text(&chars, max));
                    }
                }
                KeyAction::Named("Enter") => {
                    if !event.isARepeat() && !self.paste_pending() {
                        let blur = input.config.borrow().submit() != SubmitBehavior::Submit;
                        cx.submitted(blur);
                    }
                }
                KeyAction::Named("Escape") => {
                    self.clear();
                    cx.key_press("Escape");
                    cx.unfocus();
                }
                KeyAction::Named("Tab") => {
                    if let Some(surface) = cx.surface.upgrade() {
                        tab(&surface, self, mods.contains(NSEventModifierFlags::Shift));
                    }
                }
                KeyAction::Named(key) => {
                    if key == "Backspace" { cx.key_press(key); }
                    self.update(|draft| draft.move_by(key, mods));
                }
                KeyAction::Paste => self.request_paste(),
                KeyAction::SelectAll => self.select(0, u32::MAX),
                KeyAction::Ignore => {}
            }
        }

        #[unsafe(method(copy:))]
        fn copy(&self, _: Option<&AnyObject>) {}

        #[unsafe(method(cut:))]
        fn cut(&self, _: Option<&AnyObject>) {}

        #[unsafe(method(undo:))]
        fn undo(&self, _: Option<&AnyObject>) {}

        #[unsafe(method(redo:))]
        fn redo(&self, _: Option<&AnyObject>) {}

        #[unsafe(method(selectAll:))]
        fn select_all(&self, _: Option<&AnyObject>) { self.select(0, u32::MAX); }

        #[unsafe(method(paste:))]
        fn paste(&self, _: Option<&AnyObject>) { self.request_paste(); }

        #[unsafe(method(pasteAsPlainText:))]
        fn paste_plain(&self, _: Option<&AnyObject>) { self.request_paste(); }

        #[unsafe(method(validateUserInterfaceItem:))]
        fn validate(&self, item: &ProtocolObject<dyn NSValidatedUserInterfaceItem>) -> bool {
            let action = item.action();
            (action == Some(sel!(paste:)) || action == Some(sel!(pasteAsPlainText:))
                || action == Some(sel!(selectAll:))) && self.editable().is_some()
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if self.editable().is_some()
                && let Some(window) = self.window()
                && crate::popup::make_first_responder(&window, Some(self))
            {
                if event.clickCount() > 1 {
                    self.select(0, u32::MAX);
                } else {
                    self.point(event, event.modifierFlags().contains(NSEventModifierFlags::Shift));
                }
            }
        }

        #[unsafe(method(mouseDragged:))]
        fn drag(&self, event: &NSEvent) { self.point(event, true); }

        #[unsafe(method_id(menuForEvent:))]
        fn menu_for_event(&self, _: &NSEvent) -> Option<Retained<objc2_app_kit::NSMenu>> {
            self.window().filter(|w| self.editable().is_some() && crate::popup::make_first_responder(w, Some(self))).map(|_| {
                let menu = objc2_app_kit::NSMenu::new(self.mtm());
                let paste = nsh_core::desktop::MenuRole::Paste.label();
                let title = NSString::from_str(&crate::text::appkit_title(paste, paste));
                let target = PasteTarget::for_field(self, self.mtm());
                // SAFETY: the new item sends this action to PasteTarget.
                let item = unsafe { menu.addItemWithTitle_action_keyEquivalent(&title, Some(sel!(nshPasteSelection:)), &NSString::new()) };
                // SAFETY: the item retains its target, which holds the original field weakly.
                unsafe { item.setRepresentedObject(Some(&target)) };
                // SAFETY: the target answers the action and lives as long as the item.
                unsafe { item.setTarget(Some(&target)) };
                menu
            })
        }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) { self.draw_line(); }
    }
);

impl Field {
    fn state(&self) -> SensitiveState {
        self.ivars().draft.borrow().state(self.ivars().visit.get())
    }

    fn create(mtm: MainThreadMarker, cx: Ctx) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(FieldState {
            cx,
            group: OnceCell::new(),
            draft: RefCell::new(Draft::new()),
            visit: Cell::new(next_epoch()),
            admission: Cell::new(next_epoch()),
            offset: Cell::new(0.0),
        });
        // SAFETY: NSView's designated initializer on the main thread.
        let field: Retained<Self> =
            unsafe { msg_send![super(this), initWithFrame: NSRect::default()] };
        // SAFETY: a selector observer is weak and the field implements the notification method.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &field,
                sel!(nshWindowResigned:),
                Some(objc2_app_kit::NSWindowDidResignKeyNotification),
                None,
            )
        };
        for name in [
            // SAFETY: AppKit's immutable notification name.
            unsafe { objc2_app_kit::NSApplicationDidResignActiveNotification },
            // SAFETY: AppKit's immutable notification name.
            unsafe { objc2_app_kit::NSApplicationDidHideNotification },
        ] {
            // SAFETY: the center holds its selector observer weakly.
            unsafe {
                NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                    &field,
                    sel!(nshApplicationResigned:),
                    Some(name),
                    None,
                )
            };
        }
        field
    }

    fn end_admission(&self) {
        self.cancel_read();
        self.ivars().admission.set(next_epoch());
        if self.ivars().draft.borrow().shown
            || self
                .ivars()
                .cx
                .get()
                .is_some_and(|(_, view, _)| admitted(&view))
        {
            self.update(|draft| draft.show(false));
        }
    }

    fn holds_submission(&self) -> bool {
        matches!(self.ivars().draft.try_borrow(), Ok(draft) if draft.taken)
            && self.ivars().cx.input.upgrade().is_some_and(
                |input| matches!(input.config.try_borrow(), Ok(config) if !config.editable),
            )
    }

    fn submission_key(&self, code: u16) -> bool {
        self.holds_submission()
            && matches!(crate::keyboard::named_name(code), Some("Tab" | "Escape"))
    }

    pub(super) fn editable(&self) -> Option<Rc<InputState>> {
        let (_, view, input) = self.ivars().cx.get()?;
        if !self.binding_live()
            || !admitted(&view)
            || !input.config.try_borrow().ok()?.editable
            || view.try_state()?.props().accessibility.state.disabled
        {
            return None;
        }
        Some(input)
    }

    fn report(&self, state: SensitiveState) {
        self.cancel_read();
        self.setNeedsDisplay(true);
        if !self
            .ivars()
            .cx
            .get()
            .is_some_and(|(_, view, _)| admitted(&view))
        {
            return;
        }
        self.ivars()
            .cx
            .send(EventKind::SensitiveChange, || state.to_payload());
    }

    fn update<T>(&self, f: impl FnOnce(&mut Draft) -> T) -> (T, SensitiveState) {
        let mut draft = self.ivars().draft.borrow_mut();
        let before = draft.epoch;
        let result = f(&mut draft);
        let state = draft.state(self.ivars().visit.get());
        drop(draft);
        if state.epoch != before {
            self.report(state);
        }
        (result, state)
    }

    pub(super) fn selection(&self) -> (u32, u32) {
        self.ivars().draft.borrow().selection()
    }

    pub(super) fn select(&self, anchor: u32, caret: u32) {
        if self.editable().is_some() {
            self.update(|draft| draft.select(anchor, caret));
        }
    }

    pub(super) fn clear(&self) {
        self.update(Draft::clear);
    }

    pub(super) fn erase(&self) {
        self.cancel_read();
        self.ivars().admission.set(next_epoch());
        self.ivars().draft.borrow_mut().clear();
        self.ivars().visit.set(next_epoch());
        self.report(self.state());
    }

    pub(super) fn request_paste(&self) {
        let epoch = self.ivars().draft.borrow().epoch;
        self.paste_at(self.ivars().admission.get(), epoch);
    }

    fn paste_at(&self, admission: u64, epoch: u64) {
        if (self.ivars().group.get().is_none() || self.allows(Access::Field))
            && self.editable().is_some_and(|input| input.focused.get())
            && self.ivars().admission.get() == admission
            && self.ivars().draft.borrow().matches(epoch)
            && self.capture_paste(epoch)
        {
            self.ivars()
                .cx
                .send(EventKind::PasteRequest, || EventPayload::None);
        }
    }

    fn line(&self, input: &InputState) -> Option<objc2_core_foundation::CFRetained<CTLine>> {
        let config = input.config.borrow();
        let font = crate::text::ns_font(&config.style);
        if !self.binding_live() {
            return None;
        }
        let text = self.ivars().draft.borrow().display();
        let attr = if text.length() == 0 {
            placeholder(&config, &font, alignment(config.align))
        } else {
            attributed_text(
                &text,
                &font,
                &input.text_color(),
                input_kern(&config.style),
                config.locale,
            )
        };
        // SAFETY: valid attributed string made with AppKit font and color attributes.
        Some(unsafe { CTLine::with_attributed_string(attr.as_ref()) })
    }

    fn point(&self, event: &NSEvent, extend: bool) {
        let Some(input) = self.editable() else { return };
        let Some(line) = self.line(&input) else {
            return;
        };
        let x = self.convertPoint_fromView(event.locationInWindow(), None).x
            + self.ivars().offset.get();
        // SAFETY: the line remains live for this point query.
        let at = unsafe { line.string_index_for_position(CGPoint::new(x, 0.0)) }.max(0) as u32;
        self.select(if extend { self.selection().0 } else { at }, at);
    }

    fn draw_line(&self) {
        let Some(input) = self.ivars().cx.input.upgrade() else {
            return;
        };
        let Some(context) = objc2_app_kit::NSGraphicsContext::currentContext() else {
            return;
        };
        let ctx = context.CGContext();
        let epoch = self.ivars().draft.borrow().epoch;
        let Some(line) = self.line(&input) else {
            return;
        };
        let bounds = self.bounds();
        let mut ascent = 0.0;
        let mut descent = 0.0;
        // SAFETY: two writable metrics and no request for leading.
        let width =
            unsafe { line.typographic_bounds(&mut ascent, &mut descent, std::ptr::null_mut()) };
        let offset = |at: u32| {
            // SAFETY: UTF-16 offsets into the line; no secondary result requested.
            unsafe { line.offset_for_string_index(at as isize, std::ptr::null_mut()) }
        };
        let (anchor, caret) = self.selection();
        let (a, b) = (offset(anchor), offset(caret));
        let room = (bounds.size.width - 1.0).max(0.0);
        let x = self
            .ivars()
            .offset
            .get()
            .min((width - room).max(0.0))
            .clamp((b - room).max(0.0), b.max(0.0));
        self.ivars().offset.set(x);
        CGContext::save_g_state(Some(&ctx));
        CGContext::clip_to_rect(Some(&ctx), bounds);
        if input.focused.get() {
            let config = input.config.borrow();
            if anchor != caret || !config.caret_hidden {
                let color = if anchor == caret {
                    config
                        .caret_color
                        .map_or_else(|| input.text_color(), ns_color)
                } else {
                    config
                        .selection_color
                        .map_or_else(NSColor::selectedTextBackgroundColor, |c| {
                            ns_color(c.with_alpha(0.3))
                        })
                };
                color.setFill();
                CGContext::fill_rect(
                    Some(&ctx),
                    CGRect::new(
                        CGPoint::new(a.min(b) - x, 0.0),
                        CGSize::new((a - b).abs().max(1.0), bounds.size.height),
                    ),
                );
            }
        }
        CGContext::set_text_position(
            Some(&ctx),
            -x,
            (bounds.size.height - ascent + descent) / 2.0,
        );
        if self.binding_live() && self.ivars().draft.borrow().matches(epoch) {
            // SAFETY: the view's current drawing context and a live Core Text line.
            unsafe { line.draw(&ctx) };
        }
        CGContext::restore_g_state(Some(&ctx));
    }
}

#[cfg(test)]
mod tests;

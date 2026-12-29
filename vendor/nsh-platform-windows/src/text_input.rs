// Modified for Kumochi: input write stamps; what an edit replaced; sensitive inputs; a held return submits once; text size changes at fixed DPI; empty fields take the new text color; Tab keeps a multiline field's selection; only a plain Escape is reported; a closed dialog's opener gets the focus as its window does (docs/development/shell-nsh.md).
//! Text inputs: Windows' own text box, a windowless RichEdit control
//! ([`crate::richedit`]), hosted in the input's view at the content box the
//! core laid out (inside padding and border) and drawn with Direct2D into
//! the window's target. There are no child windows here, so the field
//! clips, transforms and fades with its view and nothing ever covers it.
//!
//! RichEdit does the editing as every Windows text box does it: caret
//! stops, words and lines, the keys (Ctrl+arrows, Ctrl+Backspace,
//! Shift+Delete, ...), selection by mouse (double and triple clicks,
//! drags that scroll), multilevel undo, the clipboard, the IME in place
//! with its candidate window at the caret, Text Services Framework input
//! (dictation, the emoji panel, the touch keyboard, reconversion), spell
//! checking (`autoCorrect`), password masking and scrolling. The text
//! keeps one character and paragraph format, RichEdit's defaults, which the
//! field makes from the config's font, color, alignment and line height.
//!
//! The view draws the decoration (background, border, corners) from the
//! core's style like any other view; the field ([`InputState`], a
//! [`Hosted`] item) draws the placeholder while the text is empty, has
//! RichEdit draw the text and selection, and draws the caret RichEdit
//! places, which blinks at the system's rate on a thread timer, not on the
//! frame ticker, so a focused field costs no frames.
//!
//! RichEdit's coordinates are the window's client pixels: its client
//! rectangle is the content box mapped to the window (followed as the field
//! is drawn, pressed, focused or typed in), so the IME it places and the
//! pointer it is sent agree with the screen. A new size is a new extent
//! too: RichEdit wraps its lines again only for that, so keys and presses
//! between a layout and the next frame find the lines where they show.
//! Drawing maps them back to the view's coordinates through the current
//! transform. A multiline field's lines are exactly the line pitch the
//! core measures it with apart (the font's natural one without a line
//! height), never RichEdit's own, which grows with fallback fonts.
//!
//! Every user edit increments the input's edit count and reports
//! `onChangeText` with it (always, as the engine keeps the text); a value
//! from JS based on an older count is stale and dropped, with a selection
//! JS set in its batch, so fast typing is never overwritten. Programmatic changes (JS values) report nothing but
//! the selection. Lengths and offsets JS sees are UTF-16 units, as
//! RichEdit's.
//!
//! While the IME composes, RichEdit keeps the composition in its text;
//! the field reports it with `onCompositionChange` (the text between what
//! was before and after the selection the composition started at) and
//! reports `onChangeText` only for what is committed, when it ends (before
//! the composition's end). A `value` JS sets meanwhile is held and applied
//! when the composition ends, unless the user's commit made it stale.
//!
//! Focus is one field per surface. The window's focus is followed apart
//! from it, as on Linux: an inactive window keeps its focused field (with
//! no caret) and gets it back when activated. The IME is enabled only
//! while an editable, non-secure field has the focus
//! (`ImmAssociateContextEx`), so typing elsewhere never opens a
//! composition with nowhere to go.
//!
//! Return follows the config's `submit()`: a single line submits; a
//! multiline input whose return submits does so on a plain return (or
//! Ctrl+Return), while Shift+Return and Alt+Return still insert a line
//! break. The IME takes the keys it uses while it composes (they come as
//! `VK_PROCESSKEY`), so a return that commits a composition (CJK input
//! methods) submits nothing. Tab moves between fields, never into the text.
//! RichEdit's formatting shortcuts (Ctrl+B, Ctrl+E, ...) are never sent:
//! the text keeps one format, and the app's shortcuts get those keys.
//!
//! Pastes go through the field (`onPaste`, `pasteBehavior`, line breaks of
//! a single line turned into spaces), then into RichEdit as a replacement
//! of the selection that undo takes back.
//!
//! `onKeyPress` reports what typing inserts and deletes, as UIKit does
//! (nothing for pasted text, no Backspace for a selection typed over), and
//! Escape, as on macOS and Linux.
//!
//! Input accessory views (`inputAccessoryViewID`) belong over a software
//! keyboard and have no meaning on the desktop: they are never shown.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use nsh_core::{
    Bounds, Color, EventKind, EventPayload, InputConfig, NodeId, PayloadValue, Points,
    SubmitBehavior, TextAlign, ValueFate,
    geometry::{Point, Size},
    tailwind::state,
    text_edit::{clip_chars, key_of, pasted},
};
use rustc_hash::FxHashMap;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COMPOSITE_MODE_SOURCE_OVER,
                    D2D1_PIXEL_FORMAT,
                },
                D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                ID2D1CommandList,
            },
            DirectWrite::{
                DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT, DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_TEXT_ALIGNMENT,
                DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
                DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
                DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, DWRITE_WORD_WRAPPING_NO_WRAP,
                IDWriteTextFormat, IDWriteTextFormat1, IDWriteTextLayout,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::ANSI_CHARSET,
        },
        UI::{
            Controls::RichEdit::{
                CFE_ITALIC, CFM_CHARSET, CFM_COLOR, CFM_FACE, CFM_ITALIC, CFM_LCID, CFM_SIZE,
                CFM_SPACING, CFM_WEIGHT, CHARFORMAT2W, EM_CANREDO, EM_EXSETSEL, EM_GETLANGOPTIONS,
                EM_GETSCROLLPOS, EM_REDO, EM_SETCHARFORMAT, EM_SETEDITSTYLE, EM_SETEDITSTYLEEX,
                EM_SETEVENTMASK, EM_SETLANGOPTIONS, EM_SETPARAFORMAT, EM_SETSCROLLPOS,
                EM_SETTEXTMODE, EM_SETTYPOGRAPHYOPTIONS, EM_STOPGROUPTYPING, ENM_CHANGE,
                ENM_ENDCOMPOSITION, ENM_SELCHANGE, ENM_STARTCOMPOSITION, IMF_IMEALWAYSSENDNOTIFY,
                IMF_SPELLCHECKING, IMF_TKBPREDICTION, PARAFORMAT2, PFA_CENTER, PFA_JUSTIFY,
                PFA_LEFT, PFA_RIGHT, PFM_ALIGNMENT, PFM_LINESPACING, PFM_RTLPARA, SCF_ALL,
                SCF_DEFAULT, SCF_SELECTION, SES_EX_NOACETATESELECTION, SES_USECTF, TM_MULTICODEPAGE,
                TM_MULTILEVELUNDO, TM_RICHTEXT, TO_ADVANCEDTYPOGRAPHY, TXTBIT_AUTOWORDSEL,
                TXTBIT_CHARFORMATCHANGE, TXTBIT_CLIENTRECTCHANGE, TXTBIT_D2DDWRITE,
                TXTBIT_DISABLEDRAG, TXTBIT_EXTENTCHANGE, TXTBIT_HIDESELECTION,
                TXTBIT_MAXLENGTHCHANGE, TXTBIT_MULTILINE, TXTBIT_PARAFORMATCHANGE, TXTBIT_READONLY,
                TXTBIT_RICHTEXT, TXTBIT_SCROLLBARCHANGE, TXTBIT_USEPASSWORD, TXTBIT_WORDWRAP,
            },
            Input::{
                Ime::{
                    CPS_CANCEL, CPS_COMPLETE, HIMC, IACE_DEFAULT, ISC_SHOWUICOMPOSITIONWINDOW,
                    ImmAssociateContextEx, ImmGetContext, ImmNotifyIME, ImmReleaseContext,
                    NI_COMPOSITIONSTR, NOTIFY_IME_INDEX,
                },
                KeyboardAndMouse::{
                    GetKeyboardState, MAPVK_VK_TO_VSC, MapVirtualKeyW, SetKeyboardState, VK_BACK,
                    VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LEFT,
                    VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
                },
            },
            WindowsAndMessaging::{
                DefWindowProcW, GetCaretBlinkTime, KillTimer, SetTimer, WM_CHAR, WM_CLEAR, WM_COPY,
                WM_CUT, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_SETCONTEXT,
                WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MOUSEMOVE, WS_VSCROLL,
            },
        },
    },
    core::{HSTRING, Interface},
};
use windows_numerics::{Matrix3x2, Vector2};

use crate::{
    input::{KeyEvent, KeyOrigin, Modifiers, PointerKind},
    render::{DrawCx, rect_f},
    richedit::{self, Editor, Props, Typed},
    surface::Surface,
    view::{Hosted, ItemPointer, NshView, WeakView},
};

pub(crate) mod sensitive;

/// `EM_SETSEL`.
const EM_SETSEL: u32 = 0x00B1;
/// `EM_CANUNDO`.
const EM_CANUNDO: u32 = 0x00C6;
/// `EM_UNDO`.
const EM_UNDO: u32 = 0x00C7;
/// `EM_REPLACESEL`.
const EM_REPLACESEL: u32 = 0x00C2;
/// `ES_AUTOVSCROLL`, `ES_AUTOHSCROLL`: how RichEdit scrolls its text.
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_AUTOHSCROLL: u32 = 0x0080;
/// `MK_LBUTTON`, `MK_SHIFT`, `MK_CONTROL`.
const MK_LBUTTON: usize = 0x0001;
const MK_SHIFT: usize = 0x0004;
const MK_CONTROL: usize = 0x0008;

/// The text input `view` holds now (`None`: it is no input).
#[cfg(feature = "dev")]
pub(crate) fn current_text(view: &crate::view::NshView) -> Option<String> {
    let input = view.state().input.clone()?;
    if input.is_sensitive() {
        return None;
    }
    Some(input.text())
}

/// Inputs that invalidate a cached RichEdit command-list recording.
///
/// Maintenance invariant: `tx_invalidate_rect` and `tx_view_change` skip
/// setting `visual_dirty` while `host.drawing` is true so self-invalidations
/// fired during `TxDrawD2D` do not defeat the cache. Any new in-draw RichEdit
/// state mutation must therefore either be represented in `DrawnKey` or
/// explicitly call `Editor::mark_visual_dirty()`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct DrawnKey {
    gfx_gen: u64,
    font_gen: u64,
    params_gen: u64,
    /// Pointer identity of the monitor's DirectWrite `IDWriteRenderingParams`
    /// so moving a window across equal-DPI monitors with different ClearType
    /// calibration re-records with the destination monitor's parameters.
    text_params_ptr: usize,
    scale_bits: u32,
    size_px: (i32, i32),
    use_gdi: bool,
    secure: bool,
    /// Tracked while focused so an outer scroll re-runs RichEdit at the new
    /// client origin and keeps caret / IME positions exact.
    focused_origin: Option<(i32, i32)>,
}

/// A cached RichEdit recording and the key it was recorded for.
struct CachedDrawn {
    key: DrawnKey,
    list: ID2D1CommandList,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FormatKey {
    scale_bits: u32,
    height: i32,
    spacing: i16,
    line_pitch: i32,
}

/// The native side of an input view ([`crate::view::ViewState::input`]),
/// and the RichEdit control it hosts.
pub(crate) struct InputState {
    /// The surface's key ([`Surface::by_key`]): `focus()` and `blur()`
    /// come with the view only.
    surface: u64,
    /// The input view's node (`EngineControl::input_scroll`).
    id: NodeId,
    /// Weak references back to the view and self, used when recreating
    /// RichEdit to switch between DirectWrite and GDI custom-font rendering.
    view: WeakView,
    me: std::rc::Weak<InputState>,
    /// The control (`None` when RichEdit could not be made).
    editor: RefCell<Option<Editor>>,
    /// True while RichEdit runs in GDI mode (`TXTBIT_D2DDWRITE` cleared) so it
    /// can render an app-registered memory font loaded via `AddFontMemResourceEx`.
    use_gdi: Cell<bool>,
    /// A deferred D2D↔GDI backend switch requested while an IME composition was
    /// active, applied once composition ends even if `font_generation` did not change.
    pending_gdi: Cell<Option<bool>>,
    config: RefCell<InputConfig>,
    /// A configuration was applied (auto focus happens on the first).
    configured: Cell<bool>,
    /// Content box; the whole view until the core sends one.
    content: Cell<Option<Bounds<Points>>>,
    /// The size the field was hosted (and last drawn) at.
    size: Cell<(f32, f32)>,
    /// The content box's top left in the window's client pixels, the
    /// client-to-window transform for zoomed/transformed views, and the scale
    /// the formats were made at.
    origin: Cell<(i32, i32)>,
    client_transform: Cell<richedit::ClientTransform>,
    scale: Cell<f32>,
    /// The format last pushed onto existing text, and whether a composition held a push back.
    applied_format: Cell<Option<FormatKey>>,
    format_push_pending: Cell<bool>,
    /// User edits reported to the engine.
    count: Cell<u32>,
    /// The stamp of the last app value the field shows (`MountItem::InputValue`), reported with
    /// each edit so the app can tell an edit made on its newest write; 0 before any.
    shown_stamp: Cell<u64>,
    /// The text as last reported to the engine (or set by it).
    reported_text: RefCell<String>,
    /// Selection as last reported (UTF-16).
    reported: Cell<(u32, u32)>,
    /// The caret as last reported, in the view.
    reported_caret: Cell<Bounds<Points>>,
    /// While the IME composes: the UTF-16 lengths of the text before and
    /// after the composition.
    composing: Cell<Option<(u32, u32)>>,
    /// The composition as last reported (`onCompositionChange`): its text
    /// while one is in progress.
    composed: RefCell<Option<String>>,
    /// A value from JS (text, count, stamp) that arrived while the IME
    /// composed, applied when the composition ends: replacing the text under
    /// a composition would drop it without the IME knowing.
    pending: RefCell<Option<(String, u32, u64)>>,
    rejected: Cell<Option<u64>>,
    /// Changes RichEdit reports are the field's own (a JS value).
    programmatic: Cell<bool>,
    /// The animated text color, if a native animation sets one.
    anim_color: Cell<Option<Color>>,
    /// It has the surface's focus.
    focused: Cell<bool>,
    /// The surface's window is active (the caret shows).
    active: Cell<bool>,
    /// The blinking caret's phase.
    caret_on: Cell<bool>,
    /// The scroll of several lines as last reported to a bar of the app's
    /// (`InputConfig::report_scroll`): offset, text height, width, viewport
    /// height. `None` until reported (again).
    reported_scroll: Cell<Option<(f32, f32, f32, f32)>>,
    /// A press is selecting.
    dragging: Cell<bool>,
    /// The press that focused the field selects all its text when it ends
    /// (`selectTextOnFocus`), unless it made a selection itself.
    select_on_up: Cell<bool>,
    /// The text's format (the placeholder's and the line's height), made
    /// from the config's font at the recorded custom-font generation.
    format: RefCell<Option<(u64, IDWriteTextFormat)>>,
    /// Cached single-line font height (points) at the recorded font generation.
    line_height: Cell<Option<(u64, f32)>>,
    /// The custom-font generation last applied to RichEdit's character format.
    font_generation: Cell<u64>,
    /// The `LCID` last published to the current RichEdit editor (`None` when
    /// none was set or the editor was just created/recreated).
    applied_lcid: Cell<Option<u32>>,
    /// Committed UTF-16 range waiting for `set_range_lcid` until no IME
    /// composition is active (e.g. a commit coalesced with the next composition).
    pending_inserted: Cell<Option<(u32, u32)>>,
    /// The placeholder, laid out, with its measured height (points).
    placeholder: RefCell<Option<(IDWriteTextLayout, f32)>>,
    /// What RichEdit drew last (in the content box's points), reused across
    /// unchanged frames and shown again when it cannot draw.
    drawn: RefCell<Option<CachedDrawn>>,
    /// Bounded retry count when `record()` fails outside an IME composition.
    record_retries: Cell<u8>,
    /// Number of times `record()` re-recorded RichEdit into a command list.
    #[cfg(test)]
    record_count: Cell<u32>,
    /// A sensitive input's state ([`sensitive`]); `None` for any other input.
    sensitive: Cell<Option<nsh_core::sensitive::SensitiveState>>,
    admission: RefCell<Option<sensitive::Admission>>,
    group: std::cell::OnceCell<Box<sensitive::Group>>,
    awaiting_first_admission: Cell<bool>,
    /// The input method is detached from this sensitive field's windows, as of its last focus.
    ime_off: Cell<bool>,
}

/// Creates and configures a windowless RichEdit control with `bits`.
fn make_editor(
    hwnd: HWND,
    id: NodeId,
    view: WeakView,
    weak: std::rc::Weak<InputState>,
    bits: u32,
) -> Option<Editor> {
    let redraw = {
        let view = view.clone();
        move || {
            if let Some(view) = view.upgrade() {
                view.changed();
            }
        }
    };
    let after_timer = move || {
        if let (Some(view), Some(input)) = (view.upgrade(), weak.upgrade())
            && let Some(surface) = Surface::by_key(input.surface)
        {
            process(&surface, &view, &input);
        }
    };
    let editor = Editor::new(
        hwnd,
        Props {
            bits,
            ..Props::default()
        },
        Box::new(redraw),
        Box::new(after_timer),
    );
    if let Some(e) = &editor {
        // The text mode (only while empty), the notifications the
        // field follows, DirectWrite's shaping.
        e.send(EM_SETTEXTMODE, TEXT_MODE as usize, 0);
        let mask = ENM_CHANGE | ENM_SELCHANGE | ENM_STARTCOMPOSITION | ENM_ENDCOMPOSITION;
        e.send(EM_SETEVENTMASK, 0, mask as isize);
        // Text Services Framework input: dictation, the emoji
        // panel, the touch keyboard, reconversion, spelling.
        e.send(EM_SETEDITSTYLE, SES_USECTF as usize, SES_USECTF as isize);
        // Without `IMF_IMEALWAYSSENDNOTIFY`, RichEdit suppresses `EN_CHANGE`
        // and `EN_SELCHANGE` while an IME composes undetermined text, leaving
        // `onCompositionChange` (and a rich editor's inline preedit) empty
        // until commit.
        let (lang, _) = e.send(EM_GETLANGOPTIONS, 0, 0);
        e.send(
            EM_SETLANGOPTIONS,
            0,
            (lang.0 as u32 | IMF_IMEALWAYSSENDNOTIFY) as isize,
        );
        e.send(
            EM_SETTYPOGRAPHYOPTIONS,
            TO_ADVANCEDTYPOGRAPHY as usize,
            TO_ADVANCEDTYPOGRAPHY as isize,
        );
        e.take_notes();
    } else {
        log::error!("no RichEdit for input {id}");
    }
    editor
}

impl InputState {
    fn new(surface: &Surface, view: &NshView) -> Rc<Self> {
        Rc::new_cyclic(|weak: &std::rc::Weak<InputState>| {
            let weak_view = view.downgrade();
            let editor = make_editor(
                surface.hwnd(),
                view.id(),
                weak_view.clone(),
                weak.clone(),
                base_bits(&InputConfig::default()),
            );
            InputState {
                surface: surface.key(),
                id: view.id(),
                view: weak_view,
                me: weak.clone(),
                editor: RefCell::new(editor),
                use_gdi: Cell::new(false),
                pending_gdi: Cell::new(None),
                config: RefCell::default(),
                configured: Cell::new(false),
                content: Cell::new(None),
                size: Cell::new((0.0, 0.0)),
                origin: Cell::new((0, 0)),
                client_transform: Cell::new(richedit::ClientTransform::Identity),
                scale: Cell::new(0.0),
                applied_format: Cell::new(None),
                format_push_pending: Cell::new(false),
                count: Cell::new(0),
                shown_stamp: Cell::new(0),
                reported_text: RefCell::default(),
                reported: Cell::new((0, 0)),
                reported_caret: Cell::new(Bounds::default()),
                composing: Cell::new(None),
                composed: RefCell::new(None),
                pending: RefCell::new(None),
                rejected: Cell::new(None),
                programmatic: Cell::new(false),
                anim_color: Cell::new(None),
                focused: Cell::new(false),
                active: Cell::new(true),
                caret_on: Cell::new(true),
                reported_scroll: Cell::new(None),
                dragging: Cell::new(false),
                select_on_up: Cell::new(false),
                format: RefCell::new(None),
                line_height: Cell::new(None),
                font_generation: Cell::new(crate::text::font_generation()),
                applied_lcid: Cell::new(None),
                pending_inserted: Cell::new(None),
                placeholder: RefCell::new(None),
                drawn: RefCell::new(None),
                record_retries: Cell::new(0),
                #[cfg(test)]
                record_count: Cell::new(0),
                sensitive: Cell::new(None),
                admission: RefCell::default(),
                group: std::cell::OnceCell::new(),
                awaiting_first_admission: Cell::new(true),
                ime_off: Cell::new(false),
            }
        })
    }

    fn multiline(&self) -> bool {
        self.config.borrow().multiline
    }

    fn with_editor<R>(&self, f: impl FnOnce(&Editor) -> R) -> Option<R> {
        let editor = self.editor.borrow();
        editor.as_ref().map(f)
    }

    /// True while either `InputState` has processed an active IME composition
    /// or the RichEdit host has synchronously observed one (`EN_STARTCOMPOSITION`
    /// or `WM_IME_STARTCOMPOSITION`) not yet delivered to `process()`.
    fn is_composing(&self) -> bool {
        self.composing.get().is_some() || self.with_editor(Editor::is_composing).unwrap_or(false)
    }

    /// True while migrating to a replacement RichEdit control must wait: either
    /// a composition is active or the live source editor still holds
    /// undelivered edit/composition notes that `process()` has not yet reported
    /// (preventing a pre-timer paint from dropping a committed `ChangeText`).
    fn migration_blocked(&self) -> bool {
        self.is_composing()
            || self
                .with_editor(Editor::has_pending_edit_notes)
                .unwrap_or(false)
    }

    /// Sends RichEdit a message (nothing without a control).
    fn send(&self, msg: u32, wparam: usize, lparam: isize) -> (LRESULT, bool) {
        self.with_editor(|e| e.send(msg, wparam, lparam))
            .unwrap_or((LRESULT(0), false))
    }

    /// The text, its line breaks `\n`, in UTF-16 units.
    fn units(&self) -> Vec<u16> {
        // A sensitive input's text leaves RichEdit only through the guarded take.
        if self.is_sensitive() {
            return Vec::new();
        }
        let Some(mut units) = self.with_editor(Editor::text_units) else {
            return Vec::new();
        };
        // RichEdit ends paragraphs with `\r`, one unit as `\n` is.
        for u in &mut units {
            if *u == u16::from(b'\r') {
                *u = u16::from(b'\n');
            }
        }
        units
    }

    fn text(&self) -> String {
        String::from_utf16_lossy(&self.units())
    }

    /// The text outside any composition in progress (all of it when none).
    fn committed_text(&self) -> String {
        let units = self.units();
        let Some((before, after)) = self.composing.get() else {
            return String::from_utf16_lossy(&units);
        };
        let Some(end) = units.len().checked_sub(after as usize) else {
            return String::from_utf16_lossy(&units);
        };
        let start = (before as usize).min(end);
        let mut committed = Vec::with_capacity(start + (units.len() - end));
        committed.extend_from_slice(&units[..start]);
        committed.extend_from_slice(&units[end..]);
        String::from_utf16_lossy(&committed)
    }

    fn selection(&self) -> (u32, u32) {
        self.with_editor(Editor::selection).unwrap_or((0, 0))
    }

    /// What of `text` may replace the selection: cut to what `maxLength`
    /// (characters, Unicode scalar values) leaves room for.
    fn fit<'a>(&self, text: &'a str) -> &'a str {
        let Some(max) = self.config.borrow().max_length else {
            return text;
        };
        clip_chars(text, (max as usize).saturating_sub(self.kept_chars()))
    }

    /// The characters (Unicode scalar values) outside the selection; all
    /// of them, so no room, when a sensitive input's text can't be read.
    fn kept_chars(&self) -> usize {
        let (a, b) = self.selection();
        let kept = |units: &[u16]| {
            let start = (a.min(b) as usize).min(units.len());
            let end = (a.max(b) as usize).min(units.len());
            char_count(&units[..start]) + char_count(&units[end..])
        };
        if self.is_sensitive() {
            return self
                .with_editor(|e| e.with_text_wiped(kept))
                .flatten()
                .unwrap_or(usize::MAX);
        }
        kept(&self.units())
    }

    /// RichEdit's limit (`TxGetMaxLength`) for `maxLength`. RichEdit counts
    /// UTF-16 units, `maxLength` characters: the limit is the units the
    /// text has plus one per character of room left, set again after each
    /// edit, so what RichEdit inserts by itself (an input method's
    /// composition and commit, the emoji panel, a drop) stays within
    /// `maxLength` characters. A character of one unit leaves the limit as
    /// it was; one of two (an emoji) raises it by one, though RichEdit
    /// takes such a character by itself only while two characters of room
    /// are left. The field's own insertions (typing, pastes, `insertText`)
    /// cut their text by characters first ([`InputState::fit`]) and lift
    /// the limit ([`uncut`]), so they fill the room exactly.
    fn limit(&self) -> u32 {
        self.with_editor(|e| self.limit_of(e))
            .unwrap_or_else(|| self.config.borrow().max_length.unwrap_or(i32::MAX as u32))
    }

    fn set_limit(&self, units: u32) {
        self.with_editor(|e| {
            if e.props().max_length != units {
                e.update(|p| p.max_length = units, TXTBIT_MAXLENGTHCHANGE);
            }
        });
    }

    /// Sets RichEdit's limit for the text it holds now
    /// ([`InputState::limit`]).
    fn follow_limit(&self) {
        if self.config.borrow().max_length.is_some() {
            self.set_limit(self.limit());
        }
    }

    /// The text being composed, while there is any.
    fn composed_text(&self) -> Option<String> {
        let (before, after) = self.composing.get()?;
        let units = self.units();
        let end = units.len().checked_sub(after as usize)?;
        let start = (before as usize).min(end);
        let text = String::from_utf16_lossy(&units[start..end]);
        (!text.is_empty()).then_some(text)
    }

    fn set_size(&self, size: (f32, f32)) {
        if self.size.replace(size) != size {
            self.placeholder.borrow_mut().take();
        }
    }

    /// Several lines too narrow for a character: the rich editor's sink, a
    /// point wide at its caret, which takes the typing and the input
    /// methods of an editor that draws its own text. Wrapped, RichEdit
    /// puts every character on a line of its own there, and input methods
    /// open their candidates by what they compose, which would go down a
    /// line with every character typed. Such a field keeps its text
    /// unwrapped and its caret at its left edge
    /// ([`InputState::keep_left`]).
    fn narrow(&self) -> bool {
        let width = self.size.get().0;
        let config = self.config.borrow();
        config.multiline && width > 0.0 && width < config.style.font_size.0
    }

    /// The property bits: the config's, unwrapped while the field is
    /// narrow, and without `TXTBIT_D2DDWRITE` while rendering a GDI-loaded
    /// custom memory font.
    fn bits(&self) -> u32 {
        let mut bits = base_bits(&self.config.borrow());
        if self.narrow() {
            bits &= !TXTBIT_WORDWRAP;
        }
        if self.use_gdi.get() {
            bits &= !TXTBIT_D2DDWRITE;
        }
        if let Some(state) = self.sensitive.get() {
            if state.shown {
                bits &= !TXTBIT_USEPASSWORD;
            } else {
                bits |= TXTBIT_USEPASSWORD;
            }
        }
        bits
    }

    /// A narrow field scrolls the start of what an input method composes,
    /// else the caret, to its left edge, which is where the field is: a
    /// composition starts there and runs on along the line, as in a field
    /// of any width, whatever the input method places its candidates by
    /// (the composition's start, its box or the caret). RichEdit scrolls
    /// several lines sideways only when told to (no `ES_AUTOHSCROLL`), so
    /// the composition stays put as it grows; it keeps the caret's line in
    /// view itself.
    fn keep_left(&self) {
        if !self.narrow() {
            return;
        }
        let at = match self.composing.get() {
            Some((before, _)) => before,
            None => self.selection().1,
        };
        self.with_editor(|e| e.scroll_to_left_edge(at));
    }

    fn keep_left_on(&self, e: &Editor) {
        if !self.narrow() {
            return;
        }
        let at = match self.composing.get() {
            Some((before, _)) => before,
            None => e.selection().1,
        };
        e.scroll_to_left_edge(at);
    }

    /// The text format of the config's font.
    fn format(&self) -> Option<IDWriteTextFormat> {
        let generation = crate::text::font_generation();
        if let Some((saved, f)) = &*self.format.borrow()
            && *saved == generation
        {
            return Some(f.clone());
        }
        let config = self.config.borrow();
        let s = &config.style;
        let resolved = crate::text::resolve_family(
            s.font_family.map(|f| f.name()).as_deref(),
            s.font_weight,
            s.italic,
        );
        let locale_name = config
            .locale
            .map(|locale| HSTRING::from(locale.as_str()))
            .unwrap_or_default();
        // SAFETY: COM calls with valid strings and live objects.
        let format = unsafe {
            crate::gfx::dwrite()
                .CreateTextFormat(
                    &resolved.name,
                    resolved.collection.as_ref(),
                    DWRITE_FONT_WEIGHT(s.font_weight as i32),
                    if s.italic {
                        DWRITE_FONT_STYLE_ITALIC
                    } else {
                        DWRITE_FONT_STYLE_NORMAL
                    },
                    DWRITE_FONT_STRETCH_NORMAL,
                    s.font_size.0.max(1.0),
                    &locale_name,
                )
                .ok()?
        };
        if let Some(fallback) = &resolved.fallback
            && let Ok(format1) = format.cast::<IDWriteTextFormat1>()
        {
            // SAFETY: COM call on the new format with a live fallback object.
            let _ = unsafe { format1.SetFontFallback(fallback) };
        }
        if config.multiline && s.line_height.0 > 0.0 {
            // SAFETY: a COM call on the new format.
            let _ = unsafe {
                format.SetLineSpacing(
                    DWRITE_LINE_SPACING_METHOD_UNIFORM,
                    s.line_height.0,
                    s.line_height.0 * 0.8,
                )
            };
        }
        *self.format.borrow_mut() = Some((generation, format.clone()));
        Some(format)
    }

    /// A layout of `text` in the field's width.
    fn make_layout(
        &self,
        text: &[u16],
        align: DWRITE_TEXT_ALIGNMENT,
        multiline: bool,
    ) -> Option<IDWriteTextLayout> {
        let format = self.format()?;
        let width = self.size.get().0.max(1.0);
        // SAFETY: COM calls on the new layout.
        unsafe {
            let layout = crate::gfx::dwrite()
                .CreateTextLayout(text, &format, if multiline { width } else { 1.0e6 }, 1.0e6)
                .ok()?;
            let _ = layout.SetWordWrapping(if multiline {
                DWRITE_WORD_WRAPPING_EMERGENCY_BREAK
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            let _ = layout.SetTextAlignment(align);
            Some(layout)
        }
    }

    /// The height of one line of the font (points), cached per font generation.
    fn line_height(&self) -> f32 {
        let generation = crate::text::font_generation();
        if let Some((saved, height)) = self.line_height.get()
            && saved == generation
        {
            return height;
        }
        let height = self
            .make_layout(&[], DWRITE_TEXT_ALIGNMENT_LEADING, false)
            .map_or(self.config.borrow().style.font_size.0 * 1.3, |l| {
                metrics(&l).height
            });
        self.line_height.set(Some((generation, height)));
        height
    }

    /// The placeholder, laid out (trimmed with an ellipsis on one line),
    /// paired with its measured height (points).
    fn placeholder_layout(&self) -> Option<(IDWriteTextLayout, f32)> {
        if self.is_sensitive() && self.is_composing() {
            return None;
        }
        if let Some((l, h)) = &*self.placeholder.borrow() {
            return Some((l.clone(), *h));
        }
        let (text, align, multiline, style) = {
            let c = self.config.borrow();
            if c.placeholder.is_empty() {
                return None;
            }
            let text: Vec<u16> = c.placeholder.encode_utf16().collect();
            (text, dwrite_align(&c), c.multiline, c.style)
        };
        let layout = self.make_layout(&text, align, multiline)?;
        crate::text::apply_placeholder_typography(&layout, &style, text.len() as u32);
        if !multiline {
            let width = self.size.get().0.max(1.0);
            // SAFETY: COM calls on the new layout.
            unsafe {
                let _ = layout.SetMaxWidth(width);
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(sign) = crate::gfx::dwrite().CreateEllipsisTrimmingSign(&layout) {
                    let _ = layout.SetTrimming(&trimming, &sign);
                }
            }
        }
        let height = metrics(&layout).height;
        *self.placeholder.borrow_mut() = Some((layout.clone(), height));
        Some((layout, height))
    }

    /// One line is centered vertically in the content box: how far down
    /// its client rectangle starts (points).
    fn inset(&self) -> f32 {
        if self.multiline() {
            return 0.0;
        }
        ((self.size.get().1 - self.line_height()) / 2.0).max(0.0)
    }

    /// A multiline field's vertical scroll in pixels: where it is and the
    /// farthest it goes (the last line at the content box's bottom).
    /// Clamp the wheel to the text's height rather than scrolling past its end.
    fn text_scroll(&self) -> Option<(i32, i32)> {
        self.with_editor(|e| {
            let mut at = windows::Win32::Foundation::POINT::default();
            e.send(EM_GETSCROLLPOS, 0, &mut at as *mut _ as isize);
            (at.y, e.scroll_limit())
        })
    }

    /// RichEdit's client rectangle: the content box in the window's client
    /// pixels (one line centered).
    fn client(&self) -> RECT {
        let (ox, oy) = self.origin.get();
        let s = self.scale.get().max(0.01);
        let (w, h) = self.size.get();
        let top = oy + (self.inset() * s).round() as i32;
        RECT {
            left: ox,
            top,
            right: ox + (w * s).round() as i32,
            bottom: top + (h * s).round() as i32,
        }
    }

    /// Computes the content box's window-pixel origin and client-to-window
    /// coordinate transform for `view` at owner-window DPI scale `s`.
    fn geometry_of(
        view: &NshView,
        content: Bounds<Points>,
        s: f32,
    ) -> ((i32, i32), richedit::ClientTransform) {
        Self::geometry_of_scales(view, content, s, s)
    }

    /// Computes the content box's window-pixel origin and client-to-window
    /// coordinate transform when RichEdit client layout uses `client_scale`
    /// (e.g., an offscreen/clamped projected pass) and the showing window uses
    /// `window_scale`.
    fn geometry_of_scales(
        view: &NshView,
        content: Bounds<Points>,
        client_scale: f32,
        window_scale: f32,
    ) -> ((i32, i32), richedit::ClientTransform) {
        let client_scale = if client_scale.is_finite() {
            client_scale.max(0.01)
        } else {
            1.0
        };
        let window_scale = if window_scale.is_finite() {
            window_scale.max(0.01)
        } else {
            1.0
        };
        let content_to_window = view.to_window().map(|m| {
            crate::geom::Mat4::new()
                .translate(content.origin.x.0, content.origin.y.0)
                .then(&m)
        });
        let origin = content_to_window
            .and_then(|m| m.map(0.0, 0.0))
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            .map_or((0, 0), |(x, y)| {
                (
                    (x * window_scale).round() as i32,
                    (y * window_scale).round() as i32,
                )
            });
        let transform = richedit::ClientTransform::from_matrix_scales(
            content_to_window,
            origin,
            client_scale,
            window_scale,
        );
        (origin, transform)
    }

    /// Moves RichEdit's client rectangle to where the content box of
    /// `view` is in the window now (it moves with scrolling, zoom, and layout).
    fn follow(&self, view: &NshView) {
        let Some(surface) = Surface::by_key(self.surface) else {
            return;
        };
        let shown = crate::app_window::hwnd_showing(&surface, view);
        let s = if shown.is_invalid() {
            surface.scale()
        } else {
            crate::window::dpi(shown) as f32 / 96.0
        };
        let content = content_rect(view, self);
        let (origin, transform) = Self::geometry_of(view, content, s);
        self.set_size((content.size.width.0, content.size.height.0));
        let scale_changed = self.scale.replace(s) != s;
        self.origin.set(origin);
        self.client_transform.set(transform);
        self.with_editor(|e| e.show_in(shown));
        if scale_changed {
            self.apply_formats();
        }
        self.with_editor(|e| {
            let _drawing = e.drawing();
            self.update_client_on(e);
        });
    }

    /// Tells RichEdit its client rectangle and transform if either changed, and
    /// whether the text wraps, which changes as the field becomes narrow or
    /// stops being narrow.
    fn update_client_on(&self, e: &Editor) {
        let transform_changed = e.set_client_transform(self.client_transform.get());
        let client = self.client();
        let old = e.props().client;
        if old != client {
            // A new size is a new extent too: RichEdit lays its lines out
            // again only for that, never for a client rectangle that only
            // changed (its lines kept the width they were first laid out
            // at until it next drew).
            let size = |r: RECT| (r.right - r.left, r.bottom - r.top);
            let resized = if size(old) != size(client) {
                TXTBIT_EXTENTCHANGE
            } else {
                0
            };
            if old != RECT::default() {
                e.shift_caret(client.left - old.left, client.top - old.top);
            }
            let settles = resized != 0 && self.multiline() && !self.is_composing();
            let caret = settles.then(|| self.caret_in_view(e)).flatten();
            e.update(|p| p.client = client, TXTBIT_CLIENTRECTCHANGE | resized);
            if settles {
                self.settle_scroll(e, caret);
            }
        } else if transform_changed {
            // The client rectangle stayed put (e.g. a zoom around the field's
            // origin), but client-to-screen mapping changed for TSF/IME.
            e.update(|_| {}, TXTBIT_CLIENTRECTCHANGE);
        }
        let bits = self.bits();
        if e.props().bits != bits {
            e.update(|p| p.bits = bits, 0);
            self.keep_left_on(e);
        }
    }

    /// Switches RichEdit between DirectWrite (`TXTBIT_D2DDWRITE`) and GDI
    /// (`TxDraw`) when the resolved font changes between system fonts and
    /// app-registered custom fonts. RichEdit commits to its rendering backend
    /// at `CreateTextServices` time, so changing the mode recreates the
    /// control while preserving its text, selection, scroll position and focus.
    /// Defers while an IME composition is active (either processed or observed
    /// synchronously by the RichEdit host) so preedit state is never discarded
    /// mid-composition, and populates both text and selection on the replacement
    /// before swapping `self.editor` so any read/write error keeps the previous
    /// editor intact and preserves `pending_gdi` for retry at the next safe point.
    fn ensure_editor_mode(&self, use_gdi: bool) {
        // shortcut: a sensitive input never copies its text into a new editor, so it keeps
        // DirectWrite and draws a GDI-only memory font with a fallback; wipe the copy to allow it.
        if self.use_gdi.get() == use_gdi || self.sensitive.get().is_some() {
            self.pending_gdi.set(None);
            return;
        }
        self.pending_gdi.set(Some(use_gdi));
        if self.migration_blocked() {
            return;
        }
        let Some(surface) = Surface::by_key(self.surface) else {
            return;
        };
        let state = self.with_editor(|e| {
            let units = e.try_text_units()?;
            let sel = e.try_selection(units.len())?;
            let mut scroll = windows::Win32::Foundation::POINT::default();
            e.send(EM_GETSCROLLPOS, 0, &mut scroll as *mut _ as isize);
            Some((units, sel, scroll))
        });
        let Some(state) = state else {
            self.use_gdi.set(use_gdi);
            self.pending_gdi.set(None);
            return;
        };
        let Some((mut units, sel, scroll_pos)) = state else {
            // `TxGetText` or `EM_EXGETSEL` failed: keep the live editor intact
            // and leave `pending_gdi` set so the next safe point retries.
            return;
        };
        for u in &mut units {
            if *u == u16::from(b'\r') {
                *u = u16::from(b'\n');
            }
        }
        let text = String::from_utf16_lossy(&units);
        let shown_in = self.view.upgrade().map_or(surface.hwnd(), |v| {
            crate::app_window::hwnd_showing(&surface, &v)
        });
        let mut bits = base_bits(&self.config.borrow());
        if self.narrow() {
            bits &= !TXTBIT_WORDWRAP;
        }
        if use_gdi {
            bits &= !TXTBIT_D2DDWRITE;
        }
        let Some(new_editor) = make_editor(
            surface.hwnd(),
            self.id,
            self.view.clone(),
            self.me.clone(),
            bits,
        ) else {
            return;
        };
        new_editor.show_in(shown_in);
        new_editor.set_client_transform(self.client_transform.get());
        {
            // Suppress invalidation / timer scheduling while populating the
            // candidate replacement so a failed migration during `draw()` never
            // triggers an unbounded repaint spin.
            let _drawing = new_editor.drawing();
            if !text.is_empty() {
                self.programmatic.set(true);
                let ok = new_editor.try_set_text(&text);
                self.programmatic.set(false);
                if !ok {
                    return;
                }
            }
            if !new_editor.try_set_selection(sel.0, sel.1) {
                return;
            }
            if scroll_pos.x != 0 || scroll_pos.y != 0 {
                let mut pt = scroll_pos;
                new_editor.send(EM_SETSCROLLPOS, 0, &mut pt as *mut _ as isize);
            }
            if self.focused.get() && self.active.get() {
                new_editor.set_focus(true);
            }
            new_editor.take_notes();
        }
        self.use_gdi.set(use_gdi);
        self.pending_gdi.set(None);
        self.applied_lcid.set(None);
        self.pending_inserted.set(None);
        self.composing.set(None);
        self.record_retries.set(0);
        self.drawn.borrow_mut().take();
        // Swap only after the replacement is fully populated so any failure
        // above keeps the previous editor, its text, and its selection intact.
        *self.editor.borrow_mut() = Some(new_editor);
    }

    fn resolve_font(&self) -> (u64, crate::text::ResolvedFamily) {
        let generation = crate::text::font_generation();
        let config = self.config.borrow();
        let style = &config.style;
        let resolved = crate::text::resolve_family(
            style.font_family.map(|f| f.name()).as_deref(),
            style.font_weight,
            style.italic,
        );
        (generation, resolved)
    }

    /// Makes RichEdit's formats and properties from the config at the
    /// current scale.
    fn apply_formats(&self) {
        let (generation, resolved) = self.resolve_font();
        self.ensure_editor_mode(resolved.gdi_custom);
        self.with_editor(|e| self.apply_formats_to(e, &resolved, generation));
    }

    fn apply_formats_to(
        &self,
        e: &Editor,
        resolved: &crate::text::ResolvedFamily,
        generation: u64,
    ) {
        let Some(surface) = Surface::by_key(self.surface) else {
            return;
        };
        let s = self.scale.get().max(0.01);
        let dpi = richedit::dpi(surface.hwnd());
        // Points → pixels → the twips RichEdit converts back at GDI's DPI.
        let twips = 1440.0 / dpi;
        let config = self.config.borrow();
        let style = &config.style;
        let color = colorref(self.anim_color.get().unwrap_or(style.color));
        let color_changed = self.applied_format.get().is_some()
            && e.props().char_format.Base.crTextColor != color;
        let bits = self.bits();
        let limit = self.limit_of(e);
        let target_lcid = locale_to_lcid(config.locale);
        let composing = self.is_composing();
        // Keep the previously published LCID while an IME composition is
        // active so neither TXTBIT_CHARFORMATCHANGE nor EM_SETCHARFORMAT
        // publishes a new locale until the composition settles.
        let effective_lcid = if composing {
            self.applied_lcid.get()
        } else {
            target_lcid
        };
        let line = if config.multiline {
            line_pitch(style)
        } else {
            self.line_height()
        };
        let key = FormatKey {
            scale_bits: s.to_bits(),
            height: (style.font_size.0 * s * twips).round() as i32,
            spacing: (style.letter_spacing.0 * s * twips).round() as i16,
            line_pitch: (line * s * twips).round() as i32,
        };
        let changed = self.applied_format.get().is_some_and(|old| old != key);
        let viewport = (changed && !composing && config.multiline).then(|| {
            let mut scroll = windows::Win32::Foundation::POINT::default();
            e.send(EM_GETSCROLLPOS, 0, &mut scroll as *mut _ as isize);
            (scroll, self.caret_in_view(e))
        });
        e.update(
            |p| {
                let cf = &mut p.char_format;
                // The character set too: without it RichEdit takes the
                // system message font's, and when a tool has set that to
                // GB2312 (noMeiryoUI with a Chinese UI font), GDI maps a
                // Latin-only face (Consolas, Cascadia Mono) to a font with
                // GB2312 glyphs instead (#3956). And ANSI, not
                // `DEFAULT_CHARSET`: under a Chinese keyboard layout RichEdit
                // gives each typed ASCII character its own Latin font
                // (Calibri) unless the run is ANSI already. Chinese text
                // still falls back per run, to the face itself when it has
                // the glyphs.
                cf.Base.dwMask = CFM_FACE
                    | CFM_CHARSET
                    | CFM_SIZE
                    | CFM_WEIGHT
                    | CFM_ITALIC
                    | CFM_COLOR
                    | CFM_SPACING
                    | CFM_LCID;
                cf.Base.yHeight = key.height;
                // The weight alone: with CFM_BOLD in the mask too, RichEdit
                // takes the bold effect over wWeight, and no CFE_BOLD meant
                // every weight drew at 400 (#4715).
                cf.wWeight = style.font_weight;
                cf.Base.dwEffects = if style.italic {
                    CFE_ITALIC
                } else {
                    Default::default()
                };
                cf.Base.crTextColor = color;
                cf.sSpacing = key.spacing;
                copy_face_name(&mut cf.Base.szFaceName, &resolved.gdi_name);
                cf.Base.bCharSet = ANSI_CHARSET;
                cf.lcid = effective_lcid.unwrap_or(0);
                let pf = &mut p.para_format;
                pf.Base.dwMask = PFM_ALIGNMENT | PFM_LINESPACING | PFM_RTLPARA;
                pf.Base.wAlignment = match config.align {
                    TextAlign::Justify if config.multiline => PFA_JUSTIFY,
                    _ => match xalign(&config) {
                        a if a > 0.75 => PFA_RIGHT,
                        a if a > 0.25 => PFA_CENTER,
                        _ => PFA_LEFT,
                    },
                };
                pf.Base.Anonymous.wEffects = if config.rtl { 0x0001 } else { 0 };
                // Exactly one line height. Several lines: the one the core
                // measures the field with ([`line_pitch`]). RichEdit would
                // make a line as tall as the tallest font in it (a fallback
                // for Chinese is taller than the UI font), and the text
                // would no longer fit the height the field was measured at.
                // One line: the one [`InputState::inset`] centers. RichEdit's
                // own is taller for some fonts (Maple Mono NF CN), which put
                // the text and the caret below the center, cut off at the
                // bottom, while the placeholder drawn here stayed centered.
                pf.bLineSpacingRule = 4;
                pf.dyLineSpacing = key.line_pitch;
                p.bits = bits;
                p.max_length = limit;
                p.scroll = scroll_flags(&config);
                p.highlight = config.selection_color.map(|c| (colorref(c), color));
            },
            TXTBIT_CHARFORMATCHANGE
                | TXTBIT_PARAFORMATCHANGE
                | TXTBIT_MAXLENGTHCHANGE
                | TXTBIT_SCROLLBARCHANGE,
        );
        if changed && composing {
            self.format_push_pending.set(true);
        } else {
            if changed {
                self.push_scale_to_text(e);
            }
            self.applied_format.set(Some(key));
        }
        if self.use_gdi.get() == resolved.gdi_custom {
            self.font_generation.set(generation);
        }
        // RichEdit blends an acetate selection (its default) from
        // COLOR_HIGHLIGHT, so an explicit `selectionColor` would never show
        // as set: turn acetate off for it, and restore it when the color
        // goes away or is transparent (fields that draw their own
        // selection, such as OTP boxes, set a transparent color).
        let acetate_off = config.selection_color.is_some_and(|c| alpha(c) > 0.0);
        e.send(
            EM_SETEDITSTYLEEX,
            if acetate_off {
                SES_EX_NOACETATESELECTION as usize
            } else {
                0
            },
            SES_EX_NOACETATESELECTION as isize,
        );
        // Spelling (and the touch keyboard's suggestions) where the app
        // wants corrections: never in a password, shown or not.
        let spell = config.auto_correct
            && !config.secure
            && !config.sensitive
            && !config.visible_password()
            && config.editable;
        drop(config);
        if !composing && self.applied_lcid.get() != target_lcid {
            apply_lcid_to(e, target_lcid.unwrap_or(0));
            self.applied_lcid.set(target_lcid);
            self.pending_inserted.set(None);
        }
        if color_changed && !composing && e.is_empty() {
            let mut cf = CHARFORMAT2W::default();
            cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
            cf.Base.dwMask = CFM_COLOR;
            cf.Base.crTextColor = color;
            e.without_undo(|| {
                e.send(
                    EM_SETCHARFORMAT,
                    SCF_SELECTION as usize | SCF_NOKBUPDATE,
                    &cf as *const _ as isize,
                );
            });
        }
        let (options, _) = e.send(EM_GETLANGOPTIONS, 0, 0);
        let flags = IMF_SPELLCHECKING | IMF_TKBPREDICTION;
        let want = if spell {
            options.0 as u32 | flags
        } else {
            options.0 as u32 & !flags
        };
        if want != options.0 as u32 {
            e.send(EM_SETLANGOPTIONS, 0, want as isize);
        }
        self.update_client_on(e);
        if let Some((mut scroll, caret)) = viewport {
            e.send(EM_SETSCROLLPOS, 0, &mut scroll as *mut _ as isize);
            self.settle_scroll(e, caret);
        }
    }

    /// The caret's place in the text, while a focused field shows it.
    fn caret_in_view(&self, e: &Editor) -> Option<u32> {
        let (start, end) = e.selection();
        let client = e.props().client;
        (self.focused.get()
            && start == end
            && (client.top..client.bottom).contains(&e.position(end).y))
        .then_some(end)
    }

    /// Fits several lines' scroll to a new layout: moved just enough to show
    /// the line of `caret`, and never past the last line at the box's bottom.
    fn settle_scroll(&self, e: &Editor, caret: Option<u32>) {
        let mut scroll = windows::Win32::Foundation::POINT::default();
        e.send(EM_GETSCROLLPOS, 0, &mut scroll as *mut _ as isize);
        let mut y = scroll.y;
        if let Some(at) = caret {
            let client = e.props().client;
            let line = line_pitch(&self.config.borrow().style) * self.scale.get().max(0.01);
            let last = (client.bottom - line.ceil() as i32).max(client.top);
            let top = e.position(at).y;
            y += top - top.clamp(client.top, last);
        }
        y = y.min(e.scroll_limit()).max(0);
        if y != scroll.y {
            scroll.y = y;
            e.send(EM_SETSCROLLPOS, 0, &mut scroll as *mut _ as isize);
            e.mark_visual_dirty();
        }
    }

    /// Pushes the scale-dependent format (text size, spacing and line
    /// pitch) onto the text RichEdit already laid out: the host props are
    /// only the default format, and an existing run or paragraph keeps the
    /// one it was made with (#1760, #1764). Nothing enters the undo stack,
    /// and the selection goes back as it was.
    fn push_scale_to_text(&self, e: &Editor) {
        let (cf, pf) = {
            let p = e.props();
            let mut cf = CHARFORMAT2W::default();
            cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
            cf.Base.dwMask = CFM_SIZE | CFM_SPACING;
            cf.Base.yHeight = p.char_format.Base.yHeight;
            cf.sSpacing = p.char_format.sSpacing;
            let mut pf = PARAFORMAT2::default();
            pf.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
            pf.Base.dwMask = PFM_LINESPACING;
            pf.bLineSpacingRule = p.para_format.bLineSpacingRule;
            pf.dyLineSpacing = p.para_format.dyLineSpacing;
            (cf, pf)
        };
        let (start, end) = e.selection();
        e.without_undo(|| {
            e.send(
                EM_SETCHARFORMAT,
                SCF_ALL as usize | SCF_NOKBUPDATE,
                &cf as *const _ as isize,
            );
            if self.multiline() {
                // EM_SETPARAFORMAT takes the selection: all of it, then back.
                if e.send(EM_SETSEL, 0, -1).1 {
                    e.send(EM_SETPARAFORMAT, 0, &pf as *const _ as isize);
                    let restored = e.try_set_selection(start, end) || e.try_set_selection(end, end);
                    debug_assert!(restored, "the selection could not be put back");
                }
            } else {
                e.send(EM_SETPARAFORMAT, 0, &pf as *const _ as isize);
            }
        });
    }

    fn limit_of(&self, e: &Editor) -> u32 {
        let Some(max) = self.config.borrow().max_length else {
            return i32::MAX as u32;
        };
        let count = |units: &[u16]| (units.len(), char_count(units));
        let (units, chars) = if self.is_sensitive() {
            e.with_text_wiped(count).unwrap_or((0, 0))
        } else {
            count(&e.text_units())
        };
        let room = (max as usize).saturating_sub(chars);
        (units + room).min(i32::MAX as usize) as u32
    }

    /// Reports how far several lines scrolled, the text's height and the
    /// viewport's to a bar of the app's that follows them
    /// (`InputConfig::report_scroll`), when any of them changed since
    /// last reported.
    fn report_scroll(&self) {
        self.with_editor(|e| self.report_scroll_on(e));
    }

    fn report_scroll_on(&self, e: &Editor) {
        {
            let config = self.config.borrow();
            if !config.report_scroll || !config.multiline {
                return;
            }
        }
        let (w, h) = self.size.get();
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let s = self.scale.get().max(0.01);
        let (min, max, pos, _) = e.vscroll();
        let content = ((max - min) as f32 / s).max(h);
        let now = (pos as f32 / s, content, w, h);
        if self.reported_scroll.replace(Some(now)) == Some(now) {
            return;
        }
        let Some(surface) = Surface::by_key(self.surface) else {
            return;
        };
        surface.control(|c| {
            c.input_scroll(
                self.id,
                Point::new(Points::ZERO, Points(now.0)),
                Size::new(Points(w), Points(content)),
                Size::new(Points(w), Points(h)),
            );
        });
    }

    /// The caret shows (again) for a whole blink: typing and moving never
    /// leave it hidden.
    fn wake_caret(&self) {
        self.caret_on.set(true);
        blink::restart();
    }

    /// The caret in the content box (points: x, y, width, height).
    fn caret_rect(&self) -> Option<(f32, f32, f32, f32)> {
        self.with_editor(|e| self.caret_rect_on(e))
    }

    fn caret_rect_on(&self, e: &Editor) -> (f32, f32, f32, f32) {
        let caret = e.caret();
        let (ox, oy) = self.origin.get();
        let s = self.scale.get().max(0.01);
        (
            (caret.x - ox) as f32 / s,
            (caret.y - oy) as f32 / s,
            caret.width as f32 / s,
            caret.height as f32 / s,
        )
    }

    /// Records what RichEdit draws, in the content box's points, as
    /// `drawn`. While an input method's edit holds the text (committing a
    /// composition) RichEdit draws nothing: the last drawing stays, or the
    /// field would flash empty for a frame. Recorded with a context of
    /// its own, then drawn in the window's pass.
    fn record(&self, cx: &DrawCx<'_>, e: &Editor, bounds: RECT, key: DrawnKey) {
        let (ox, oy) = self.origin.get();
        let s = cx.scale.max(0.01);
        if self.use_gdi.get() {
            let bw = (bounds.right - bounds.left).max(0) as u32;
            let bh = (bounds.bottom - bounds.top).max(0) as u32;
            let Some(bgra) = e.draw_gdi_bgra(bounds) else {
                return;
            };
            let list = crate::decor::layer::with_context(cx.gfx, |dc| {
                // SAFETY: COM calls on a context nobody else draws with;
                // `bgra` holds `bw * 4 * bh` bytes and outlives `CreateBitmap`.
                unsafe {
                    let bmp_props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0 * s,
                        dpiY: 96.0 * s,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        colorContext: std::mem::ManuallyDrop::new(None),
                    };
                    let bmp = dc
                        .CreateBitmap(
                            D2D_SIZE_U {
                                width: bw,
                                height: bh,
                            },
                            Some(bgra.as_ptr().cast()),
                            bw * 4,
                            &bmp_props,
                        )
                        .ok()?;
                    let list = dc.CreateCommandList().ok()?;
                    dc.SetTarget(&list);
                    dc.SetDpi(96.0 * s, 96.0 * s);
                    dc.BeginDraw();
                    dc.SetTransform(&Matrix3x2::identity());
                    let dest = rect_f(
                        (bounds.left - ox) as f32 / s,
                        (bounds.top - oy) as f32 / s,
                        bw as f32 / s,
                        bh as f32 / s,
                    );
                    dc.DrawBitmap(
                        &bmp,
                        Some(&dest),
                        1.0,
                        D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                        None,
                        None,
                    );
                    let ended = dc.EndDraw(None, None);
                    dc.SetTarget(None);
                    (ended.is_ok() && list.Close().is_ok()).then_some(list)
                }
            })
            .flatten();
            if let Some(list) = list {
                self.drawn.replace(Some(CachedDrawn { key, list }));
                e.clear_visual_dirty();
                #[cfg(test)]
                self.record_count.set(self.record_count.get() + 1);
            }
            return;
        }
        let list = crate::decor::layer::with_context(cx.gfx, |dc| {
            // SAFETY: COM calls on a context nobody else draws with;
            // `EndDraw` follows `BeginDraw`, the list is closed before use.
            unsafe {
                let list = dc.CreateCommandList().ok()?;
                dc.SetTarget(&list);
                dc.SetDpi(96.0 * s, 96.0 * s);
                let params = cx.dc.GetTextRenderingParams().ok();
                dc.SetTextRenderingParams(params.as_ref());
                dc.BeginDraw();
                // RichEdit draws its client pixels in units of GDI's DPI,
                // not the target's: scaled to the target's (nothing on a
                // monitor at the system's scale), then the origin comes
                // back to the view's points.
                let k = Surface::by_key(self.surface)
                    .map_or(1.0, |surface| richedit::target_scale(surface.hwnd(), s));
                dc.SetTransform(&Matrix3x2 {
                    M11: k,
                    M12: 0.0,
                    M21: 0.0,
                    M22: k,
                    M31: -ox as f32 / s,
                    M32: -oy as f32 / s,
                });
                let drawn = e.draw(dc.as_raw(), bounds);
                let ended = dc.EndDraw(None, None);
                dc.SetTarget(None);
                (drawn && ended.is_ok() && list.Close().is_ok()).then_some(list)
            }
        })
        .flatten();
        if let Some(list) = list {
            self.drawn.replace(Some(CachedDrawn { key, list }));
            e.clear_visual_dirty();
            #[cfg(test)]
            self.record_count.set(self.record_count.get() + 1);
        }
    }
}

impl Hosted for InputState {
    fn draw(&self, cx: &mut DrawCx<'_>, size: (f32, f32)) {
        if !self.binding_live() {
            self.drawn.take();
            return;
        }
        // Compute updated origin and host window before borrowing the editor,
        // deferring RichEdit's `update_client_on` until inside `e.drawing()`
        // so `OnTxPropertyBitsChange(TXTBIT_CLIENTRECTCHANGE)` does not fire
        // `TxInvalidateRect` -> `view.changed()` and trigger a duplicate paint
        // on every scroll frame.
        let mut shown = None;
        if let Some(view) = self.view.upgrade()
            && let Some(surface) = Surface::by_key(self.surface)
        {
            let hwnd = crate::app_window::hwnd_showing(&surface, &view);
            let window_scale = if cx.window.is_some() {
                cx.scale
            } else if hwnd.is_invalid() {
                surface.scale()
            } else {
                crate::window::dpi(hwnd) as f32 / 96.0
            };
            let content = content_rect(&view, self);
            let (origin, transform) =
                Self::geometry_of_scales(&view, content, cx.scale, window_scale);
            self.origin.set(origin);
            self.client_transform.set(transform);
            shown = Some(hwnd);
        }
        self.set_size(size);
        let fonts_changed = self.font_generation.get() != crate::text::font_generation();
        let scale_changed = self.scale.get() != cx.scale;
        let mode_pending = self.pending_gdi.get().is_some() && !self.migration_blocked();
        let resolved = if fonts_changed || scale_changed || mode_pending {
            if fonts_changed {
                self.format.borrow_mut().take();
                self.line_height.set(None);
                self.placeholder.borrow_mut().take();
            }
            let (generation, resolved) = self.resolve_font();
            self.ensure_editor_mode(resolved.gdi_custom);
            Some((generation, resolved))
        } else {
            None
        };
        let editor = self.editor.borrow();
        let Some(e) = editor.as_ref() else { return };
        // Inside the window's paint: what RichEdit invalidates while it
        // is told its size/origin and drawn is drawn now (asking for another
        // paint here would schedule a duplicate frame).
        let _drawing = e.drawing();
        if let Some(shown) = shown {
            e.show_in(shown);
        }
        if let Some((generation, resolved)) = resolved {
            self.scale.set(cx.scale);
            self.apply_formats_to(e, &resolved, generation);
        }
        self.update_client_on(e);
        let bounds = self.client();
        let secure = self.config.borrow().secure;
        let key = DrawnKey {
            gfx_gen: crate::gfx::generation(),
            font_gen: self.font_generation.get(),
            params_gen: crate::text::rendering_params_generation(),
            text_params_ptr: cx.text_params.as_ref().map_or(0, |p| p.as_raw() as usize),
            scale_bits: cx.scale.to_bits(),
            size_px: (
                (bounds.right - bounds.left).max(0),
                (bounds.bottom - bounds.top).max(0),
            ),
            use_gdi: self.use_gdi.get(),
            secure,
            focused_origin: self.focused.get().then(|| self.origin.get()),
        };
        // Never retain a recording across a graphics-device loss, security-mode
        // transition, or backend switch even if re-recording fails below.
        {
            let mut drawn = self.drawn.borrow_mut();
            if drawn.as_ref().is_some_and(|d| {
                d.key.gfx_gen != key.gfx_gen
                    || d.key.secure != key.secure
                    || d.key.use_gdi != key.use_gdi
            }) {
                *drawn = None;
            }
        }
        let needs_record =
            e.is_visual_dirty() || self.drawn.borrow().as_ref().is_none_or(|d| d.key != key);
        if needs_record {
            self.record(cx, e, bounds, key);
            if self.drawn.borrow().as_ref().is_some_and(|d| d.key == key) && !e.is_visual_dirty() {
                self.record_retries.set(0);
            } else if !self.is_composing()
                && bounds.right > bounds.left
                && bounds.bottom > bounds.top
                && self.record_retries.get() < 2
                && let Some(view) = self.view.upgrade()
            {
                self.record_retries.set(self.record_retries.get() + 1);
                view.changed();
            }
        } else {
            self.record_retries.set(0);
        }
        let (w, h) = size;
        let multiline = self.multiline();
        if multiline {
            cx.push_clip_rect(0.0, 0.0, w, h);
        } else {
            // One line may be taller than its box: it stays centered and the
            // view's bounds clip it.
            cx.push_clip_rect(0.0, -1.0e4, w, 2.0e4);
        }
        // Every change of the scroll, the text or the size draws again, so
        // a built-in bar hears of each here.
        self.report_scroll_on(e);
        let config = self.config.borrow();
        let color = self.anim_color.get().unwrap_or(config.style.color);
        let empty = e.is_empty();

        if empty && let Some((placeholder, placeholder_height)) = self.placeholder_layout() {
            let tint = config
                .placeholder_color
                .unwrap_or_else(|| color.with_alpha(0.5));
            let y = if multiline {
                0.0
            } else {
                (h - placeholder_height) / 2.0
            };
            // SAFETY: a COM call between BeginDraw and EndDraw.
            unsafe {
                cx.dc.DrawTextLayout(
                    Vector2 { X: 0.0, Y: y },
                    &placeholder,
                    cx.solid(tint),
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
        }
        // RichEdit lays the text out (and sizes its caret from the field's
        // format) only when it draws: an empty field is drawn too (nothing
        // shows, the background is transparent), or its first caret keeps
        // the height of the default font. The recording is in the content
        // box's points, as this item draws.
        // RichEdit takes the text color as a COLORREF, which has no alpha
        // (`colorref`): it would draw a transparent or translucent color
        // opaque. The color's alpha is applied to its drawing here instead,
        // so a field whose text is transparent (`OtpInput`'s, over its
        // cells) shows nothing of its text.
        let text_alpha = alpha(color);
        if text_alpha > 0.0
            && self.binding_live()
            && let Some(drawn) = &*self.drawn.borrow()
        {
            let faded = text_alpha < 1.0;
            if faded {
                cx.push_opacity(text_alpha);
            }
            // SAFETY: a COM call between BeginDraw and EndDraw.
            unsafe {
                cx.dc.DrawImage(
                    &drawn.list,
                    None,
                    None,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER,
                );
            }
            if faded {
                cx.pop();
            }
        }

        let caret = e.caret();
        let caret_shown = self.focused.get()
            && self.active.get()
            && self.caret_on.get()
            && caret.shown
            && config.editable
            && !config.caret_hidden;
        if caret_shown {
            let (x, y, cw, ch) = self.caret_rect_on(e);
            // On whole pixels, so that the caret stays sharp.
            let snap = |v: f32| (v * cx.scale).round() / cx.scale;
            let tint = config.caret_color.unwrap_or(color);
            // SAFETY: as above.
            unsafe {
                cx.dc.FillRectangle(
                    &rect_f(snap(x), y, cw.max(1.0 / cx.scale), ch),
                    cx.solid(tint),
                );
            }
        }
        let indicator = multiline && config.scrollbar_visible;
        drop(config);
        if indicator {
            // RichEdit has no window of its own: the `WS_VSCROLL` bar it
            // keeps the range of is never drawn, so the field draws the
            // platform's indicator over its text, as a scroll view does.
            let (min, max, pos, page) = e.vscroll();
            if let Some((x, y, bw, bh)) = indicator_thumb((w, h), min, max, pos, page, cx.scale) {
                crate::scroll::draw_knob(cx, x, y, bw, bh, 1.0);
            }
        }
        cx.pop();
    }

    fn hit(&self, _x: f32, _y: f32, _size: (f32, f32)) -> bool {
        // The pointer goes to the input's view ([`pointer`]), padding
        // included, so that a press anywhere in the field places the caret.
        false
    }

    fn cursor(&self, _x: f32, _y: f32) -> Option<crate::input::Cursor> {
        Some(crate::input::Cursor::Text)
    }

    fn clips_to_bounds(&self) -> bool {
        true
    }
}

/// RichEdit's text mode: rich text with many undo levels. Plain text mode
/// would suit the field's single format, but it ignores the paragraph
/// format's line spacing, which then drew lines at the font's height
/// instead of the line height the field is laid out with (#2655). The text
/// still keeps one format: the field never forwards the formatting
/// shortcuts, pastes insert plain text and RichEdit's drag and drop is off.
const TEXT_MODE: i32 = TM_RICHTEXT.0 | TM_MULTILEVELUNDO.0 | TM_MULTICODEPAGE.0;

/// `SCF_NOKBUPDATE`: set a character format without letting RichEdit switch
/// the keyboard layout to its language.
const SCF_NOKBUPDATE: usize = 0x0020;

/// The property bits of a config (DirectWrite drawing, rich text as
/// [`TEXT_MODE`] says, lines, read-only, password); RichEdit's own drag and
/// drop stays off (the window is the drop target of files).
fn base_bits(config: &InputConfig) -> u32 {
    // The selection shows only while the field has the keys, as on the
    // other platforms.
    let mut bits = TXTBIT_D2DDWRITE
        | TXTBIT_RICHTEXT
        | TXTBIT_AUTOWORDSEL
        | TXTBIT_DISABLEDRAG
        | TXTBIT_HIDESELECTION;
    if config.multiline {
        bits |= TXTBIT_MULTILINE | TXTBIT_WORDWRAP;
    }
    if !config.editable {
        bits |= TXTBIT_READONLY;
    }
    if config.secure {
        bits |= TXTBIT_USEPASSWORD;
    }
    bits
}

/// The alpha of a color, 0 to 1: what [`colorref`] leaves out.
fn alpha(c: Color) -> f32 {
    (c.0 & 0xff) as f32 / 255.0
}

fn colorref(c: Color) -> COLORREF {
    let v = c.0;
    let (r, g, b) = ((v >> 24) & 0xff, (v >> 16) & 0xff, (v >> 8) & 0xff);
    COLORREF(r | (g << 8) | (b << 16))
}

fn metrics(layout: &IDWriteTextLayout) -> DWRITE_TEXT_METRICS {
    let mut m = DWRITE_TEXT_METRICS::default();
    // SAFETY: a local out value.
    let _ = unsafe { layout.GetMetrics(&mut m) };
    m
}

/// Applies `CFM_LCID` to both RichEdit's default format and existing runs
/// without triggering keyboard-layout auto-switching (`SCF_NOKBUPDATE`) or
/// polluting the user's undo stack.
fn apply_lcid_to(e: &Editor, lcid: u32) {
    let mut cf = CHARFORMAT2W::default();
    cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
    cf.Base.dwMask = CFM_LCID;
    cf.lcid = lcid;
    let ptr = &cf as *const CHARFORMAT2W as isize;
    e.without_undo(|| {
        e.send(EM_SETCHARFORMAT, SCF_DEFAULT as usize | SCF_NOKBUPDATE, ptr);
        e.send(EM_SETCHARFORMAT, SCF_ALL as usize | SCF_NOKBUPDATE, ptr);
    });
}

/// Maps a BCP 47 locale tag to a concrete Win32 `LCID` for RichEdit's
/// `CHARFORMAT2W::lcid`, resolving neutral tags (e.g. `"ja"` -> `"ja-JP"`)
/// so RichEdit receives a specific LCID rather than `LOCALE_CUSTOM_UNSPECIFIED`.
fn locale_to_lcid(locale: Option<nsh_core::platform::Locale>) -> Option<u32> {
    use windows::{
        Win32::Globalization::{LocaleNameToLCID, ResolveLocaleName},
        core::PCWSTR,
    };
    const LOCALE_CUSTOM_UNSPECIFIED: u32 = 0x1000;
    let locale = locale?;
    let name = HSTRING::from(locale.as_str());
    let mut resolved = [0u16; 85];
    // SAFETY: `name` is NUL-terminated; `resolved` is a valid writable UTF-16 buffer.
    let len = unsafe { ResolveLocaleName(&name, Some(&mut resolved)) };
    let lcid = if len > 0 {
        let wide = PCWSTR::from_raw(resolved.as_ptr());
        // SAFETY: `ResolveLocaleName` wrote a NUL-terminated locale name into `resolved`.
        unsafe { LocaleNameToLCID(wide, 0) }
    } else {
        // SAFETY: `name` is NUL-terminated.
        unsafe { LocaleNameToLCID(&name, 0) }
    };
    (lcid != 0 && lcid != LOCALE_CUSTOM_UNSPECIFIED).then_some(lcid)
}

/// Copies `face` into RichEdit's 32-unit `szFaceName` buffer, keeping a
/// trailing NUL and never splitting a UTF-16 surrogate pair.
fn copy_face_name(dst: &mut [u16; 32], face: &str) {
    *dst = [0; 32];
    let limit = dst.len() - 1;
    let mut pos = 0;
    for ch in face.chars() {
        let n = ch.len_utf16();
        if pos + n > limit {
            break;
        }
        ch.encode_utf16(&mut dst[pos..pos + n]);
        pos += n;
    }
}

/// The resolved face name of a `fontFamily` list at regular weight.
#[cfg(test)]
fn family(name: Option<&str>) -> String {
    crate::text::resolve_family(name, 400, false).gdi_name
}

/// Where a multiline field of `size` points draws its scroll indicator's
/// thumb, from RichEdit's vertical range (`min..max`, position `pos` and
/// page `page`, in pixels at `scale`); `None` when all the text fits.
fn indicator_thumb(
    size: (f32, f32),
    min: i32,
    max: i32,
    pos: i32,
    page: i32,
    scale: f32,
) -> Option<(f32, f32, f32, f32)> {
    use nsh_core::scroll::INDICATOR_THICK;
    const MARGIN: f32 = 2.0;
    const MIN_THUMB: f32 = 20.0;
    let (w, h) = size;
    let s = scale.max(0.01);
    let content = (max - min) as f32 / s;
    let viewport = if page > 0 { page as f32 / s } else { h };
    if content <= viewport + 0.5 || h <= 2.0 * MARGIN {
        return None;
    }
    let track = h - 2.0 * MARGIN;
    let thumb = (track * viewport / content).clamp(MIN_THUMB.min(track), track);
    let travel = (content - viewport).max(1.0);
    let at = ((pos - min) as f32 / s / travel).clamp(0.0, 1.0);
    let thick = INDICATOR_THICK.0;
    Some((
        w - thick - MARGIN,
        MARGIN + (track - thumb) * at,
        thick,
        thumb,
    ))
}

/// The distance between lines of several lines in `style`, as the core
/// measures the field ([`crate::text::DWriteTextEngine`]): its line height,
/// else its font's natural one.
fn line_pitch(style: &nsh_core::ResolvedTextStyle) -> f32 {
    thread_local! {
        static ENGINE: crate::text::DWriteTextEngine = crate::text::DWriteTextEngine::default();
    }
    if style.line_height.0 > 0.0 {
        return style.line_height.0;
    }
    ENGINE.with(|e| e.natural_line_height(style))
}

fn scroll_flags(config: &InputConfig) -> u32 {
    if !config.multiline {
        return ES_AUTOHSCROLL;
    }
    ES_AUTOVSCROLL | WS_VSCROLL.0
}

/// The horizontal alignment of the text (0: left, 1: right).
fn xalign(config: &InputConfig) -> f32 {
    match config.align {
        TextAlign::Center => 0.5,
        TextAlign::Right => 1.0,
        TextAlign::Left | TextAlign::Justify => 0.0,
        TextAlign::Auto if config.rtl => 1.0,
        TextAlign::Auto => 0.0,
    }
}

fn dwrite_align(config: &InputConfig) -> DWRITE_TEXT_ALIGNMENT {
    match config.align {
        TextAlign::Justify => DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
        _ => match xalign(config) {
            a if a > 0.75 => DWRITE_TEXT_ALIGNMENT_TRAILING,
            a if a > 0.25 => DWRITE_TEXT_ALIGNMENT_CENTER,
            _ => DWRITE_TEXT_ALIGNMENT_LEADING,
        },
    }
}

// --- Focus -------------------------------------------------------------------

/// A surface's focused field, and whether its window is active.
#[derive(Default)]
struct Focus {
    view: Option<NshView>,
    pending: Vec<PendingFocus>,
    inactive: bool,
}

struct PendingFocus {
    view: WeakView,
    automatic: bool,
}

thread_local! {
    /// The focus of each surface of this thread, by surface key.
    static FOCUS: RefCell<FxHashMap<u64, Focus>> = RefCell::default();
}

/// The input of a view: a function, so that the view's state is not
/// borrowed through an `if let` block (focusing borrows it mutably).
fn input_of(view: &NshView) -> Option<Rc<InputState>> {
    view.state().input.clone()
}

/// Whether `view` is a sensitive input ([`sensitive`]): its value is never set from outside.
pub(crate) fn is_sensitive(view: &NshView) -> bool {
    input_of(view).is_some_and(|input| input.is_sensitive())
}

/// The field's text, whether it is read-only and whether it is secure, for
/// UI Automation's Value pattern ([`crate::access`]).
#[allow(dead_code)] // For `crate::access`'s Value pattern.
pub(crate) fn accessible_value(view: &NshView) -> Option<crate::access::FieldValue> {
    let input = input_of(view)?;
    let config = input.config.borrow();
    Some(crate::access::FieldValue {
        text: if config.secure {
            String::new()
        } else {
            input.text()
        },
        read_only: !config.editable || input.is_sensitive(),
        password: config.secure || input.is_sensitive(),
    })
}

/// Replaces the field's text as typing it would (UI Automation's
/// `SetValue`): `maxLength` applies, undo takes it back and the change is
/// reported. False when it cannot (read-only).
#[allow(dead_code)] // For `crate::access`'s Value pattern.
pub(crate) fn set_accessible_value(surface: &Rc<Surface>, view: &NshView, text: &str) -> bool {
    let Some(input) = input_of(view) else {
        return false;
    };
    // A sensitive input takes text only through `nsh_core::sensitive::fill`.
    if !input.config.borrow().editable || input.is_sensitive() {
        return false;
    }
    let text = pasted(text, input.multiline());
    input.send(EM_SETSEL, 0, -1);
    replace_selection(&input, &text);
    process(surface, view, &input);
    true
}

/// `InputRef.insertText`: replaces the selection with `text` as a paste
/// would (`maxLength` applies, line breaks become spaces in a single-line
/// field, undo takes it back as one step and the change is reported), for
/// an app that took a paste over (`pasteBehavior: "report"`). Nothing
/// happens in a read-only field or during an IME composition.
pub(crate) fn insert_text(view: &NshView, text: &str) {
    let Some(input) = input_of(view) else {
        return;
    };
    if !input.config.borrow().editable || input.is_composing() || input.is_sensitive() {
        return;
    }
    let text = pasted(text, input.multiline());
    let (start, end) = input.selection();
    if text.is_empty() && start == end {
        return;
    }
    // A step of its own in the undo history, apart from typing around it.
    input.send(EM_STOPGROUPTYPING, 0, 0);
    replace_selection(&input, &text.replace('\n', "\r"));
    if let Some(surface) = surface_of(view) {
        process(&surface, view, &input);
    }
    view.changed();
}

/// The field that has the keyboard focus.
pub(crate) fn focused(surface: &Surface) -> Option<NshView> {
    let view = FOCUS.with(|f| f.borrow().get(&surface.key()).and_then(|f| f.view.clone()))?;
    // A field the app removed loses the focus quietly (its node is gone).
    if view.attached()
        && view.state().input.is_some()
        && (!is_sensitive(&view) || sensitive::live(surface, &view))
    {
        return Some(view);
    }
    drop_quietly(surface, &view);
    None
}

/// Native editing is routed to one window; an inactive sibling may retain logical focus.
pub(crate) fn receiving(surface: &Surface) -> Option<NshView> {
    let root = surface.input_root();
    focused(surface).filter(|field| crate::input::holds(&root, field))
}

fn pending(surface: &Surface, eligible: impl Fn(&NshView, bool) -> bool) -> Option<NshView> {
    FOCUS.with(|f| {
        f.borrow()
            .get(&surface.key())?
            .pending
            .iter()
            .find_map(|p| p.view.upgrade().filter(|v| eligible(v, p.automatic)))
    })
}

fn defer_focus(surface: &Surface, view: &NshView, automatic: bool) {
    FOCUS.with(|f| {
        let mut focuses = f.borrow_mut();
        let requests = &mut focuses.entry(surface.key()).or_default().pending;
        if !automatic {
            requests.clear();
        }
        requests.push(PendingFocus {
            view: view.downgrade(),
            automatic,
        });
    });
}

fn cancel_requests(surface: &Surface, matches: impl Fn(&PendingFocus) -> bool) {
    FOCUS.with(|f| {
        if let Some(f) = f.borrow_mut().get_mut(&surface.key()) {
            f.pending.retain(|p| p.view.is_alive() && !matches(p));
        }
    });
}

pub(crate) fn clear_pending(surface: &Surface) {
    cancel_requests(surface, |_| true);
}

fn cancel_pending(surface: &Surface, view: &NshView) {
    cancel_requests(surface, |p| p.view.ptr_eq(view));
}

fn admit_focus(surface: &Surface) {
    let ready = pending(surface, |view, _| sensitive::live(surface, view));
    if let Some(view) = ready {
        clear_pending(surface);
        focus(&view);
    }
}

/// Updates RichEdit's client origin and IME placement when the surface's
/// focused field lies inside `ancestor` (used on motion-cache hits where
/// descendant `draw` calls are skipped).
pub(crate) fn follow_focused_in(surface_key: u64, ancestor: &NshView) {
    let field = FOCUS.with(|f| f.borrow().get(&surface_key).and_then(|f| f.view.clone()));
    let Some(field) = field else {
        return;
    };
    if field.attached()
        && crate::input::holds(ancestor, &field)
        && let Some(input) = input_of(&field)
    {
        input.follow(&field);
    }
}

/// True while `view` hosts a text input with an active IME composition.
pub(crate) fn is_composing(view: &NshView) -> bool {
    input_of(view).is_some_and(|i| i.is_composing())
}

/// Toggles the blinking caret phase on `view` and invalidates it (shared
/// between the system blink timer and unit tests).
fn toggle_caret_phase(view: &NshView) {
    if let Some(input) = input_of(view) {
        input.caret_on.set(!input.caret_on.get());
        view.changed();
    }
}

/// Triggers one caret blink toggle on `view` through the production blink
/// invalidation path (unit tests only).
#[cfg(test)]
pub(crate) fn blink_caret_for_test(view: &NshView) {
    toggle_caret_phase(view);
}

/// `view` was removed ([`crate::input::removed`]): a field in it loses the
/// focus without a blur, its `FOCUSED` state cleared.
pub(crate) fn removed(surface: &Surface, view: &NshView) {
    cancel_requests(surface, |p| {
        p.view
            .upgrade()
            .is_some_and(|v| crate::input::holds(view, &v))
    });
    let field = FOCUS.with(|f| f.borrow().get(&surface.key()).and_then(|f| f.view.clone()));
    if let Some(field) = field
        && crate::input::holds(view, &field)
    {
        drop_quietly(surface, &field);
        crate::input::set_state(surface, &field, state::FOCUSED, false);
    }
    sensitive::retire_within(surface, view);
}

/// The focused `field` loses the focus without a word.
fn drop_quietly(surface: &Surface, field: &NshView) {
    if let Some(input) = input_of(field) {
        input.focused.set(false);
        input.with_editor(|e| e.set_focus(false));
    }
    FOCUS.with(|f| {
        if let Some(f) = f.borrow_mut().get_mut(&surface.key()) {
            f.view = None;
        }
    });
    update_ime(surface);
    blink::update();
}

/// The surface stopped (its views are detached): its focused field goes
/// now, while the thread is alive, rather than with the thread's locals,
/// whose destruction order is undefined (#1767).
pub(crate) fn stopped(surface: &Surface) {
    clear_pending(surface);
    let view = FOCUS.with(|f| {
        f.borrow_mut()
            .get_mut(&surface.key())
            .and_then(|f| f.view.take())
    });
    if let Some(input) = view.as_ref().and_then(input_of) {
        input.focused.set(false);
    }
    // Dropped outside the borrow: the field's editor drops with it.
    drop(view);
    blink::update();
}

/// The surface's window was destroyed: forgets its focus entirely.
pub(crate) fn destroyed(surface: &Surface) {
    stopped(surface);
    FOCUS.with(|f| f.borrow_mut().remove(&surface.key()));
}

fn window_active(surface: &Surface) -> bool {
    FOCUS.with(|f| f.borrow().get(&surface.key()).is_none_or(|f| !f.inactive))
}

/// Moves the surface's focus to `view` (or nowhere), reporting the blur of
/// the field that had it, then the focus of the new one.
fn set_focus(surface: &Rc<Surface>, view: Option<&NshView>) {
    move_focus(surface, focused(surface), view);
}

fn move_focus(surface: &Rc<Surface>, old: Option<NshView>, view: Option<&NshView>) {
    if view.is_some() {
        clear_pending(surface);
    }
    if old.as_ref() == view {
        return;
    }
    // A sensitive field out of its window, or animating out, takes no keys.
    if let Some(view) = view
        && is_sensitive(view)
        && !sensitive::live(surface, view)
    {
        return;
    }
    if let Some(view) = view {
        // A custom view of this window gives its keyboard focus to the
        // field, as the field's gives way to the view's
        // (`crate::keyboard`).
        crate::keyboard::blur_window(surface, crate::app_window::window_of(surface, view));
    }
    surface.chrome.context_area.take();
    if let Some(old) = &old {
        if let Some(input) = input_of(old) {
            if input.is_composing() {
                // What is composed stays, where it was typed.
                notify_composition(surface, CPS_COMPLETE);
            }
            input.focused.set(false);
            input.dragging.set(false);
            input.select_on_up.set(false);
            input.with_editor(|e| e.set_focus(false));
            process(surface, old, &input);
            if input.is_sensitive() {
                // Losing the focus hides it, and no ticket from before reaches it.
                input.announce(Some(false));
            }
        }
        FOCUS.with(|f| f.borrow_mut().entry(surface.key()).or_default().view = None);
        // A key removed for the old field, not yet dispatched, and its held presses end with it.
        sensitive::turn::cancel();
        crate::input::set_state(surface, old, state::FOCUSED, false);
        send(surface, old, EventKind::Blur, || EventPayload::None);
        old.changed();
    }
    if let Some(view) = view
        && let Some(input) = input_of(view)
    {
        FOCUS.with(|f| f.borrow_mut().entry(surface.key()).or_default().view = Some(view.clone()));
        input.focused.set(true);
        input.entered_focus();
        input.record_retries.set(0);
        input.active.set(window_active(surface));
        input.follow(view);
        update_ime(surface);
        if input.active.get() {
            input.with_editor(|e| e.set_focus(true));
        }
        input.wake_caret();
        crate::input::set_state(surface, view, state::FOCUSED, true);
        send(surface, view, EventKind::Focus, || EventPayload::None);
        // The scroll views around bring the field into view.
        crate::scroll::reveal(surface, view);
        crate::access::focus_changed(surface, view);
        process(surface, view, &input);
        view.changed();
    }
    update_ime(surface);
    blink::update();
}

// --- The IME -----------------------------------------------------------------

/// Enables the IME on the window showing the focused editable, non-secure
/// field and on the host window RichEdit reads its input context from, and
/// detaches it from every other window of the surface.
fn update_ime(surface: &Surface) {
    let focused = FOCUS.with(|f| f.borrow().get(&surface.key()).and_then(|f| f.view.clone()));
    let shown = focused
        .clone()
        .filter(|v| {
            input_of(v).is_some_and(|input| {
                let c = input.config.borrow();
                c.editable && !c.secure && !input.is_sensitive()
            })
        })
        .map(|v| crate::app_window::hwnd_showing(surface, &v));
    // A sensitive field's windows must really be detached, or it types nothing.
    let sensitive = focused.and_then(|v| {
        let input = input_of(&v).filter(|input| input.is_sensitive())?;
        Some((input, crate::app_window::hwnd_showing(surface, &v)))
    });
    let host = surface.hwnd();
    let mut detached = sensitive
        .as_ref()
        .is_some_and(|(_, w)| !w.is_invalid() && !host.is_invalid());
    for hwnd in crate::app_window::hwnds(surface).into_iter().chain([host]) {
        if hwnd.is_invalid() {
            continue;
        }
        let on = shown.is_some_and(|w| hwnd == w || hwnd == host);
        // SAFETY: plain calls on the surface's live windows; a null context
        // with no flags detaches the IME, IACE_DEFAULT restores the window's own.
        let done = unsafe {
            ImmAssociateContextEx(hwnd, HIMC::default(), if on { IACE_DEFAULT } else { 0 })
        }
        .as_bool();
        if sensitive
            .as_ref()
            .is_some_and(|(_, w)| hwnd == *w || hwnd == host)
        {
            detached &= done && !on;
        }
    }
    if let Some((input, _)) = sensitive {
        input.ime_off.set(detached);
    }
}

/// `Command::CommitComposition`: the IME finishes what it composes, as when
/// the field loses the focus, and the end applies a value JS wrote during
/// the composition. With such a value it drops it instead (`CPS_CANCEL`) and
/// the value replaces it: the commit would be a newer edit, which leaves the
/// value stale.
pub(crate) fn commit_composition(view: &NshView) {
    let Some(input) = input_of(view) else {
        return;
    };
    if !input.is_composing() {
        return;
    }
    let Some(surface) = surface_of(view) else {
        return;
    };
    let action = if input.pending.borrow().is_some() {
        CPS_CANCEL
    } else {
        CPS_COMPLETE
    };
    notify_composition(&surface, action);
    process(&surface, view, &input);
    view.changed();
}

/// Tells the IME to finish (`CPS_COMPLETE`) or drop (`CPS_CANCEL`) what it
/// composes.
fn notify_composition(surface: &Surface, action: NOTIFY_IME_INDEX) {
    let hwnd = surface.hwnd();
    if hwnd.is_invalid() {
        return;
    }
    // SAFETY: the context is released after use.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_invalid() {
            return;
        }
        let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, action, 0);
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

/// Keeps the focused field's RichEdit / IME geometry aligned when an ancestor
/// scroll view moves, even if the field has scrolled out of the viewport and
/// its `draw()` is culled.
pub(crate) fn focused_scrolled(surface: &Surface) {
    if let Some(view) = focused(surface)
        && let Some(input) = input_of(&view)
    {
        input.follow(&view);
    }
}

/// IME messages, which RichEdit handles for the focused field (it draws
/// the composition in place and places the candidates at its caret);
/// `None` for default handling.
pub(crate) fn ime(
    surface: &Rc<Surface>,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    let view = receiving(surface)?;
    let input = input_of(&view)?;
    if input.is_sensitive() {
        return Some(LRESULT(0));
    }
    let lparam = if msg == WM_IME_SETCONTEXT {
        // The composition is drawn in the field, not in the IME's own
        // window.
        LPARAM(lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize))
    } else {
        lparam
    };
    if matches!(msg, WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION) {
        input.follow(&view);
    }
    let (result, handled) = input.send(msg, wparam.0, lparam.0);
    if matches!(
        msg,
        WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION
    ) {
        input.wake_caret();
        if input.editor.borrow().is_some() {
            process(surface, &view, &input);
        } else if msg == WM_IME_ENDCOMPOSITION
            && !input.is_composing()
            && (input.pending_gdi.get().is_some()
                || input.font_generation.get() != crate::text::font_generation())
        {
            input.apply_formats();
            view.changed();
        }
    }
    if handled {
        Some(result)
    } else {
        // SAFETY: default handling of the window's message.
        Some(unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
    }
}

// --- Edits and events ----------------------------------------------------------

/// Sends `kind` if JS listens to it.
fn send(
    surface: &Surface,
    view: &NshView,
    kind: EventKind,
    payload: impl FnOnce() -> EventPayload,
) {
    let (id, listens) = {
        let s = view.state();
        (s.id, s.events.contains(kind))
    };
    if listens {
        surface.event(id, kind, payload());
    }
}

fn key_press(surface: &Surface, view: &NshView, key: &str) {
    send(surface, view, EventKind::KeyPress, || {
        EventPayload::Map(vec![("key", PayloadValue::Str(key.to_owned()))])
    });
}

/// Reports the selection if it moved and JS listens, then the caret.
fn report_selection(surface: &Surface, view: &NshView, input: &InputState) {
    if view.state().events.contains(EventKind::SelectionChange) {
        let range = input.selection();
        if input.reported.replace(range) != range {
            send(surface, view, EventKind::SelectionChange, || {
                EventPayload::Map(vec![
                    ("start", PayloadValue::Number(range.0 as f64)),
                    ("end", PayloadValue::Number(range.1 as f64)),
                ])
            });
        }
    }
    report_caret(surface, view, input);
}

/// `onCaretMove` if the caret moved (with the selection, or as the text
/// scrolled or wrapped again) and JS listens.
fn report_caret(surface: &Surface, view: &NshView, input: &InputState) {
    // Only an input that edits shows a caret.
    if !input.focused.get() || !view.state().events.contains(EventKind::CaretMove) {
        return;
    }
    let caret: Bounds<Points> = caret_bounds(view, input);
    if input.reported_caret.replace(caret) != caret {
        send(surface, view, EventKind::CaretMove, || {
            EventPayload::caret(caret)
        });
    }
}

/// The caret in the input view's coordinates (`onCaretMove`'s `bounds`).
fn caret_bounds(view: &NshView, input: &InputState) -> Bounds<Points> {
    let Some((x, y, w, h)) = input.caret_rect() else {
        return Bounds::default();
    };
    let content = content_rect(view, input);
    Bounds {
        origin: Point::new(content.origin.x + Points(x), content.origin.y + Points(y)),
        size: Size::new(Points(w), Points(h)),
    }
}

/// Reports the composition if it started, changed or ended since last
/// reported (and JS listens).
fn report_composition(surface: &Surface, view: &NshView, input: &InputState) {
    let now = input.composed_text().or_else(|| {
        (input.rejected.get().is_some() && input.composing.get().is_some()).then(String::new)
    });
    if *input.composed.borrow() != now {
        input.composed.replace(now.clone());
        send(surface, view, EventKind::CompositionChange, || {
            EventPayload::Map(vec![
                ("composing", PayloadValue::Bool(now.is_some())),
                ("text", PayloadValue::Str(now.unwrap_or_default())),
            ])
        });
    }
}

/// Reports the committed text with a new edit count if it differs from what
/// the engine has, or if `typed` replaced a range of it with the same text in a field whose
/// app follows stamps: a plain field's app hears of its text only when it changes.
fn report_text(
    surface: &Surface,
    view: &NshView,
    input: &InputState,
    typed: Option<Typed>,
) -> bool {
    let text = input.committed_text();
    let units = |text: &str| text.encode_utf16().count() as u32;
    let had = units(&input.reported_text.borrow());
    let splice = typed.and_then(|typed| typed.splice(had, units(&text)));
    let stamp = input.shown_stamp.get();
    if (splice.is_none() || stamp == 0) && *input.reported_text.borrow() == text {
        return false;
    }
    let count = input.count.get() + 1;
    input.count.set(count);
    input.reported_text.replace(text.clone());
    // Always reported: the engine keeps the text for layout and for
    // dropping stale values, whether JS listens or not.
    surface.event(
        view.id(),
        EventKind::ChangeText,
        EventPayload::Text { text, count, stamp, splice },
    );
    true
}

/// Turns what RichEdit noted since the last time into the field's events:
/// a composition's end, a new composition's start, edits (the text, or what
/// is composed), the selection and the caret. Returns whether the text changed.
fn process(surface: &Surface, view: &NshView, input: &InputState) -> bool {
    let Some(notes) = input.with_editor(Editor::take_notes) else {
        return false;
    };
    if input.is_sensitive() {
        return sensitive::process(surface, view, input, &notes);
    }
    let started = notes
        .composition_start
        .map(|(start, end, len)| (start, len.saturating_sub(end)));
    if let Some((start, end)) = notes.inserted {
        let merged = match input.pending_inserted.get() {
            Some((s, e)) => (s.min(start), e.max(end)),
            None => (start, end),
        };
        input.pending_inserted.set(Some(merged));
    }
    let mut changed = false;
    if notes.composition_end {
        // The commit's `onChangeText`, then the composition's end; any
        // composition started since belongs to the next span, not the commit.
        input.composing.set(started);
        changed = report_text(surface, view, input, None);
        input.composing.set(None);
        report_composition(surface, view, input);
    }
    if started.is_some() {
        input.composing.set(started);
    }
    if (notes.changed || notes.typed.is_some() || started.is_some())
        && !input.programmatic.get()
    {
        if input.composing.get().is_some() {
            report_composition(surface, view, input);
        } else {
            // What the edit messages of this turn replaced, when nothing else changed in it.
            changed |= report_text(surface, view, input, notes.typed);
        }
    }
    if !input.is_composing() {
        if let Some(stamp) = input.rejected.take() {
            let result = nsh_core::InputWrite {
                stamp,
                shown: false,
            };
            surface.event(view.id(), EventKind::InputWrite, result.payload());
        }
        let pending = input.pending.borrow_mut().take();
        if let Some((text, count, stamp)) = pending {
            set_value(view, input, &text, count, stamp, None);
        }
        let target_lcid = locale_to_lcid(input.config.borrow().locale);
        // A scale change the composition held back is pushed now.
        let push = input.format_push_pending.replace(false);
        if input.pending_gdi.get().is_some()
            || input.font_generation.get() != crate::text::font_generation()
            || input.applied_lcid.get() != target_lcid
            || push
        {
            input.apply_formats();
        }
        if let Some(lcid) = target_lcid
            && let Some((start, end)) = input.pending_inserted.take()
        {
            // RichEdit stamps the active keyboard layout's LCID onto newly
            // typed/committed runs; retarget only the exact native edit span.
            input.with_editor(|e| e.set_range_lcid(start, end, lcid));
        } else {
            input.pending_inserted.set(None);
        }
    }
    input.record_retries.set(0);
    if notes.changed || notes.composition_end {
        input.with_editor(Editor::invalidate_empty);
        input.follow_limit();
    }
    input.keep_left();
    if (notes.changed || notes.selection || notes.composition_end)
        && input.multiline()
        && !input.is_composing()
    {
        // Modified for Kumochi: RichEdit follows the caret by whole lines, which passes the last
        // one's place at the bottom of a box that holds part of a line.
        input.with_editor(|e| input.settle_scroll(e, None));
    }
    if notes.changed || notes.selection {
        input.wake_caret();
        report_selection(surface, view, input);
    } else {
        report_caret(surface, view, input);
    }
    input.report_scroll();
    view.changed();
    // What this turn changed since it looked is the field's own doing.
    input.with_editor(Editor::forget_typed);
    changed
}

/// Replaces the selection with `text`, cut to what `maxLength` leaves room
/// for ([`InputState::fit`]); undo takes it back.
fn replace_selection(input: &InputState, text: &str) {
    replace_uncut(input, input.fit(text));
}

fn replace_uncut(input: &InputState, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    uncut(input, || {
        input.send(EM_REPLACESEL, 1, wide.as_ptr() as isize);
    });
}

/// Runs `insert`, an insertion of text [`InputState::fit`] cut already, with
/// RichEdit's limit lifted, so that its count of UTF-16 units does not cut
/// it again; then sets the limit for the text it made.
fn uncut(input: &InputState, insert: impl FnOnce()) {
    if input.config.borrow().max_length.is_none() {
        insert();
        return;
    }
    input.set_limit(i32::MAX as u32);
    insert();
    input.set_limit(input.limit());
}

/// The characters (Unicode scalar values) of UTF-16 `units`; an unpaired
/// surrogate counts as one.
fn char_count(units: &[u16]) -> usize {
    char::decode_utf16(units.iter().copied()).count()
}

/// Return submitted the input (`blur`: and unfocuses it).
fn submit(surface: &Rc<Surface>, view: &NshView, input: &InputState, blur: bool) {
    if input.group.get().is_some() {
        if blur || !input.submit_return(surface, view) {
            return;
        }
    } else if input.is_sensitive() {
        if blur {
            set_focus(surface, None);
        } else {
            input.announce(Some(false));
        }
    } else {
        key_press(surface, view, "Enter");
    }
    let text = input.text();
    let count = input.count.get();
    let stamp = input.shown_stamp.get();
    send(surface, view, EventKind::SubmitEditing, || {
        EventPayload::Text { text, count, stamp, splice: None }
    });
    if blur && !input.is_sensitive() {
        set_focus(surface, None);
    }
}

/// What a return with `modifiers` does in an input whose return does
/// `behavior`: `None` inserts a line break, `Some(blur)` submits (and
/// unfocuses). Shift+Return and Alt+Return break the line of a multiline
/// input that submits, as in desktop chat apps.
fn return_key(behavior: SubmitBehavior, multiline: bool, modifiers: Modifiers) -> Option<bool> {
    match behavior {
        _ if multiline && (modifiers.shift || modifiers.alt) => None,
        SubmitBehavior::Newline if multiline => None,
        SubmitBehavior::Submit => Some(false),
        SubmitBehavior::BlurAndSubmit | SubmitBehavior::Newline => Some(true),
    }
}

// --- Contracts -----------------------------------------------------------------

/// Sets up an input view.
pub(crate) fn create(surface: &Rc<Surface>, view: &NshView) {
    let input = InputState::new(surface, view);
    input.active.set(window_active(surface));
    view.state_mut().input = Some(input);
    // Nothing has the focus yet: typing must not open a composition.
    if focused(surface).is_none() {
        update_ime(surface);
    }
}

/// `Input`.
pub(crate) fn config(surface: &Rc<Surface>, view: &NshView, config: &InputConfig) {
    let Some(input) = input_of(view) else {
        return;
    };
    let (font_changed, editable_changed, secure_changed) = {
        let old = input.config.borrow();
        (
            old.style != config.style
                || old.multiline != config.multiline
                || old.locale != config.locale
                || input.font_generation.get() != crate::text::font_generation(),
            old.editable != config.editable || old.secure != config.secure,
            old.secure != config.secure || (config.sensitive && !input.is_sensitive()),
        )
    };
    if font_changed {
        input.format.borrow_mut().take();
        input.line_height.set(None);
    }
    if secure_changed {
        input.drawn.borrow_mut().take();
    }
    input.record_retries.set(0);
    input.placeholder.borrow_mut().take();
    *input.config.borrow_mut() = config.clone();
    if config.sensitive || input.is_sensitive() {
        input.become_sensitive(surface);
        let mut c = input.config.borrow_mut();
        c.sensitive = true;
        c.secure = true;
    }
    if input.scale.get() == 0.0 {
        input.scale.set(surface.scale());
    }
    input.apply_formats();
    if (editable_changed || input.is_sensitive()) && input.focused.get() {
        update_ime(surface);
    }
    let first = !input.configured.replace(true);
    if first && config.auto_focus {
        auto_focus(surface, view);
    } else if !config.auto_focus {
        cancel_requests(surface, |p| p.automatic && p.view.ptr_eq(view));
    }
    place(view, &input);
    // A built-in bar (newly) taking the indicator's place hears where the
    // text is now.
    input.reported_scroll.set(None);
    input.report_scroll();
    view.changed();
}

/// Focuses the field once it is on screen (the batch that made it may
/// insert it after configuring it).
fn try_auto_focus(surface: &Rc<Surface>, view: &NshView) -> bool {
    if sensitive::live_root(surface, view).is_none()
        || pending(surface, |v, automatic| {
            !automatic && sensitive::live_root(surface, v).is_some()
        })
        .is_some()
    {
        return false;
    }
    focus_selecting(surface, view);
    true
}

fn auto_focus(surface: &Rc<Surface>, view: &NshView) {
    if is_sensitive(view) {
        return defer_focus(surface, view, true);
    }
    if try_auto_focus(surface, view) {
        return;
    }
    defer_focus(surface, view, true);
    let target = view.downgrade();
    let mut frames = 0;
    surface.on_draw_frame(move |surface, _| {
        frames += 1;
        let Some(view) = pending(surface, |v, _| target.ptr_eq(v)) else {
            return false;
        };
        if is_sensitive(&view) || try_auto_focus(surface, &view) {
            return false;
        }
        if frames < 30 && view.state().input.is_some() {
            return true;
        }
        cancel_pending(surface, &view);
        false
    });
}

/// The content box in the view.
fn content_rect(view: &NshView, input: &InputState) -> Bounds<Points> {
    input.content.get().unwrap_or_else(|| {
        let f = view.state().frame;
        Bounds {
            origin: Point {
                x: Points(0.0),
                y: Points(0.0),
            },
            size: Size {
                width: f.size.width,
                height: f.size.height,
            },
        }
    })
}

/// Hosts the field at the content box.
fn place(view: &NshView, input: &Rc<InputState>) {
    let content = content_rect(view, input);
    if content.size.width.0 <= 0.0 || content.size.height.0 <= 0.0 {
        return;
    }
    input.follow(view);
    let item: Rc<dyn Hosted> = input.clone();
    view.set_native(&item, content);
}

/// `InputValue`: JS's text, unless the user typed since JS saw `count`.
/// While the IME composes, the value waits for the composition to end
/// (the newest one; whether it is stale is decided then). True when it
/// is dropped as stale now: a selection JS set with it is stale too.
/// The field reports `stamp` with its edits once it shows the text.
pub(crate) fn value(view: &NshView, text: &str, count: u32, stamp: u64) -> bool {
    let Some(input) = input_of(view) else {
        return false;
    };
    // A sensitive input is empty when mounted and takes text only through `sensitive::fill`.
    if input.is_sensitive() {
        return false;
    }
    if input.is_composing() {
        input.pending.replace(Some((text.to_owned(), count, stamp)));
        return false;
    }
    let stale = count < input.count.get();
    set_value(view, &input, text, count, stamp, None);
    stale
}

pub(crate) fn staged(
    surface: &Surface,
    view: &NshView,
    text: &str,
    count: u32,
    stamp: u64,
    stage: &nsh_core::InputStage,
) {
    let reject = || surface.event(view.id(), EventKind::InputWrite, stage.rejected(stamp));
    let Some(input) = input_of(view).filter(|input| !input.is_sensitive()) else {
        return reject();
    };
    if input.migration_blocked() {
        process(surface, view, &input);
    }
    if input.is_composing() {
        stage.cancel();
        input.rejected.set(Some(stamp));
        report_composition(surface, view, &input);
        return;
    }
    if count != input.count.get()
        || input.editor.borrow().is_none()
        || text.contains('\0')
        || !stage.claim()
    {
        return reject();
    }
    let previous = input.shown_stamp.get();
    set_value(view, &input, text, count, stamp, stage.join);
    if *input.reported_text.borrow() != text {
        input.shown_stamp.set(previous);
        stage.failed();
        return reject();
    }
    let result = nsh_core::InputWrite { stamp, shown: true };
    surface.event(view.id(), EventKind::InputWrite, result.payload());
}

/// Applies JS's `text` unless the user edited since JS saw `count`. The
/// caret goes to the end of the new text.
fn set_value(
    view: &NshView,
    input: &InputState,
    text: &str,
    count: u32,
    stamp: u64,
    join: Option<nsh_core::InputSplice>,
) {
    match ValueFate::of(count, input.count.get(), input.text() == text) {
        ValueFate::Shown => {
            // An edit the field hasn't reported is part of what the app now takes as shown.
            input.with_editor(Editor::forget_typed);
            input.reported_text.replace(text.to_owned());
            input.shown_stamp.set(stamp);
            return;
        }
        ValueFate::Stale => return,
        ValueFate::Apply => {}
    }
    if input.editor.borrow().is_none() {
        return;
    }
    input.record_retries.set(0);
    input.programmatic.set(true);
    // The app's value is never cut to `maxLength`, as on every platform.
    let selection = join.map(|edit| edit.selection(input.selection()));
    if selection.is_some() {
        input.send(EM_STOPGROUPTYPING, 0, 0);
        input.send(EM_SETSEL, 0, -1);
        replace_uncut(input, &text.replace('\n', "\r"));
        input.send(EM_STOPGROUPTYPING, 0, 0);
    } else {
        uncut(input, || {
            input.with_editor(|e| e.set_text(text));
        });
    }
    if !text.is_empty()
        && let Some(lcid) = input.applied_lcid.get()
    {
        let len = text.encode_utf16().count() as u32;
        input.with_editor(|e| e.set_range_lcid(0, len, lcid));
    }
    if let Some((start, end)) = selection {
        input.send(EM_SETSEL, start as usize, end as isize);
    } else {
        input.send(EM_SETSEL, usize::MAX >> 1, -1);
    }
    input.with_editor(Editor::forget_typed);
    input.programmatic.set(false);
    input.shown_stamp.set(stamp);
    input.reported_text.replace(input.text());
    if let Some(surface) = surface_of(view) {
        process(&surface, view, input);
    } else {
        input.with_editor(Editor::take_notes);
    }
    view.changed();
}

/// The view's animated values changed (a frame of a native animation):
/// the text takes an animated color.
pub(crate) fn animated(view: &NshView) {
    let (input, color) = {
        let s = view.state();
        let Some(input) = s.input.clone() else { return };
        (input, s.anim.color)
    };
    if input.anim_color.replace(color) != color {
        input.apply_formats();
        view.changed();
    }
}

/// `InputContent`: where the text goes inside the view.
pub(crate) fn content(view: &NshView, content: Bounds<Points>) {
    let Some(input) = input_of(view) else {
        return;
    };
    input.content.set(Some(content));
    place(view, &input);
    if input.focused.get()
        && let Some(surface) = surface_of(view)
    {
        report_caret(&surface, view, &input);
    }
}

/// An input accessory inserted into `parent`. There is no software
/// keyboard to show it over on the desktop, so it stays unmounted.
pub(crate) fn accessory(_surface: &Rc<Surface>, _parent: &NshView, child: &NshView) {
    log::debug!("input accessory {} is not shown on Windows", child.id());
}

/// The surface of an input view.
fn surface_of(view: &NshView) -> Option<Rc<Surface>> {
    let key = view.state().input.as_ref()?.surface;
    Surface::by_key(key)
}

/// `focus()`.
pub(crate) fn focus(view: &NshView) {
    if let Some(surface) = surface_of(view) {
        if is_sensitive(view) && !sensitive::live(&surface, view) {
            if input_of(view).is_some_and(|input| {
                input.editor.borrow().is_some()
                    && (input.awaiting_first_admission.get()
                        || sensitive::live_root(&surface, view).is_some())
            }) {
                defer_focus(&surface, view, false);
            }
            return;
        }
        focus_selecting(&surface, view);
    }
}

/// Focuses `view` without a press (`focus()`, `autoFocus`): with
/// `selectTextOnFocus`, its whole text selected as the focus arrives. A
/// press's own handling decides after it ([`pointer`]); Tab selects a
/// one-line field's text anyway ([`tab_to`]).
fn focus_selecting(surface: &Rc<Surface>, view: &NshView) {
    let arrives = focused(surface).as_ref() != Some(view);
    set_focus(surface, Some(view));
    if arrives
        && let Some(input) = input_of(view)
        && input.focused.get()
        && input.config.borrow().select_text_on_focus
    {
        input.send(EM_SETSEL, 0, -1);
        process(surface, view, &input);
    }
}

/// `blur()`.
pub(crate) fn blur(view: &NshView) {
    if let Some(surface) = surface_of(view) {
        cancel_pending(&surface, view);
        if focused(&surface).as_ref() == Some(view) {
            set_focus(&surface, None);
        }
    }
}

/// Blurs whatever field has the focus.
pub(crate) fn blur_all(surface: &Rc<Surface>) {
    clear_pending(surface);
    set_focus(surface, None);
}

/// Focuses `view`, reached with Tab: as in Windows' dialogs, a one-line
/// field's text is selected. One with several lines keeps its caret and
/// selection, so the next key doesn't replace a whole draft.
pub(crate) fn tab_to(view: &NshView) {
    let Some(surface) = surface_of(view) else {
        return;
    };
    if input_of(view).is_some_and(|i| i.multiline()) {
        focus_selecting(&surface, view);
        return;
    }
    set_focus(&surface, Some(view));
    if let Some(input) = input_of(view)
        && input.focused.get()
    {
        input.send(EM_SETSEL, 0, -1);
        process(&surface, view, &input);
    }
}

/// `setSelection` (UTF-16 offsets).
pub(crate) fn set_selection(view: &NshView, start: u32, end: u32) {
    let Some(input) = input_of(view) else {
        return;
    };
    let mut range = windows::Win32::UI::Controls::RichEdit::CHARRANGE {
        cpMin: start.min(i32::MAX as u32) as i32,
        cpMax: end.min(i32::MAX as u32) as i32,
    };
    input.send(EM_EXSETSEL, 0, &mut range as *mut _ as isize);
    if input.focused.get() {
        input.wake_caret();
    }
    if let Some(surface) = surface_of(view) {
        process(&surface, view, &input);
    }
    view.changed();
}

/// Characters typed (`WM_CHAR`, the script's `type`). Control characters
/// are keys ([`key`] handles Return, Backspace and Tab).
pub(crate) fn char_input(surface: &Rc<Surface>, text: &str) {
    let Some(view) = receiving(surface) else {
        return;
    };
    let Some(input) = input_of(&view) else {
        return;
    };
    // A sensitive field's text comes only from its own keys (`sensitive::turn`) and `fill`.
    if !input.config.borrow().editable || input.is_sensitive() {
        return;
    }
    let filtered;
    let text = if text.chars().any(char::is_control) {
        let mut clean = String::with_capacity(text.len());
        clean.extend(text.chars().filter(|c| !c.is_control()));
        filtered = nsh_core::sensitive::SensitiveText::new(clean);
        filtered.as_str()
    } else {
        text
    };
    if text.is_empty() {
        return;
    }
    input.follow(&view);
    let fit = input.fit(text);
    uncut(&input, || {
        for unit in fit.encode_utf16() {
            input.send(WM_CHAR, unit as usize, 1);
        }
    });
    if process(surface, &view, &input) && !input.is_sensitive() {
        key_press(surface, &view, key_of(fit));
    }
}

/// The window got (or lost) the keyboard focus: the focused field keeps
/// the focus (an app in the background keeps its field), without a caret.
pub(crate) fn window_focus(surface: &Rc<Surface>, focused_window: bool) {
    FOCUS.with(|f| f.borrow_mut().entry(surface.key()).or_default().inactive = !focused_window);
    if let Some(view) = receiving(surface)
        && let Some(input) = input_of(&view)
    {
        if !input.active.replace(focused_window) && focused_window {
            input.entered_focus();
        }
        input.dragging.set(false);
        input.select_on_up.set(false);
        input.caret_on.set(true);
        input.with_editor(|e| e.set_focus(focused_window));
        process(surface, &view, &input);
        view.changed();
    }
    if !focused_window {
        sensitive::window_left(surface);
    }
    if focused_window {
        update_ime(surface);
        crate::navigation::window_activated(surface);
    }
    blink::update();
}

/// `lparam` of a mouse message at the window's client pixel `(x, y)`.
fn mouse_lparam(x: i32, y: i32) -> isize {
    ((x as u16 as u32) | ((y as u16 as u32) << 16)) as i32 as isize
}

/// A pointer event on input `view` (its coordinates); true when handled.
pub(crate) fn pointer(surface: &Rc<Surface>, view: &NshView, event: &ItemPointer) -> bool {
    let Some(input) = input_of(view) else {
        return false;
    };
    if matches!(event.kind, PointerKind::Down) {
        let arrives = focused(surface).as_ref() != Some(view);
        // Focus scrolls RichEdit to its caret (the text's end after the
        // value was set); the press is hit against what shows, so the
        // field stays where it was until the press places the caret.
        let mut scroll = windows::Win32::Foundation::POINT::default();
        if arrives {
            input.send(EM_GETSCROLLPOS, 0, &mut scroll as *mut _ as isize);
        }
        set_focus(surface, Some(view));
        if arrives {
            input.send(EM_SETSCROLLPOS, 0, &mut scroll as *mut _ as isize);
        }
        // The press, sent to RichEdit after the focus arrived, places the
        // caret where it lands (or extends the selection, or starts a
        // drag): `selectTextOnFocus` waits for its release. A Shift or
        // double click selects for itself.
        input.select_on_up.set(
            arrives
                && input.focused.get()
                && input.config.borrow().select_text_on_focus
                && !event.modifiers.shift
                && event.clicks < 2,
        );
    }
    input.follow(view);
    let content = content_rect(view, &input);
    let (ox, oy) = input.origin.get();
    let s = input.scale.get().max(0.01);
    let x = ox + ((event.x - content.origin.x.0) * s).round() as i32;
    let y = oy + ((event.y - content.origin.y.0) * s).round() as i32;
    let mut keys = 0;
    if event.modifiers.shift {
        keys |= MK_SHIFT;
    }
    if event.modifiers.ctrl {
        keys |= MK_CONTROL;
    }
    let msg = match event.kind {
        PointerKind::Down => {
            if input.is_composing() {
                // What is composed is kept, where it was typed.
                notify_composition(surface, CPS_COMPLETE);
            }
            input.dragging.set(true);
            keys |= MK_LBUTTON;
            // RichEdit counts a third click itself (after a double one).
            if event.clicks == 2 {
                WM_LBUTTONDBLCLK
            } else {
                WM_LBUTTONDOWN
            }
        }
        PointerKind::Move => {
            if !input.dragging.get() {
                return false;
            }
            keys |= MK_LBUTTON;
            WM_MOUSEMOVE
        }
        PointerKind::Up | PointerKind::Cancel => {
            if !input.dragging.replace(false) {
                return false;
            }
            WM_LBUTTONUP
        }
        PointerKind::Leave => return false,
    };
    with_modifiers(event.modifiers, || {
        input.send(msg, keys, mouse_lparam(x, y));
    });
    if msg == WM_LBUTTONUP && input.select_on_up.take() {
        // A drag that selected a range keeps it.
        let (start, end) = input.selection();
        if start == end && matches!(event.kind, PointerKind::Up) {
            input.send(EM_SETSEL, 0, -1);
        }
    }
    process(surface, view, &input);
    true
}

/// A wheel over input `view`: scrolls the lines of a multiline field that
/// do not fit. True when it scrolled (an outer scroll view does not).
pub(crate) fn wheel(view: &NshView, dy: f32) -> bool {
    let Some(input) = input_of(view) else {
        return false;
    };
    if !input.multiline() {
        return false;
    }
    let Some((before, max)) = input.text_scroll() else {
        return false;
    };
    let s = input.scale.get().max(0.01);
    let to = (before as f32 + dy * s).round() as i32;
    // Up to the top; down to the last line, never further than it is.
    let y = if dy > 0.0 {
        to.min(max).max(before)
    } else {
        to.max(0)
    };
    if y == before {
        return false;
    }
    let mut at = windows::Win32::Foundation::POINT { x: 0, y };
    input.send(EM_SETSCROLLPOS, 0, &mut at as *mut _ as isize);
    input.with_editor(Editor::mark_visual_dirty);
    view.changed();
    input.report_scroll();
    if input.focused.get()
        && let Some(surface) = surface_of(view)
    {
        report_caret(&surface, view, &input);
    }
    true
}

/// Whether `view` is a multiline input, which scrolls its own text under
/// a vertical wheel ([`can_wheel`]).
pub(crate) fn scrolls_text(view: &NshView) -> bool {
    input_of(view).is_some_and(|i| i.multiline())
}

/// Whether multiline input `view` has lines left to scroll towards `dy`
/// (down when positive): a wheel over it scrolls its text before the
/// scroll views around it, as a textarea does in browsers and on macOS.
pub(crate) fn can_wheel(view: &NshView, dy: f32) -> bool {
    let Some(input) = input_of(view) else {
        return false;
    };
    if dy == 0.0 || !input.multiline() {
        return false;
    }
    input
        .text_scroll()
        .is_some_and(|(at, max)| if dy > 0.0 { at < max } else { at > 0 })
}

/// `Command::ScrollTo` for a multiline input: scrolls its text to `y`,
/// clamped to the lines that do not fit (a built-in bar's drags).
pub(crate) fn scroll_to(view: &NshView, y: Points) {
    let Some(input) = input_of(view) else {
        return;
    };
    if !input.multiline() {
        return;
    }
    let s = input.scale.get().max(0.01);
    let mut at = windows::Win32::Foundation::POINT {
        x: 0,
        y: (y.0 * s).round().max(0.0) as i32,
    };
    input.send(EM_SETSCROLLPOS, 0, &mut at as *mut _ as isize);
    input.with_editor(Editor::mark_visual_dirty);
    view.changed();
    input.report_scroll();
    if input.focused.get()
        && let Some(surface) = surface_of(view)
    {
        report_caret(&surface, view, &input);
    }
}

/// Opens the edit menu of input `view` (`Command::OpenEditMenu`: a
/// component drawing its own selection, `RichEditor`'s) at the origin of
/// `bounds` (in the root view), offering `actions` with Windows' own
/// labels. Paste is the input's own paste (`onPaste`, as Ctrl+V's); the
/// others are reported as [`EventKind::EditAction`].
pub(crate) fn open_edit_menu(
    surface: &Rc<Surface>,
    view: &NshView,
    bounds: nsh_core::Bounds<Points>,
    actions: &[nsh_core::EditAction],
) {
    use nsh_core::{EditAction as A, desktop::MenuRole, element::PropEnum};

    use crate::chrome::{Action, LocalItem};
    crate::chrome::close_edit_menu(surface);
    let Some(input) = input_of(view) else {
        return;
    };
    let _root = if input.is_sensitive() {
        let Some(root) =
            crate::app_window::enter(surface, crate::app_window::window_of(surface, view))
        else {
            return;
        };
        Some(root)
    } else {
        None
    };
    let Some(field) = sensitive::EditTarget::capture(surface, &input) else {
        return;
    };
    let items: Vec<LocalItem> = [A::Cut, A::Copy, A::Paste, A::SelectAll]
        .into_iter()
        .filter(|a| actions.contains(a))
        .map(|a| {
            let role = match a {
                A::Cut => MenuRole::Cut,
                A::Copy => MenuRole::Copy,
                A::Paste => MenuRole::Paste,
                _ => MenuRole::SelectAll,
            };
            let target = view.downgrade();
            let action: Action = Rc::new(move |s: &Rc<Surface>| {
                let Some(target) = target.upgrade() else {
                    return;
                };
                if a == A::Paste {
                    if let Some(input) = input_of(&target) {
                        paste(s, &target, &input);
                    }
                    return;
                }
                s.event(
                    target.state().id,
                    EventKind::EditAction,
                    EventPayload::Map(vec![("action", PayloadValue::Str(a.js_name().into()))]),
                );
            });
            LocalItem::Item {
                role: Some(role),
                label: String::new(),
                enabled: true,
                action,
            }
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let at = (bounds.origin.x.0, bounds.origin.y.0);
    let at = if input.is_sensitive() {
        at
    } else {
        crate::keyboard::in_main_window(surface, view, at)
    };
    crate::chrome::popup_edit_menu(surface, items, at, field);
}

/// A right click on field `view`, or the Menu key or Shift+F10 in it: it
/// takes the focus (keeping its selection) and shows Windows' edit menu,
/// each item RichEdit's own command, at `at` (in the window's points) or
/// at the pointer.
pub(crate) fn context_menu(surface: &Rc<Surface>, view: &NshView, at: Option<(f32, f32)>) {
    use nsh_core::desktop::MenuRole;

    use crate::chrome::{Action, LocalItem};
    let Some(input) = input_of(view) else {
        return;
    };
    if focused(surface).as_ref() != Some(view) {
        set_focus(surface, Some(view));
    }
    let Some(field) = sensitive::EditTarget::capture(surface, &input) else {
        return;
    };
    let (editable, secure) = {
        let c = input.config.borrow();
        (c.editable, c.secure)
    };
    let sensitive = input.is_sensitive();
    let (start, end) = input.selection();
    let len = input.with_editor(Editor::text_len).flatten().unwrap_or(0) as u32;
    let selected = start != end;
    let can_undo = input.send(EM_CANUNDO, 0, 0).0.0 != 0;
    let target = view.downgrade();
    let command = move |msg: u32, wparam: usize, lparam: isize| -> Action {
        let view = target.clone();
        Rc::new(move |s: &Rc<Surface>| {
            if let Some(view) = view.upgrade()
                && let Some(input) = input_of(&view)
            {
                if input.is_sensitive() && matches!(msg, WM_CUT | WM_COPY) {
                    return;
                }
                input.send(msg, wparam, lparam);
                process(s, &view, &input);
            }
        })
    };
    let paste_action: Action = {
        let view = view.downgrade();
        Rc::new(move |s: &Rc<Surface>| {
            if let Some(view) = view.upgrade()
                && let Some(input) = input_of(&view)
            {
                paste(s, &view, &input);
            }
        })
    };
    let delete = surface.chrome.labels.borrow().delete.clone();
    let item =
        |role: Option<MenuRole>, label: &str, enabled: bool, action: Action| LocalItem::Item {
            role,
            label: label.to_owned(),
            enabled,
            action,
        };
    crate::chrome::popup_actions_at(
        surface,
        vec![
            item(
                Some(MenuRole::Undo),
                "",
                editable && can_undo,
                command(EM_UNDO, 0, 0),
            ),
            LocalItem::Separator,
            item(
                Some(MenuRole::Cut),
                "",
                editable && selected && !secure && !sensitive,
                command(WM_CUT, 0, 0),
            ),
            item(
                Some(MenuRole::Copy),
                "",
                selected && !secure && !sensitive,
                command(WM_COPY, 0, 0),
            ),
            item(
                Some(MenuRole::Paste),
                "",
                editable
                    && paste_available(&input, || {
                        crate::system::clipboard_has_text()
                            || (view.state().events.contains(EventKind::Paste)
                                && crate::system::clipboard_has_image())
                    }),
                paste_action,
            ),
            item(
                None,
                delete.as_deref().unwrap_or("Delete"),
                editable && selected,
                command(WM_CLEAR, 0, 0),
            ),
            LocalItem::Separator,
            item(
                Some(MenuRole::SelectAll),
                "",
                len > 0 && !(start == 0 && end >= len),
                command(EM_SETSEL, 0, -1),
            ),
        ],
        at,
        // At a corner of the field (the keyboard's menu): a right-to-left
        // layout's is its bottom-end one, which the menu opens leftwards from.
        at.is_some() && surface.mounter.try_borrow().is_ok_and(|m| m.rtl),
        field,
    );
}

/// Runs `f` with the keyboard state's Shift, Ctrl and Alt as `modifiers`
/// say (RichEdit reads them with `GetKeyState`): keys and clicks that do
/// not come from the keyboard (the test agent's, a menu's) carry theirs.
fn with_modifiers<R>(modifiers: Modifiers, f: impl FnOnce() -> R) -> R {
    let mut state = [0u8; 256];
    // SAFETY: a 256-byte buffer, as the call requires.
    if unsafe { GetKeyboardState(&mut state) }.is_err() {
        return f();
    }
    let held = |vk: u16| state[vk as usize] & 0x80 != 0;
    let wanted = [
        (VK_SHIFT.0, modifiers.shift),
        (VK_CONTROL.0, modifiers.ctrl),
        (VK_MENU.0, modifiers.alt),
    ];
    if wanted.iter().all(|&(vk, on)| held(vk) == on) {
        return f();
    }
    let mut changed = state;
    for (vk, on) in wanted {
        if on {
            changed[vk as usize] |= 0x80;
        } else {
            changed[vk as usize] &= !0x80;
        }
    }
    // SAFETY: the thread's keyboard state, restored after the call.
    unsafe {
        let _ = SetKeyboardState(&changed);
        let r = f();
        let _ = SetKeyboardState(&state);
        r
    }
}

/// Sends RichEdit key `vk` as the keyboard would (down, then up).
fn send_key(input: &InputState, vk: u16, modifiers: Modifiers) {
    // SAFETY: a plain query.
    let scan = unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC) };
    let extended = [
        VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_INSERT, VK_DELETE,
    ]
    .iter()
    .any(|k| k.0 == vk);
    let lparam = 1 | ((scan as isize) << 16) | if extended { 1 << 24 } else { 0 };
    with_modifiers(modifiers, || {
        input.send(WM_KEYDOWN, vk as usize, lparam);
        input.send(WM_KEYUP, vk as usize, lparam | (3 << 30));
    });
}

/// True when a Copy key (Ctrl+C, Ctrl+Insert) is for a selection outside the
/// field: it selects nothing itself, and a text or a selectable view of the
/// surface selects something.
fn copy_is_elsewhere(surface: &Surface, input: &InputState) -> bool {
    let (start, end) = input.selection();
    start == end
        && (crate::text::has_selection(surface) || crate::selectable_view::has_selection(surface))
}

pub(crate) fn paste_key(event: &KeyEvent) -> bool {
    let m = event.modifiers;
    (event.vk == 0x56 && m.ctrl && !m.alt) || (event.vk == VK_INSERT.0 && m.shift && !m.ctrl)
}

pub(crate) fn before_shortcuts(event: &KeyEvent) -> bool {
    let m = event.modifiers;
    event.down
        && !event.sys
        && !m.alt
        && !m.meta
        && ((event.vk == VK_RETURN.0 && !m.ctrl && !m.shift)
            || (event.vk == 0x56 && m.ctrl && !m.shift)
            || (event.vk == VK_INSERT.0 && m.shift && !m.ctrl))
}

/// A key for the focused field; true when handled.
pub(crate) fn key(surface: &Rc<Surface>, event: &KeyEvent, origin: KeyOrigin) -> bool {
    if !event.down {
        return false;
    }
    let Some(view) = receiving(surface) else {
        return false;
    };
    let Some(input) = input_of(&view) else {
        return false;
    };
    let m = event.modifiers;
    let (editable, multiline) = {
        let c = input.config.borrow();
        (c.editable, c.multiline)
    };
    let vk = event.vk;
    input.follow(&view);
    let paste_key = paste_key(event);
    if input.is_sensitive() && (vk == VK_RETURN.0 || paste_key) {
        crate::input::hold_edit_key(surface, event);
        if (paste_key && input.group.get().is_some() && origin != KeyOrigin::Native)
            || event.repeat
            || input.paste_pending()
            || input.is_composing()
            || sensitive::EditTarget::capture(surface, &input).is_none()
        {
            return true;
        }
    }
    // A sensitive input never copies or cuts, hidden or shown.
    let copies =
        (m.ctrl && !m.alt && (vk == 0x43 || vk == 0x58 || (vk == VK_INSERT.0 && !m.shift)))
            || (m.shift && !m.ctrl && vk == VK_DELETE.0);
    if copies && input.is_sensitive() {
        return true;
    }
    // Keys RichEdit takes as they are.
    let forward = |input: &InputState| {
        send_key(input, vk, m);
        process(surface, &view, input);
        true
    };
    match vk {
        // Alt+Left goes back, from a field too (`navigation::key_pressed`).
        _ if (vk == VK_LEFT.0 || vk == VK_RIGHT.0) && !m.alt => forward(&input),
        _ if (vk == VK_HOME.0 || vk == VK_END.0) && !m.alt => forward(&input),
        _ if multiline
            && !m.alt
            && (vk == VK_UP.0 || vk == VK_DOWN.0 || vk == VK_PRIOR.0 || vk == VK_NEXT.0) =>
        {
            forward(&input)
        }
        _ if vk == VK_BACK.0 || vk == VK_DELETE.0 => {
            if !editable {
                return true;
            }
            let empty = input.with_editor(Editor::is_empty).unwrap_or(true);
            send_key(&input, vk, m);
            // Backspace in an empty field deletes nothing but is still a
            // key press; Shift+Delete cuts, which is no key press.
            let changed = process(surface, &view, &input);
            let cut = vk == VK_DELETE.0 && m.shift && !m.ctrl;
            if (changed || empty) && !cut {
                key_press(surface, &view, "Backspace");
            }
            true
        }
        _ if vk == VK_RETURN.0 => {
            if input.is_composing() {
                // The IME takes the return that commits a composition (it
                // comes as `VK_PROCESSKEY`); one that comes anyway only
                // commits it.
                notify_composition(surface, CPS_COMPLETE);
                return true;
            }
            let behavior = input.config.borrow().submit();
            match return_key(behavior, multiline, m) {
                None => {
                    if editable {
                        replace_selection(&input, "\r");
                        if process(surface, &view, &input) {
                            key_press(surface, &view, "Enter");
                        }
                    }
                }
                Some(_) if input.is_sensitive() && !before_shortcuts(event) => {}
                // A held return submits once, and never a field the focus moved to under it
                // (Modified for Kumochi).
                Some(_) if event.repeat => {}
                Some(blur) => submit(surface, &view, &input, blur),
            }
            true
        }
        // Reported as on macOS and Linux; navigation then takes the focus
        // from the field (`navigation::key_pressed`).
        _ if vk == VK_ESCAPE.0 => {
            if input.is_composing() {
                notify_composition(surface, CPS_CANCEL);
                return true;
            }
            if m == Modifiers::default() && !event.repeat {
                key_press(surface, &view, "Escape");
                if input.is_sensitive() {
                    input.empty();
                    // A failed clear discards the editor. The original field still owns this blur.
                    move_focus(surface, Some(view), None);
                    return true;
                }
            }
            false
        }
        _ if paste_key => {
            if editable {
                paste(surface, &view, &input);
            }
            true
        }
        _ if m.ctrl && !m.alt => match vk {
            // A copy with nothing selected in the field is for the selection
            // of the text around it, which goes on to `text::key` and
            // `selectable_view::key`: a chat's composer keeps the focus
            // while the messages above it are selected. What the field
            // selects itself still copies first.
            0x43 if copy_is_elsewhere(surface, &input) => false,
            _ if vk == VK_INSERT.0 && !m.shift && copy_is_elsewhere(surface, &input) => false,
            // Select all, copy, cut, undo: RichEdit's (a password copies
            // and cuts nothing).
            0x41 | 0x43 | 0x58 => forward(&input),
            _ if vk == VK_INSERT.0 && !m.shift => forward(&input),
            0x5A if !m.shift => {
                if editable {
                    input.send(EM_UNDO, 0, 0);
                    process(surface, &view, &input);
                }
                true
            }
            0x59 | 0x5A => {
                if editable && input.send(EM_CANREDO, 0, 0).0.0 != 0 {
                    input.send(EM_REDO, 0, 0);
                    process(surface, &view, &input);
                }
                true
            }
            _ => false,
        },
        _ => false,
    }
}

/// A paste (Ctrl+V, Shift+Insert, the menu): reports what the clipboard
/// holds (`onPaste`) if the app listens, then inserts its text as
/// `pasteBehavior` says. The clipboard is read only here, on the user's
/// paste.
fn paste(surface: &Surface, view: &NshView, input: &InputState) {
    if input.group.get().is_some() {
        if view.state().events.contains(EventKind::PasteRequest) && input.capture_paste(surface) {
            send(surface, view, EventKind::PasteRequest, || {
                EventPayload::None
            });
        }
        return;
    }
    paste_content(surface, view, input, || clipboard_paste(view));
}

fn clipboard_paste(view: &NshView) -> nsh_core::PasteEvent {
    let text = crate::system::clipboard_text();
    let mut paste = nsh_core::PasteEvent::new(text.unwrap_or_default());
    if view.state().events.contains(EventKind::Paste) {
        paste.html = crate::system::clipboard_html().unwrap_or_default();
        if let Some(image) = crate::system::clipboard_image() {
            paste.files.push(nsh_core::PastedFile::image(image));
        }
        paste.uris = crate::system::clipboard_files();
    }
    paste
}

fn requests_paste(input: &InputState) -> bool {
    input.is_sensitive() || input.config.borrow().paste_behavior == nsh_core::PasteBehavior::Request
}

fn paste_available(input: &InputState, probe: impl FnOnce() -> bool) -> bool {
    requests_paste(input) || probe()
}

/// Pastes `paste` into `view` as the user's paste of it does: reports it
/// (`onPaste`) if the app listens, then inserts its text as
/// `pasteBehavior` says.
fn paste_content(
    surface: &Surface,
    view: &NshView,
    input: &InputState,
    read: impl FnOnce() -> nsh_core::PasteEvent,
) {
    if input.group.get().is_some() {
        return;
    }
    if requests_paste(input) {
        return send(surface, view, EventKind::PasteRequest, || {
            EventPayload::None
        });
    }
    let paste = read();
    let text = paste.text.clone();
    if view.state().events.contains(EventKind::Paste) {
        surface.event(
            view.id(),
            EventKind::Paste,
            EventPayload::Paste(Box::new(paste)),
        );
    }
    if input.config.borrow().paste_behavior != nsh_core::PasteBehavior::Insert {
        return;
    }
    let text = pasted(&text, input.multiline());
    if !text.is_empty() {
        replace_selection(input, &text.replace('\n', "\r"));
        process(surface, view, input);
    }
}

/// The test agent's paste of `content` into the focused input, without
/// the system's clipboard.
#[cfg(feature = "dev")]
pub(crate) fn paste_focused(
    surface: &Surface,
    content: nsh_core::PasteEvent,
) -> Result<(), String> {
    let view = receiving(surface).ok_or("no focused input to paste into")?;
    let input = input_of(&view).ok_or("the focused view is no input")?;
    if !input.config.borrow().editable {
        return Err("the focused input is read-only".into());
    }
    paste_content(surface, &view, &input, || content);
    Ok(())
}

/// Re-evaluates whether the caret blink timer should run (called when a
/// surface hides, minimizes, or returns on screen).
pub(crate) fn update_blink() {
    blink::update();
}

// --- The caret's blinking ----------------------------------------------------

/// The caret blinks on one thread timer for all surfaces (a `TIMERPROC`,
/// so no window procedure is involved), running only while some field
/// has the focus of an active window.
mod blink {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// The timer's id (0: none).
        static TIMER: Cell<usize> = const { Cell::new(0) };
    }

    /// The system's blink time, `None` when the caret does not blink.
    fn period() -> Option<u32> {
        // SAFETY: a plain query.
        let ms = unsafe { GetCaretBlinkTime() };
        (ms != 0 && ms != u32::MAX).then_some(ms)
    }

    /// The fields whose caret shows now.
    fn carets() -> Vec<NshView> {
        FOCUS.with(|f| {
            f.borrow()
                .iter()
                .filter(|(key, f)| {
                    !f.inactive && Surface::by_key(**key).is_some_and(|s| s.composing())
                })
                .filter_map(|(_, f)| f.view.clone())
                .collect()
        })
    }

    /// Starts or stops the timer as fields gain and lose the focus.
    pub(super) fn update() {
        let wanted = !carets().is_empty();
        let timer = TIMER.with(Cell::get);
        if wanted && timer == 0 {
            restart();
        } else if !wanted && timer != 0 {
            // SAFETY: a thread timer made by `restart`.
            let _ = unsafe { KillTimer(None, timer) };
            TIMER.with(|t| t.set(0));
        }
    }

    /// Starts the timer over, so a caret just shown stays for a period.
    pub(super) fn restart() {
        let Some(ms) = period() else { return };
        if carets().is_empty() {
            return;
        }
        let timer = TIMER.with(Cell::get);
        // SAFETY: a thread timer: an existing id is replaced (restarted),
        // 0 makes a new one; `tick` lives for the program.
        let id = unsafe { SetTimer(None, timer, ms, Some(tick)) };
        TIMER.with(|t| t.set(if id != 0 { id } else { timer }));
    }

    unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
        let views = carets();
        if views.is_empty() {
            update();
            return;
        }
        for view in views {
            toggle_caret_phase(&view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indicator_thumb_follows_the_text_scroll() {
        // All the text fits: no thumb.
        assert_eq!(indicator_thumb((100.0, 50.0), 0, 50, 0, 50, 1.0), None);
        // 4 pages of text at 175%: a quarter of the track, at the top, then at the bottom.
        let s = 1.75;
        let page = (50.0 * s) as i32;
        let max = page * 4;
        let (x, y, _, h) = indicator_thumb((100.0, 50.0), 0, max, 0, page, s).unwrap();
        assert!(x > 90.0 && (y - 2.0).abs() < 0.01 && (h - 20.0).abs() < 0.5);
        let (_, y, _, h) = indicator_thumb((100.0, 50.0), 0, max, max - page, page, s).unwrap();
        assert!((y + h - 48.0).abs() < 0.01);
    }

    /// A scale change reaches text that already carries an explicit format:
    /// the field's format is pushed onto it, not only made the default
    /// (#1760, #1764).
    #[test]
    fn a_scale_change_reaches_explicitly_formatted_text() {
        use windows::Win32::UI::Controls::RichEdit::{
            CHARFORMAT2W, EM_GETCHARFORMAT, EM_GETPARAFORMAT, SCF_SELECTION,
        };

        let surface = Surface::new(Default::default());
        let (view, input, cfg) = make_input_with_family(&surface, 5002, "Segoe UI", "ab");
        config(&surface, &view, &cfg);
        // An explicit format on the text, as an edit, a paste or an undo can
        // leave it.
        let mut cf = CHARFORMAT2W::default();
        cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
        cf.Base.dwMask = CFM_SIZE;
        cf.Base.yHeight = 900;
        let mut pf = PARAFORMAT2::default();
        pf.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
        pf.Base.dwMask = PFM_LINESPACING;
        pf.bLineSpacingRule = 4;
        pf.dyLineSpacing = 900;
        editor(&input).send(EM_SETSEL, 0, -1);
        editor(&input).send(
            EM_SETCHARFORMAT,
            SCF_SELECTION as usize,
            &cf as *const _ as isize,
        );
        editor(&input).send(EM_SETPARAFORMAT, 0, &pf as *const _ as isize);
        // The window changes scale and the field follows it: the real path.
        for (pixels, scale) in [((510, 150), 1.5), ((340, 100), 1.0)] {
            surface.resized(pixels, scale);
            input.follow(&view);
            let (height, line) = {
                let e = editor(&input);
                let p = e.props();
                (p.char_format.Base.yHeight, p.para_format.dyLineSpacing)
            };
            let mut got_cf = CHARFORMAT2W::default();
            got_cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
            editor(&input).send(
                EM_GETCHARFORMAT,
                SCF_SELECTION as usize,
                &mut got_cf as *mut _ as isize,
            );
            let mut got_pf = PARAFORMAT2::default();
            got_pf.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
            editor(&input).send(EM_GETPARAFORMAT, 0, &mut got_pf as *mut _ as isize);
            assert_eq!(got_cf.Base.yHeight, height, "text height at {scale}x");
            assert_eq!(got_pf.dyLineSpacing, line, "line spacing at {scale}x");
            assert_ne!(
                got_pf.dyLineSpacing, 900,
                "the explicit format is gone at {scale}x"
            );
        }
    }

    #[test]
    fn a_draft_returns_to_one_line_after_text_size_shrinks_at_fixed_dpi() {
        let surface = Surface::new(Default::default());
        let (view, input) = multiline(&surface, 20.0, (460.0, 20.0));
        let text_size = |scale: f32| {
            let mut cfg = input.config.borrow().clone();
            cfg.style.font_size = Points(14.0 * scale);
            cfg.style.line_height = Points(20.0 * scale);
            config(&surface, &view, &cfg);
            resize(&view, (460.0, cfg.style.line_height.0));
        };
        let press = |vk, modifiers| {
            send_key(&input, vk, modifiers);
            process(&surface, &view, &input);
        };
        let words = "selected words and unselected words";
        let retype = || {
            let ctrl = Modifiers {
                ctrl: true,
                ..Default::default()
            };
            press(0x41, ctrl);
            press(VK_DELETE.0, Modifiers::default());
            assert_eq!(input.text(), "");
            for c in words.chars() {
                char_input(&surface, &c.to_string());
            }
            press(VK_HOME.0, Modifiers::default());
            let shift = Modifiers {
                shift: true,
                ..Default::default()
            };
            for _ in 0..14 {
                press(VK_RIGHT.0, shift);
            }
            assert_eq!(input.text(), words);
            assert_eq!(input.selection(), (0, 14));
            assert_eq!(line_count(&input), 1);
        };
        text_size(1.0);
        focus(&view);
        retype();
        let top = || editor(&input).position(0).y - input.client().top;
        let before = top();
        assert_eq!(input.text_scroll(), Some((0, 0)));
        for edit in [true, false] {
            text_size(1.5);
            if edit {
                char_input(&surface, "x");
                assert_eq!(input.text(), "x and unselected words");
                retype();
            }
            text_size(1.0);
            assert_eq!(line_count(&input), 1);
            assert_eq!(input.text_scroll(), Some((0, 0)), "retyped: {edit}");
            assert_eq!(top(), before, "retyped: {edit}");
            assert_eq!(input.selection(), (0, 14));
            assert_eq!(input.text(), words);
        }
        destroyed(&surface);
    }

    fn typed_draft(surface: &Rc<Surface>, words: &str) -> (NshView, Rc<InputState>) {
        let (view, input) = multiline(surface, 20.0, (460.0, 120.0));
        let mut cfg = input.config.borrow().clone();
        cfg.locale = Some(nsh_core::platform::Locale::EN_US);
        cfg.style.font_size = Points(14.0);
        cfg.style.color = Color(0xf5f3_ffff);
        cfg.selection_color = Some(Color(0x6659_e9ff));
        config(surface, &view, &cfg);
        focus(&view);
        for c in words.chars() {
            char_input(surface, &c.to_string());
        }
        assert_eq!(input.text(), words);
        (view, input)
    }

    fn selected_format(input: &InputState) -> windows::Win32::UI::Controls::RichEdit::CHARFORMAT2W {
        use windows::Win32::UI::Controls::RichEdit::{
            CHARFORMAT2W, EM_GETCHARFORMAT, SCF_SELECTION,
        };
        let mut cf = CHARFORMAT2W::default();
        cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
        input.send(
            EM_GETCHARFORMAT,
            SCF_SELECTION as usize,
            &mut cf as *mut _ as isize,
        );
        cf
    }

    #[test]
    fn a_draft_emptied_before_a_window_switch_types_in_the_new_color() {
        let surface = Surface::new(Default::default());
        let (view, input) = typed_draft(&surface, "abc");
        for _ in 0..3 {
            send_key(&input, VK_BACK.0, Modifiers::default());
            process(&surface, &view, &input);
        }
        assert_eq!(input.text(), "");
        window_focus(&surface, false);
        let mut cfg = input.config.borrow().clone();
        cfg.style.color = Color(0x1b1a_2bff);
        cfg.selection_color = Some(Color(0x8174_edff));
        config(&surface, &view, &cfg);
        window_focus(&surface, true);
        char_input(&surface, "m");
        assert_eq!(input.text(), "m");
        input.send(EM_SETSEL, 0, 1);
        let ink = selected_format(&input).Base.crTextColor;
        assert_eq!(ink, colorref(cfg.style.color));
        destroyed(&surface);
    }

    #[test]
    fn a_draft_changes_ink_from_dusk_to_day() {
        let surface = Surface::new(Default::default());
        let (view, input) = typed_draft(&surface, "words");
        let ink = |at| {
            input.send(EM_SETSEL, at, at as isize + 1);
            selected_format(&input).Base.crTextColor
        };
        assert_eq!(ink(0), colorref(Color(0xf5f3_ffff)));
        input.send(EM_SETSEL, 5, 5);
        let mut cfg = input.config.borrow().clone();
        cfg.style.color = Color(0x1b1a_2bff);
        cfg.selection_color = Some(Color(0x8174_edff));
        config(&surface, &view, &cfg);
        assert_eq!(input.text(), "words");
        assert_eq!(ink(3), colorref(cfg.style.color));
        destroyed(&surface);
    }

    #[test]
    fn a_draft_keeps_the_typing_position_in_view_when_text_grows() {
        check_growing_draft(false);
        check_growing_draft(true);
    }

    #[test]
    fn a_draft_keeps_its_caret_and_selection_when_tab_returns_to_it() {
        let surface = Surface::new(Default::default());
        let (draft, input) = typed_draft(&surface, "words to keep");
        let name = NshView::new(6, nsh_core::ViewKind::Input);
        name.state_mut().frame.origin = Point::new(Points(20.0), Points(200.0));
        name.insert_before(&surface.root, None);
        create(&surface, &name);
        config(&surface, &name, &InputConfig::default());
        resize(&name, (460.0, 20.0));
        value(&name, "Kumo", 1, 0);
        let line = input_of(&name).expect("the one-line field");
        let tab = |shift| {
            let event = KeyEvent {
                vk: 0x09,
                down: true,
                repeat: false,
                modifiers: Modifiers {
                    shift,
                    ..Default::default()
                },
                scan: 0,
                extended: false,
                sys: false,
                translated: false,
                time: None,
            };
            assert!(crate::input::tab(&surface, &event));
        };
        for (start, end) in [(0, 5), (5, 5)] {
            for shift in [false, true] {
                set_selection(&draft, start, end);
                set_selection(&name, 4, 4);
                tab(shift);
                assert_eq!(focused(&surface).as_ref(), Some(&name));
                assert_eq!(line.selection(), (0, 4), "one line, shift {shift}");
                tab(shift);
                assert_eq!(focused(&surface).as_ref(), Some(&draft));
                assert_eq!(input.selection(), (start, end), "the draft, shift {shift}");
            }
        }
        char_input(&surface, "!");
        assert_eq!(input.text(), "words! to keep");
        destroyed(&surface);
    }

    fn check_growing_draft(inactive: bool) {
        let surface = Surface::new(Default::default());
        let words = "a line of words that wraps in the draft ".repeat(20);
        let (view, input) = typed_draft(&surface, &words);
        let end = words.len() as u32;
        let visible = || {
            assert!(line_count(&input) > 6);
            assert_eq!(input.selection(), (end, end));
            let client = input.client();
            let y = editor(&input).position(end).y;
            let scroll = scrolled(&input);
            assert!(scroll > 0);
            assert!(
                (client.top..client.bottom).contains(&y),
                "caret at {y}, client {client:?}, scrolled {scroll}, active {}",
                input.active.get()
            );
        };
        visible();
        if inactive {
            window_focus(&surface, false);
            assert!(!input.active.get());
            visible();
        }
        let mut cfg = input.config.borrow().clone();
        cfg.style.font_size = Points(21.0);
        cfg.style.line_height = Points(30.0);
        config(&surface, &view, &cfg);
        resize(&view, (460.0, 120.0));
        visible();
        if inactive {
            window_focus(&surface, true);
            assert!(input.active.get());
            visible();
        }
        assert_eq!(input.text(), words);
        scroll_to(&view, Points(0.0));
        assert_eq!(scrolled(&input), 0);
        assert!(editor(&input).position(end).y >= input.client().bottom);
        cfg.style.font_size = Points(14.0);
        cfg.style.line_height = Points(20.0);
        config(&surface, &view, &cfg);
        assert_eq!(scrolled(&input), 0);
        assert_eq!(input.selection(), (end, end));
        destroyed(&surface);
    }

    /// Gives the field a text size, then the height its layout takes there.
    fn text_size(surface: &Rc<Surface>, view: &NshView, scale: f32, height: f32) {
        let mut cfg = input_of(view).expect("the draft").config.borrow().clone();
        cfg.style.font_size = Points(14.0 * scale);
        cfg.style.line_height = Points(20.0 * scale);
        config(surface, view, &cfg);
        resize(view, (460.0, height));
    }

    /// The pixels left blank under the draft's last line.
    fn blank_below(input: &InputState, scale: f32) -> i32 {
        let last = editor(input).position(input.units().len() as u32).y;
        input.client().bottom - (last + (20.0 * scale) as i32)
    }

    fn check_filled_box(from: (f32, f32), to: (f32, f32)) {
        let surface = Surface::new(Default::default());
        let words = "a line of words that wraps in the draft ".repeat(20);
        let (view, input) = typed_draft(&surface, &words);
        text_size(&surface, &view, from.0, from.1);
        assert_eq!(blank_below(&input, from.0), 0, "at {from:?}");
        text_size(&surface, &view, to.0, to.1);
        assert!(scrolled(&input) > 0);
        assert_eq!(blank_below(&input, to.0), 0, "{from:?} to {to:?}");
        char_input(&surface, "x");
        assert_eq!(input.text(), format!("{words}x"));
        assert_eq!(blank_below(&input, to.0), 0, "typed at {to:?}");
        destroyed(&surface);
    }

    #[test]
    fn a_draft_fills_its_box_after_text_shrinks() {
        check_filled_box((1.5, 120.0), (1.0, 120.0));
        check_filled_box((1.5, 120.0), (1.0, 80.0));
    }

    #[test]
    fn a_draft_fills_a_box_that_grows_with_its_text() {
        let surface = Surface::new(Default::default());
        let words = "a line of words that wraps in the draft ".repeat(5);
        let (view, input) = typed_draft(&surface, &words);
        text_size(&surface, &view, 1.0, 80.0);
        assert_eq!(scrolled(&input), 0);
        text_size(&surface, &view, 1.5, 115.0);
        assert!(scrolled(&input) > 0);
        assert_eq!(blank_below(&input, 1.5), 0);
        destroyed(&surface);
        check_filled_box((1.0, 80.0), (1.5, 120.0));
    }

    /// The box holds two lines and two thirds of a third.
    #[test]
    fn a_draft_fills_its_box_as_lines_are_typed() {
        let surface = Surface::new(Default::default());
        let (view, input) = typed_draft(&surface, "");
        text_size(&surface, &view, 2.25, 120.0);
        for (line, word) in ["a", "b", "c", "d", "e"].into_iter().enumerate() {
            if line > 0 {
                replace_selection(&input, "\r");
                process(&surface, &view, &input);
            }
            if line > 2 {
                assert_eq!(blank_below(&input, 2.25), 0, "after line break {line}");
            }
            char_input(&surface, word);
            if line > 2 {
                assert_eq!(blank_below(&input, 2.25), 0, "after {word}");
            }
        }
        assert_eq!(input.text(), "a\nb\nc\nd\ne");
        destroyed(&surface);
    }

    /// Its end can come alone, after its last edit was reported. Mutation: fill the box only as the
    /// text or the selection changes.
    #[test]
    fn a_draft_fills_its_box_when_a_composition_ends_alone() {
        let surface = Surface::new(Default::default());
        let (view, input) = typed_draft(&surface, "");
        text_size(&surface, &view, 2.25, 120.0);
        for (line, word) in ["a", "b", "c"].into_iter().enumerate() {
            if line > 0 {
                replace_selection(&input, "\r");
                process(&surface, &view, &input);
            }
            char_input(&surface, word);
        }
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "\r");
        process(&surface, &view, &input);
        assert!(blank_below(&input, 2.25) > 0, "left alone while composing");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(blank_below(&input, 2.25), 0);
        assert_eq!(input.text(), "a\nb\nc\n");
        destroyed(&surface);
    }

    #[test]
    fn a_draft_scrolled_off_its_caret_moves_only_to_fill_its_box() {
        let surface = Surface::new(Default::default());
        let words = "a line of words that wraps in the draft ".repeat(20);
        let (view, input) = typed_draft(&surface, &words);
        text_size(&surface, &view, 1.5, 120.0);
        scroll_to(&view, Points(40.0));
        text_size(&surface, &view, 1.0, 80.0);
        assert_eq!(scrolled(&input), 40);
        text_size(&surface, &view, 1.5, 120.0);
        input.send(EM_SETSEL, 0, 0);
        process(&surface, &view, &input);
        scroll_to(&view, Points(360.0));
        assert_eq!(blank_below(&input, 1.5), 0);
        text_size(&surface, &view, 1.0, 120.0);
        assert_eq!(blank_below(&input, 1.0), 0);
        assert_eq!(input.selection(), (0, 0));
        destroyed(&surface);
    }

    #[test]
    fn a_draft_applies_the_latest_text_size_after_composition() {
        use windows::Win32::UI::Controls::RichEdit::EM_GETPARAFORMAT;
        let surface = Surface::new(Default::default());
        let (view, input) = typed_draft(&surface, "ab");
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "n");
        process(&surface, &view, &input);
        for scale in [1.25, 1.5] {
            let mut cfg = input.config.borrow().clone();
            cfg.style.font_size = Points(14.0 * scale);
            cfg.style.line_height = Points(20.0 * scale);
            config(&surface, &view, &cfg);
            assert_eq!(input.composed_text().as_deref(), Some("n"));
            assert_eq!(input.selection(), (3, 3));
            assert_eq!(input.committed_text(), "ab");
        }
        input.send(EM_SETSEL, 2, 3);
        replace_selection(&input, "ん");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(input.committed_text(), "abん");
        assert_eq!(input.selection(), (3, 3));
        input.send(EM_SETSEL, 0, 1);
        let height = selected_format(&input).Base.yHeight;
        let mut pf = PARAFORMAT2::default();
        pf.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
        input.send(EM_GETPARAFORMAT, 0, &mut pf as *mut _ as isize);
        let twips = 1440.0 / richedit::dpi(surface.hwnd());
        assert_eq!(height, (21.0 * twips).round() as i32);
        assert_eq!(pf.dyLineSpacing, (30.0 * twips).round() as i32);
        destroyed(&surface);
    }

    #[test]
    fn multiline_scrollbars_have_native_overflow_ranges() {
        for editable in [false, true] {
            let config = InputConfig {
                multiline: true,
                editable,
                ..Default::default()
            };
            let editor = Editor::new(
                HWND::default(),
                Props {
                    client: RECT {
                        right: 160,
                        bottom: 80,
                        ..Default::default()
                    },
                    bits: base_bits(&config),
                    scroll: scroll_flags(&config),
                    ..Default::default()
                },
                Box::new(|| {}),
                Box::new(|| {}),
            )
            .expect("RichEdit");
            let line =
                "<entry name=\"a-long-xml-attribute-that-overflows-the-report-viewport\" />\r\n";
            editor.set_text(&line.repeat(40));
            editor.send(0x00BA, 0, 0); // EM_GETLINECOUNT forces text layout.
            let (min, max, _, _) = editor.vscroll();
            assert!(max - min > 80, "vertical overflow missing: {min}..{max}");
        }
    }

    /// The wheel's limit reaches the last line: scrolled there, the text's
    /// end sits inside the client rectangle and no further scroll moves it
    /// (#3200: the limit stopped about halfway at HiDPI).
    #[test]
    fn wheel_limit_reaches_the_last_line() {
        let config = InputConfig {
            multiline: true,
            ..Default::default()
        };
        let client = RECT {
            right: 420,
            bottom: 160,
            ..Default::default()
        };
        let editor = Editor::new(
            HWND::default(),
            Props {
                client,
                bits: base_bits(&config),
                scroll: scroll_flags(&config),
                ..Default::default()
            },
            Box::new(|| {}),
            Box::new(|| {}),
        )
        .expect("RichEdit");
        let text: Vec<String> = (1..=40)
            .map(|i| format!("line {i:02}  abcdefghij"))
            .collect();
        editor.set_text(&text.join("\r\n"));
        editor.send(0x00BA, 0, 0); // EM_GETLINECOUNT forces text layout.
        let limit = editor.scroll_limit();
        assert!(limit > client.bottom, "no overflow: {limit}");
        let mut at = windows::Win32::Foundation::POINT { x: 0, y: limit };
        editor.send(EM_SETSCROLLPOS, 0, &mut at as *mut _ as isize);
        let mut now = windows::Win32::Foundation::POINT::default();
        editor.send(EM_GETSCROLLPOS, 0, &mut now as *mut _ as isize);
        assert_eq!(now.y, limit, "RichEdit clamped short of the limit");
        let len = editor.text_units().len() as u32;
        let last = editor.position(len);
        assert!(
            last.y >= client.top && last.y < client.bottom,
            "the last line is not in view at the limit: {last:?}"
        );
    }

    /// Several lines are as far apart as the line height says, the same
    /// height the field is laid out with, also for text the field held
    /// before the line height was set (#2655).
    #[test]
    fn multiline_lines_follow_the_line_height() {
        // Where the 12th of 12 lines starts below the first, in pixels.
        let travel = |twips: i32| {
            let config = InputConfig {
                multiline: true,
                ..Default::default()
            };
            let editor = Editor::new(
                HWND::default(),
                Props {
                    client: RECT {
                        right: 800,
                        bottom: 2000,
                        ..Default::default()
                    },
                    bits: base_bits(&config),
                    ..Default::default()
                },
                Box::new(|| {}),
                Box::new(|| {}),
            )
            .expect("RichEdit");
            editor.send(EM_SETTEXTMODE, TEXT_MODE as usize, 0);
            editor.set_text(&["The quick brown fox"; 12].join("\r"));
            editor.update(
                |p| {
                    let pf = &mut p.para_format;
                    pf.Base.dwMask = PFM_LINESPACING;
                    pf.bLineSpacingRule = 4;
                    pf.dyLineSpacing = twips;
                },
                TXTBIT_PARAFORMATCHANGE,
            );
            let y = |line: usize| {
                let (index, _) = editor.send(0x00BB, line, 0); // EM_LINEINDEX
                let mut at = windows::Win32::Foundation::POINTL::default();
                editor.send(0x00D6, &mut at as *mut _ as usize, index.0); // EM_POSFROMCHAR
                at.y
            };
            y(11) - y(0)
        };
        let (single, double) = (travel(400), travel(800));
        assert!(single > 0, "lines not laid out: {single}");
        assert!(
            (double - 2 * single).abs() <= 11,
            "line spacing ignored: {single} px at 400 twips, {double} px at 800"
        );
    }

    /// The font the field sets reaches the text it already holds: one
    /// format for all of it, as the text mode promises ([`TEXT_MODE`]).
    #[test]
    fn rich_text_mode_reads_back_only_the_text_typed() {
        for multiline in [false, true] {
            let config = InputConfig {
                multiline,
                ..Default::default()
            };
            let editor = Editor::new(
                HWND::default(),
                Props {
                    client: RECT {
                        right: 800,
                        bottom: 200,
                        ..Default::default()
                    },
                    bits: base_bits(&config),
                    ..Default::default()
                },
                Box::new(|| {}),
                Box::new(|| {}),
            )
            .expect("RichEdit");
            editor.send(EM_SETTEXTMODE, TEXT_MODE as usize, 0);
            // RichEdit's own end of the story is not the field's text.
            assert_eq!(editor.text_units(), Vec::<u16>::new(), "empty");
            editor.set_text("/");
            assert_eq!(String::from_utf16_lossy(&editor.text_units()), "/");
            if multiline {
                // A line break the user typed at the end stays.
                editor.set_text("a\r");
                assert_eq!(String::from_utf16_lossy(&editor.text_units()), "a\r");
            }
        }
    }

    #[test]
    fn font_changes_reach_held_text() {
        let config = InputConfig {
            multiline: true,
            ..Default::default()
        };
        let editor = Editor::new(
            HWND::default(),
            Props {
                client: RECT {
                    right: 800,
                    bottom: 2000,
                    ..Default::default()
                },
                bits: base_bits(&config),
                ..Default::default()
            },
            Box::new(|| {}),
            Box::new(|| {}),
        )
        .expect("RichEdit");
        editor.send(EM_SETTEXTMODE, TEXT_MODE as usize, 0);
        editor.set_text(&["The quick brown fox"; 12].join("\r"));
        // Where the 12th of 12 lines starts below the first, in pixels.
        let travel = || {
            let y = |line: usize| {
                let (index, _) = editor.send(0x00BB, line, 0); // EM_LINEINDEX
                let mut at = windows::Win32::Foundation::POINTL::default();
                editor.send(0x00D6, &mut at as *mut _ as usize, index.0); // EM_POSFROMCHAR
                at.y
            };
            y(11) - y(0)
        };
        let size = |twips: i32| {
            editor.update(
                |p| {
                    p.char_format.Base.dwMask = CFM_SIZE;
                    p.char_format.Base.yHeight = twips;
                },
                TXTBIT_CHARFORMATCHANGE,
            );
            travel()
        };
        let (small, large) = (size(200), size(600));
        assert!(small > 0, "lines not laid out: {small}");
        assert!(
            large > 2 * small,
            "font size ignored: {small} px at 10 pt, {large} px at 30 pt"
        );
    }

    /// Rich text's final paragraph mark ([`TEXT_MODE`]) is not the
    /// field's: its text, selection and limit leave it out.
    #[test]
    fn rich_text_keeps_its_final_mark_out_of_the_text() {
        for multiline in [false, true] {
            let config = InputConfig {
                multiline,
                ..Default::default()
            };
            let editor = Editor::new(
                HWND::default(),
                Props {
                    client: RECT {
                        right: 800,
                        bottom: 200,
                        ..Default::default()
                    },
                    bits: base_bits(&config),
                    ..Default::default()
                },
                Box::new(|| {}),
                Box::new(|| {}),
            )
            .expect("RichEdit");
            editor.send(EM_SETTEXTMODE, TEXT_MODE as usize, 0);
            let text = || String::from_utf16_lossy(&editor.text_units());
            assert_eq!(text(), "", "multiline {multiline}");
            editor.send(EM_SETSEL, 0, -1);
            assert_eq!(editor.selection(), (0, 0), "multiline {multiline}");
            editor.set_text("own words");
            assert_eq!(text(), "own words", "multiline {multiline}");
            editor.send(EM_SETSEL, 0, -1);
            assert_eq!(editor.selection(), (0, 9), "multiline {multiline}");
            if multiline {
                editor.set_text("a\rb\r");
                assert_eq!(text(), "a\rb\r");
            }
            // As many units as the limit says, typed.
            editor.set_text("");
            editor.update(|p| p.max_length = 5, TXTBIT_MAXLENGTHCHANGE);
            for _ in 0..7 {
                editor.send(WM_CHAR, 'a' as usize, 1);
            }
            assert_eq!(text(), "aaaaa", "multiline {multiline}");
        }
    }

    #[test]
    fn stop_and_destroy_forget_the_focus() {
        let surface = Surface::new(Default::default());
        FOCUS.with(|f| f.borrow_mut().entry(surface.key()).or_default().inactive = true);
        stopped(&surface);
        // Stopping keeps whether the window is active (the app may restart).
        assert!(!window_active(&surface));
        destroyed(&surface);
        assert!(FOCUS.with(|f| !f.borrow().contains_key(&surface.key())));
        assert!(window_active(&surface));
    }

    /// The rich editor's sink: a multiline input a point wide. However
    /// much it holds, the caret stays at its top left, and what an input
    /// method composes starts there and runs on along one line, where the
    /// input method opens its candidates; a field of any other width wraps
    /// as before.
    #[test]
    fn a_point_wide_input_keeps_a_composition_at_its_corner() {
        let surface = Surface::new(Default::default());
        let view = NshView::new(5, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        config(
            &surface,
            &view,
            &InputConfig {
                multiline: true,
                ..Default::default()
            },
        );
        let at = |w: f32| {
            content(
                &view,
                Bounds::new(Point::default(), Size::new(Points(w), Points(16.0))),
            );
        };
        at(1.0);
        let editor = input.editor.borrow();
        let e = editor.as_ref().expect("RichEdit");
        assert_eq!(
            e.props().bits & TXTBIT_WORDWRAP,
            0,
            "a point-wide input wraps"
        );
        let client = e.props().client;
        let at_corner = |p: windows::Win32::Foundation::POINT| {
            (p.x - client.left).abs() <= 1 && (p.y - client.top).abs() <= 1
        };
        let mut text = String::new();
        for (count, c) in "你好世界，再见".chars().enumerate() {
            text.push(c);
            value(&view, &text, count as u32 + 1, 0);
            let caret = e.position(input.selection().1);
            assert!(
                at_corner(caret),
                "after {text:?} the caret is at {caret:?}, the field at {client:?}"
            );
        }
        // An input method composes at the caret (as Text Services Framework
        // would, with no message of the field's).
        let start = input.selection().1;
        input.composing.set(Some((start, 0)));
        for letter in ["n", "i", "h", "a", "o"] {
            replace_selection(&input, letter);
            process(&surface, &view, &input);
            let (first, end) = (e.position(start), e.position(input.selection().1));
            assert!(
                at_corner(first),
                "the composition starts at {first:?}, the field at {client:?}"
            );
            assert_eq!(end.y, first.y, "the composition goes on to another line");
        }
        input.composing.set(None);
        at(200.0);
        assert_ne!(
            e.props().bits & TXTBIT_WORDWRAP,
            0,
            "a wide input does not wrap"
        );
    }

    fn composition_payload(composing: bool, text: &str) -> EventPayload {
        EventPayload::Map(vec![
            ("composing", PayloadValue::Bool(composing)),
            ("text", PayloadValue::Str(text.to_owned())),
        ])
    }

    #[test]
    fn an_input_asks_richedit_for_notes_while_composing() {
        let surface = Surface::new(Default::default());
        let view = NshView::new(6, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        let has_flag = || {
            let (lang, _) = input
                .with_editor(|e| e.send(EM_GETLANGOPTIONS, 0, 0))
                .expect("RichEdit");
            lang.0 as u32 & IMF_IMEALWAYSSENDNOTIFY != 0
        };
        assert!(has_flag(), "IMF_IMEALWAYSSENDNOTIFY missing after create");
        for auto_correct in [false, true] {
            config(
                &surface,
                &view,
                &InputConfig {
                    auto_correct,
                    ..Default::default()
                },
            );
            assert!(
                has_flag(),
                "IMF_IMEALWAYSSENDNOTIFY missing with auto_correct={auto_correct}"
            );
        }
        input.ensure_editor_mode(true);
        assert!(
            has_flag(),
            "IMF_IMEALWAYSSENDNOTIFY missing after GDI rebuild"
        );
    }

    #[test]
    fn a_composition_is_reported_as_it_is_typed() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        view.state_mut()
            .events
            .set(EventKind::CompositionChange, true);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        let id = view.id();

        input.with_editor(Editor::start_composition);
        replace_selection(&input, "n");
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![(
                id,
                EventKind::CompositionChange,
                composition_payload(true, "n")
            )]
        );
        assert_eq!(input.count.get(), 0);

        replace_selection(&input, "i");
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![(
                id,
                EventKind::CompositionChange,
                composition_payload(true, "ni")
            )]
        );
        assert_eq!(input.count.get(), 0);

        input.send(EM_SETSEL, 0, 2);
        replace_selection(&input, "你");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![
                (
                    id,
                    EventKind::ChangeText,
                    EventPayload::Text {
                        text: "你".into(),
                        count: 1,
                        stamp: 0,
                        splice: None,
                    },
                ),
                (
                    id,
                    EventKind::CompositionChange,
                    composition_payload(false, "")
                ),
            ]
        );

        // Replacing a selection while composing reports only the composition
        // text until commit.
        value(&view, "ab", 1, 0);
        surface.take_events();
        input.send(EM_SETSEL, 1, 2);
        input.with_editor(Editor::take_notes);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "n");
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![(
                id,
                EventKind::CompositionChange,
                composition_payload(true, "n")
            )]
        );
        assert_eq!(input.count.get(), 1);

        input.send(EM_SETSEL, 1, 2);
        replace_selection(&input, "你");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![
                (
                    id,
                    EventKind::ChangeText,
                    EventPayload::Text {
                        text: "a你".into(),
                        count: 2,
                        stamp: 0,
                        splice: None,
                    },
                ),
                (
                    id,
                    EventKind::CompositionChange,
                    composition_payload(false, "")
                ),
            ]
        );

        // Cancelling a composition emits no `ChangeText`.
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "x");
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![(
                id,
                EventKind::CompositionChange,
                composition_payload(true, "x")
            )]
        );

        input.send(EM_SETSEL, 2, 3);
        replace_selection(&input, "");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![(
                id,
                EventKind::CompositionChange,
                composition_payload(false, "")
            )]
        );
        assert_eq!(input.count.get(), 2);
    }

    fn edits(surface: &Surface) -> Vec<EventPayload> {
        (surface.take_events().into_iter())
            .filter(|(_, kind, _)| *kind == EventKind::ChangeText)
            .map(|(_, _, payload)| payload)
            .collect()
    }

    /// An edit that said no range.
    fn unsaid(text: &str, count: u32, stamp: u64) -> EventPayload {
        EventPayload::Text {
            text: text.into(),
            count,
            stamp,
            splice: None,
        }
    }

    /// An edit that replaced `start..end` of the text before it with `inserted` units.
    fn typed(text: &str, count: u32, stamp: u64, replaced: (u32, u32, u32)) -> EventPayload {
        let (start, end, inserted) = replaced;
        EventPayload::Text {
            text: text.into(),
            count,
            stamp,
            splice: Some(nsh_core::InputSplice {
                start,
                end,
                inserted,
            }),
        }
    }

    /// Each edit carries the stamp of the last app value the field showed. A value the user typed
    /// past leaves the text and the stamp as they were, and the field reports nothing again for
    /// it; a value the field already shows takes its stamp though it is stale. Mutation: stamp
    /// the field with a stale value, or report the field's text again after one.
    #[test]
    fn an_edit_reports_the_stamp_of_the_value_the_field_shows() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");

        assert!(!value(&view, "ab", 0, 3));
        edits(&surface);
        input.send(EM_SETSEL, 2, 2);
        replace_selection(&input, "c");
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [typed("abc", 1, 3, (2, 2, 1))]);

        assert!(value(&view, "xy", 0, 4), "made before the edit");
        assert_eq!(input.text(), "abc");
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [], "nothing to report again");
        input.send(EM_SETSEL, 3, 3);
        replace_selection(&input, "d");
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [typed("abcd", 2, 3, (3, 3, 1))]);

        assert!(!value(&view, "xy", 2, 5));
        assert_eq!(input.text(), "xy");
        input.send(EM_SETSEL, 2, 2);
        replace_selection(&input, "z");
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [typed("xyz", 3, 5, (2, 2, 1))]);

        assert!(value(&view, "xyz", 0, 6), "stale, and already shown");
        input.send(EM_SETSEL, 3, 3);
        replace_selection(&input, "!");
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [typed("xyz!", 4, 6, (3, 3, 1))]);
    }

    /// Each edit says the range of the text before it that it replaced, in UTF-16 units, and
    /// how much it put there (OSC-1852): letters typed together, a letter typed over itself,
    /// which leaves the text the same and is an edit still, a paste over part of the words, an
    /// emoji and the Backspace that takes it, Delete, and a value set through UI Automation.
    /// Undo, and two edits apart before the field looks, change the text and say no range.
    /// Mutations: report an edit only when the text differs, count characters, take the caret
    /// for the range, or join edits that didn't follow one another.
    #[test]
    fn a_draft_edit_says_the_range_it_replaced() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        assert!(!value(&view, "a", 0, 1));
        edits(&surface);
        let key = |letter: char| {
            for unit in letter.encode_utf16(&mut [0; 2]) {
                input.send(WM_CHAR, *unit as usize, 1);
            }
        };
        let select = |start: usize, end: isize| {
            input.send(EM_SETSEL, start, end);
        };
        let reported = || {
            process(&surface, &view, &input);
            edits(&surface)
        };

        "pple".chars().for_each(key);
        assert_eq!(reported(), [typed("apple", 1, 1, (1, 1, 4))]);
        select(0, 1);
        key('a');
        assert_eq!(reported(), [typed("apple", 2, 1, (0, 1, 1))]);
        select(3, 5);
        replace_selection(&input, "le pie");
        assert_eq!(reported(), [typed("apple pie", 3, 1, (3, 5, 6))]);
        select(9, 9);
        key('\u{1F600}');
        assert_eq!(
            reported(),
            [typed("apple pie\u{1F600}", 4, 1, (9, 9, 2))]
        );
        send_key(&input, VK_BACK.0, Modifiers::default());
        assert_eq!(reported(), [typed("apple pie", 5, 1, (9, 11, 0))]);
        select(0, 0);
        send_key(&input, VK_DELETE.0, Modifiers::default());
        assert_eq!(reported(), [typed("pple pie", 6, 1, (0, 1, 0))]);
        assert!(set_accessible_value(&surface, &view, "new"));
        assert_eq!(edits(&surface), [typed("new", 7, 1, (0, 8, 3))]);

        input.send(EM_UNDO, 0, 0);
        assert_eq!(reported(), [unsaid("pple pie", 8, 1)]);
        select(0, 0);
        key('x');
        select(9, 9);
        key('y');
        assert_eq!(reported(), [unsaid("xpple piey", 9, 1)]);
    }

    /// A composition says no range: the field can't tell one that committed from one that was
    /// cancelled, so it reports the text when it changed and nothing of what was replaced,
    /// whether the field saw it start or it came and went between two looks. The app's own
    /// write is no edit: it reports nothing, and the edit after it says only its own range.
    /// Mutations: say the range a composition began on, or count a staged write's replacement
    /// as the user's.
    #[test]
    fn a_draft_composition_says_no_range() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        assert!(!value(&view, "ab", 0, 1));
        edits(&surface);

        input.send(EM_SETSEL, 0, 2);
        input.with_editor(Editor::take_notes);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "a");
        process(&surface, &view, &input);
        input.send(EM_SETSEL, 0, 1);
        replace_selection(&input, "xy");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [unsaid("xy", 1, 1)]);

        let stage = nsh_core::InputStage::new(Some(nsh_core::InputSplice {
            start: 0,
            end: 1,
            inserted: 0,
        }));
        staged(&surface, &view, "y", 1, 2, &stage);
        assert_eq!(input.text(), "y");
        assert_eq!(edits(&surface), []);
        input.send(EM_SETSEL, 1, 1);
        replace_selection(&input, "c");
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [typed("yc", 2, 2, (1, 1, 1))]);

        // Started and ended before the field looked.
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "!");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [unsaid("yc!", 3, 2)]);
    }

    /// A composition that ends on the words it began over, as one cancelled over a selection
    /// does, is no edit: it reports nothing, the count stays, and the app's value that waited
    /// for it is shown. Mutation: report a composition's end as a range of the same text.
    #[test]
    fn a_draft_composition_that_puts_the_words_back_reports_nothing() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        assert!(!value(&view, "ab", 0, 1));
        edits(&surface);

        input.send(EM_SETSEL, 0, 1);
        input.with_editor(Editor::take_notes);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "x");
        process(&surface, &view, &input);
        assert!(!value(&view, "new", 0, 2), "held while composing");
        input.send(EM_SETSEL, 0, 1);
        replace_selection(&input, "a");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), []);
        assert_eq!(input.count.get(), 0);
        assert_eq!(input.text(), "new", "the held value is shown");
        assert_eq!(input.shown_stamp.get(), 2);
    }

    /// A composition that ends as the next begins over a selection says no range: the text
    /// reported then lacks the words the new one took, so where the first began no longer says
    /// what it replaced. Mutation: say the range the first composition began on.
    #[test]
    fn a_draft_composition_that_ends_as_the_next_begins_says_no_range() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        assert!(!value(&view, "abc", 0, 1));
        edits(&surface);

        input.send(EM_SETSEL, 1, 1);
        input.with_editor(Editor::take_notes);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "XY");
        process(&surface, &view, &input);
        input.with_editor(Editor::end_composition);
        input.send(EM_SETSEL, 4, 5);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "Z");
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [unsaid("aXYb", 1, 1)]);
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [unsaid("aXYbZ", 2, 1)]);
    }

    /// A letter typed and undone before the field looks leaves the text as it was: the field
    /// reports nothing, where the letter's range alone would say the words were typed over.
    /// Mutation: keep what an edit message replaced though another change followed it.
    #[test]
    fn a_draft_edit_undone_before_the_field_looks_reports_nothing() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        assert!(!value(&view, "aa", 0, 1));
        edits(&surface);

        input.send(EM_SETSEL, 0, 0);
        input.send(WM_CHAR, 'a' as usize, 1);
        assert_eq!(input.text(), "aaa");
        input.send(EM_UNDO, 0, 0);
        assert_eq!(input.text(), "aa");
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), []);
        assert_eq!(input.count.get(), 0);
    }

    /// An app value that matches what the field shows, an edit it hasn't reported included, is
    /// taken as shown: that edit is dropped with what it replaced, not reported under the new
    /// stamp, and the next edit says only its own range. Mutation: move the stamp and keep the
    /// range of the edit the value overtook.
    #[test]
    fn a_draft_value_already_shown_drops_the_edit_it_overtook() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        assert!(!value(&view, "a", 0, 1));
        edits(&surface);

        input.send(EM_SETSEL, 1, 1);
        input.send(WM_CHAR, 'a' as usize, 1);
        assert!(!value(&view, "aa", 0, 2));
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), []);
        assert_eq!(input.shown_stamp.get(), 2);
        input.send(WM_CHAR, 'b' as usize, 1);
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [typed("aab", 1, 2, (2, 2, 1))]);
    }

    /// Only a field whose app follows stamps hears of the same text typed over itself: a plain
    /// field, like a search, reports nothing when its text didn't change. Mutation: report a
    /// same-text edit to every field.
    #[test]
    fn a_draft_edit_that_leaves_a_plain_field_the_same_reports_nothing() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        assert!(!value(&view, "ab", 0, 0));
        edits(&surface);

        input.send(EM_SETSEL, 0, 1);
        input.send(WM_CHAR, 'a' as usize, 1);
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), []);
        assert_eq!(input.count.get(), 0);
        input.send(WM_CHAR, 'c' as usize, 1);
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [typed("acb", 1, 0, (1, 1, 1))]);
    }

    /// Numbers that don't add up say no range: a selection the text didn't lose. Mutation:
    /// report whatever the selection said.
    #[test]
    fn a_draft_range_that_does_not_add_up_is_not_reported() {
        let run = |start, end, caret| Typed::Run { start, end, caret };
        let said = |start, end, inserted| {
            Some(nsh_core::InputSplice {
                start,
                end,
                inserted,
            })
        };
        // Everything selected, the paragraph's end with it, and typed over.
        assert_eq!(run(0, 3, 1).splice(2, 1), said(0, 2, 1));
        // A letter typed over the next one, and a key that did nothing.
        assert_eq!(run(1, 1, 2).splice(3, 3), said(1, 2, 1));
        assert_eq!(run(1, 1, 1).splice(3, 3), None);
        assert_eq!(run(0, 2, 0).splice(3, 3), None);
        assert_eq!(run(4, 4, 5).splice(3, 9), None);
        assert_eq!(Typed::Apart.splice(3, 4), None);
    }

    #[test]
    fn a_staged_write_during_an_empty_mark_reports_the_cancellation() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        view.state_mut()
            .events
            .set(EventKind::CompositionChange, true);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        input.with_editor(Editor::start_composition);
        let stage = nsh_core::InputStage::new(None);
        staged(&surface, &view, "fill", 0, 3, &stage);
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            [
                (
                    7,
                    EventKind::CompositionChange,
                    composition_payload(true, "")
                ),
                (
                    7,
                    EventKind::CompositionChange,
                    composition_payload(false, "")
                ),
                (
                    7,
                    EventKind::InputWrite,
                    nsh_core::InputWrite {
                        stamp: 3,
                        shown: false
                    }
                    .payload()
                ),
            ]
        );
    }

    #[test]
    fn a_staged_write_rejects_after_the_commit_on_the_old_stamp() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        value(&view, "ab", 0, 2);
        input.send(EM_SETSEL, 1, 2);
        input.with_editor(Editor::take_notes);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "に");
        process(&surface, &view, &input);
        surface.take_events();
        let stage = nsh_core::InputStage::new(None);
        staged(&surface, &view, "", 0, 3, &stage);
        assert_eq!(input.text(), "aに");
        assert!(
            !surface
                .take_events()
                .iter()
                .any(|(_, k, _)| *k == EventKind::InputWrite)
        );
        input.send(EM_SETSEL, 1, 2);
        replace_selection(&input, "日本");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        process(&surface, &view, &input);
        let events: Vec<_> = surface
            .take_events()
            .into_iter()
            .filter(|(_, k, _)| matches!(k, EventKind::ChangeText | EventKind::InputWrite))
            .collect();
        assert_eq!(
            events,
            [
                (7, EventKind::ChangeText, unsaid("a日本", 1, 2)),
                (
                    7,
                    EventKind::InputWrite,
                    nsh_core::InputWrite {
                        stamp: 3,
                        shown: false
                    }
                    .payload()
                ),
            ]
        );
        assert_eq!(input.text(), "a日本");
    }

    #[test]
    fn a_staged_join_keeps_the_selection_and_is_undoable() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        value(&view, "a😀日本", 0, 2);
        input.send(EM_SETSEL, 3, 5);
        let stage = nsh_core::InputStage::new(Some(nsh_core::InputSplice {
            start: 0,
            end: 0,
            inserted: 1,
        }));
        staged(&surface, &view, "!a😀日本", 0, 3, &stage);
        assert_eq!(input.selection(), (4, 6));
        assert_eq!(input.text(), "!a😀日本");
        assert_eq!(input.shown_stamp.get(), 3);
        input.send(EM_UNDO, 0, 0);
        assert_eq!(input.text(), "a😀日本");
    }

    /// A value that arrives while an input method composes waits for the composition; a commit
    /// that changed the text makes it stale, so the commit and the edits after it carry the stamp
    /// from before (OSC-1873: the app sends its words again over the whole composition).
    /// Mutation: apply the held value whatever the commit did.
    #[test]
    fn a_value_held_by_a_composition_is_dropped_once_the_commit_changed_the_text() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(7, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");

        assert!(!value(&view, "ab", 0, 2));
        edits(&surface);
        input.send(EM_SETSEL, 2, 2);
        input.with_editor(Editor::take_notes);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "n");
        process(&surface, &view, &input);
        assert!(!value(&view, "app", 0, 3), "held while composing");
        input.send(EM_SETSEL, 2, 3);
        replace_selection(&input, "\u{4f60}");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [unsaid("ab\u{4f60}", 1, 2)]);
        assert_eq!(input.text(), "ab\u{4f60}", "the held value is dropped");
        input.send(EM_SETSEL, 3, 3);
        replace_selection(&input, "!");
        process(&surface, &view, &input);
        assert_eq!(edits(&surface), [typed("ab\u{4f60}!", 2, 2, (3, 3, 1))]);
    }

    #[test]
    fn a_commit_followed_at_once_by_the_next_composition_reports_both() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        let view = NshView::new(8, nsh_core::ViewKind::Input);
        view.state_mut()
            .events
            .set(EventKind::CompositionChange, true);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        let id = view.id();

        use windows::Win32::UI::Controls::RichEdit::{
            CHARFORMAT2W, EM_GETCHARFORMAT, SCF_SELECTION,
        };
        let lcid_at = |input: &InputState, pos: usize| -> u32 {
            let sel = input.with_editor(Editor::selection).unwrap_or((0, 0));
            input.send(EM_SETSEL, pos, pos as isize + 1);
            let mut cf = CHARFORMAT2W::default();
            cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
            input.send(
                EM_GETCHARFORMAT,
                SCF_SELECTION as usize,
                &mut cf as *mut _ as isize,
            );
            input.send(EM_SETSEL, sel.0 as usize, sel.1 as isize);
            cf.lcid
        };
        let cfg = InputConfig {
            locale: nsh_core::platform::Locale::parse("ja"),
            ..Default::default()
        };
        config(&surface, &view, &cfg);
        value(&view, "ab", 0, 0);
        // Stamp surrounding runs with a different sentinel LCID so we can prove
        // coalesced and ended-unseen commits retarget only the committed spans.
        input.with_editor(|e| e.set_range_lcid(0, 2, 0x0804));
        surface.take_events();
        input.send(EM_SETSEL, 1, 1);
        input.with_editor(Editor::take_notes);

        input.with_editor(Editor::start_composition);
        replace_selection(&input, "n");
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![(
                id,
                EventKind::CompositionChange,
                composition_payload(true, "n")
            )]
        );

        // One coalesced batch: commit "你", end the first composition, start
        // the next one at the caret before "b", and type "h". Simulate the
        // keyboard layout stamping a non-target LCID (0x0409) onto each commit.
        input.send(EM_SETSEL, 1, 2);
        replace_selection(&input, "你");
        input.with_editor(|e| e.set_range_lcid(1, 2, 0x0409));
        input.with_editor(Editor::end_composition);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "h");
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![
                (
                    id,
                    EventKind::ChangeText,
                    EventPayload::Text {
                        text: "a你b".into(),
                        count: 1,
                        stamp: 0,
                        splice: None,
                    },
                ),
                (
                    id,
                    EventKind::CompositionChange,
                    composition_payload(false, "")
                ),
                (
                    id,
                    EventKind::CompositionChange,
                    composition_payload(true, "h")
                ),
            ]
        );

        // Commit the second composition. Both the coalesced first commit ("你")
        // and the second commit ("好") must pick up the target LCID once the
        // composition chain ends, leaving surrounding sentinels ("a", "b") untouched.
        input.send(EM_SETSEL, 2, 3);
        replace_selection(&input, "好");
        input.with_editor(|e| e.set_range_lcid(2, 3, 0x0409));
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![
                (
                    id,
                    EventKind::ChangeText,
                    EventPayload::Text {
                        text: "a你好b".into(),
                        count: 2,
                        stamp: 0,
                        splice: None,
                    },
                ),
                (
                    id,
                    EventKind::CompositionChange,
                    composition_payload(false, "")
                ),
            ]
        );
        assert_eq!(lcid_at(&input, 0), 0x0804);
        assert_eq!(lcid_at(&input, 1), 0x0411);
        assert_eq!(lcid_at(&input, 2), 0x0411);
        assert_eq!(lcid_at(&input, 3), 0x0804);

        // A composition that starts and ends before `process` runs commits as
        // plain text without spurious composition events and still receives the
        // target LCID, even if a concurrent font-generation bump runs
        // `apply_formats()` without changing the editor or applied LCID.
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "!");
        input.with_editor(|e| e.set_range_lcid(3, 4, 0x0409));
        input.with_editor(Editor::end_composition);
        input
            .font_generation
            .set(input.font_generation.get().wrapping_sub(1));
        process(&surface, &view, &input);
        assert_eq!(
            surface.take_events(),
            vec![(
                id,
                EventKind::ChangeText,
                EventPayload::Text {
                    text: "a你好!b".into(),
                    count: 3,
                    stamp: 0,
                    splice: None,
                },
            )]
        );
        assert_eq!(lcid_at(&input, 0), 0x0804);
        assert_eq!(lcid_at(&input, 3), 0x0411);
        assert_eq!(lcid_at(&input, 4), 0x0804);
    }

    #[test]
    fn a_value_set_while_composing_waits_for_the_last_composition() {
        let surface = Surface::new(Default::default());
        let view = NshView::new(9, nsh_core::ViewKind::Input);
        create(&surface, &view);
        let input = input_of(&view).expect("input");

        input.with_editor(Editor::start_composition);
        replace_selection(&input, "n");
        process(&surface, &view, &input);
        value(&view, "from-js", 0, 0);
        assert_eq!(input.text(), "n");

        // Cancel the first composition and immediately start a second one in
        // the same batch: the pending value stays deferred while composing.
        input.send(EM_SETSEL, 0, 1);
        replace_selection(&input, "");
        input.with_editor(Editor::end_composition);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "h");
        process(&surface, &view, &input);
        assert_eq!(input.text(), "h");
        assert_eq!(input.composed.borrow().as_deref(), Some("h"));
        assert_eq!(input.count.get(), 0);

        // Once the final composition ends, the deferred value applies.
        input.send(EM_SETSEL, 0, 1);
        replace_selection(&input, "");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert!(input.composing.get().is_none());
        assert!(input.composed.borrow().is_none());
        assert_eq!(input.text(), "from-js");
    }

    /// Text that wraps into a few lines of a field 300 points wide.
    const WRAPPING: &str = "你好世界 hello world 你好世界 hello world 你好世界 hello world";

    /// A multiline field in a 16-point font, `line_height` apart (0: the
    /// font's), whose content box is `width` × `height` points, inside the
    /// surface's root at (20, 30).
    fn multiline(
        surface: &Rc<Surface>,
        line_height: f32,
        (width, height): (f32, f32),
    ) -> (NshView, Rc<InputState>) {
        surface.resized((800, 600), 1.0);
        let view = NshView::new(5, nsh_core::ViewKind::Input);
        view.state_mut().frame = Bounds::new(
            Point::new(Points(20.0), Points(30.0)),
            Size::new(Points(width), Points(height)),
        );
        view.insert_before(&surface.root, None);
        create(surface, &view);
        let mut config = InputConfig {
            multiline: true,
            ..Default::default()
        };
        config.style.font_size = Points(16.0);
        config.style.line_height = Points(line_height);
        super::config(surface, &view, &config);
        resize(&view, (width, height));
        let input = input_of(&view).expect("input");
        (view, input)
    }

    /// The core lays the field out again at `width` × `height` points.
    fn resize(view: &NshView, (width, height): (f32, f32)) {
        view.state_mut().frame.size = Size::new(Points(width), Points(height));
        content(
            view,
            Bounds::new(Point::default(), Size::new(Points(width), Points(height))),
        );
    }

    /// How far the field's text is scrolled down (pixels).
    fn scrolled(input: &InputState) -> i32 {
        let mut at = windows::Win32::Foundation::POINT::default();
        input.send(EM_GETSCROLLPOS, 0, &mut at as *mut _ as isize);
        at.y
    }

    /// The lines RichEdit has laid the text out in.
    fn line_count(input: &InputState) -> isize {
        input.send(0x00BA, 0, 0).0.0 // EM_GETLINECOUNT
    }

    /// The field's RichEdit.
    fn editor(input: &InputState) -> std::cell::Ref<'_, Editor> {
        std::cell::Ref::map(input.editor.borrow(), |e| e.as_ref().expect("RichEdit"))
    }

    /// The field as the user types in it: focused, its window active.
    fn focus_editor(input: &InputState) {
        input.focused.set(true);
        editor(input).set_focus(true);
    }

    /// A field the core lays out again (wider, narrower) wraps its lines at
    /// its new width before it is drawn: the keys and presses that come
    /// first find the lines where they will show.
    #[test]
    fn a_resized_field_wraps_its_lines_at_its_new_width() {
        let surface = Surface::new(Default::default());
        let (view, input) = multiline(&surface, 20.0, (300.0, 100.0));
        value(&view, WRAPPING, 1, 0);
        let e = editor(&input);
        let inside = |input: &InputState| {
            let client = input.client();
            (0..input.units().len() as u32)
                .map(|i| e.position(i))
                .all(|p| p.x >= client.left && p.x < client.right)
        };
        let wide = line_count(&input);
        assert!(wide >= 2, "{WRAPPING:?} fits one line of 300 points");
        assert!(inside(&input));
        resize(&view, (120.0, 100.0));
        let narrow = line_count(&input);
        assert!(narrow > wide, "{narrow} lines at 120 points, {wide} at 300");
        assert!(inside(&input), "characters past the field's right edge");
        resize(&view, (300.0, 100.0));
        assert_eq!(line_count(&input), wide);
    }

    /// A composer that grows a line as its text wraps: RichEdit scrolled its
    /// one line to the caret on the second, and once the field is two lines
    /// tall it shows both, from the first, with nothing blank below.
    #[test]
    fn a_field_grown_to_its_text_shows_it_from_its_first_line() {
        let surface = Surface::new(Default::default());
        let (view, input) = multiline(&surface, 20.0, (300.0, 20.0));
        focus_editor(&input);
        replace_selection(&input, WRAPPING);
        process(&surface, &view, &input);
        let lines = line_count(&input) as f32;
        assert!(scrolled(&input) > 0, "the caret's line is not in view");
        resize(&view, (300.0, 20.0 * lines));
        assert_eq!(scrolled(&input), 0, "the first line stays scrolled away");
        let e = editor(&input);
        assert_eq!(e.position(0).y, input.client().top);
        assert_eq!(input.text_scroll(), Some((0, 0)));
        destroyed(&surface);
    }

    /// A press on the second of the lines the field shows puts the caret
    /// where it landed, after the field was laid out again (narrower, then
    /// as wide as it is drawn): where a press in a field laid out at that
    /// width from the start puts it.
    #[test]
    fn a_press_on_a_wrapped_line_puts_the_caret_where_it_lands() {
        let pressed = |first: (f32, f32)| {
            let surface = Surface::new(Default::default());
            let (view, input) = multiline(&surface, 20.0, first);
            value(&view, WRAPPING, 1, 0);
            resize(&view, (300.0, 60.0));
            for kind in [PointerKind::Down, PointerKind::Up] {
                let event = ItemPointer {
                    kind,
                    x: 180.0,
                    y: 30.0,
                    clicks: 1,
                    modifiers: Modifiers::default(),
                    button: 0,
                    pointer: 1,
                    touch: false,
                    pen: false,
                };
                assert!(pointer(&surface, &view, &event));
            }
            let at = input.selection();
            let e = editor(&input);
            let y = e.position(at.0).y - input.client().top;
            destroyed(&surface);
            (at, y)
        };
        let (at, y) = pressed((300.0, 60.0));
        assert_eq!(at.0, at.1);
        assert_eq!(y, 20, "the caret is not on the second line");
        assert_eq!(pressed((120.0, 140.0)), (at, y));
    }

    /// End goes to the end of the caret's line as it shows, and Ctrl+End
    /// to the last line, after the field was laid out again.
    #[test]
    fn end_goes_to_the_end_of_the_line_shown() {
        let surface = Surface::new(Default::default());
        let (view, input) = multiline(&surface, 20.0, (120.0, 140.0));
        value(&view, WRAPPING, 1, 0);
        resize(&view, (300.0, 60.0));
        focus_editor(&input);
        input.send(EM_SETSEL, 0, 0);
        send_key(&input, VK_END.0, Modifiers::default());
        let e = editor(&input);
        let client = input.client();
        // The caret RichEdit places (at the line's end, which is also where
        // the next line starts in the text).
        let caret = e.caret();
        assert_eq!(caret.y, client.top, "End left the first line");
        assert!(
            caret.x - client.left > 200,
            "End stopped at {} of a line 300 wide",
            caret.x - client.left
        );
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        send_key(&input, VK_END.0, ctrl);
        let len = input.units().len() as u32;
        assert_eq!(input.selection(), (len, len));
        let last = (line_count(&input) - 1) as i32;
        assert_eq!(e.caret().y - client.top + scrolled(&input), 20 * last);
        destroyed(&surface);
    }

    /// Lines are as far apart as the core measures them, whatever fonts the
    /// characters fall back to: the field's height holds its text exactly.
    #[test]
    fn lines_are_as_tall_as_the_core_measures_them() {
        use nsh_core::{AttributedText, ResolvedTextStyle, TextEngine};
        let engine = crate::text::DWriteTextEngine::default();
        for line_height in [0.0, 22.0] {
            let surface = Surface::new(Default::default());
            let (view, input) = multiline(&surface, line_height, (300.0, 400.0));
            let lines = ["你好世界", "hello", "你好 world", "世界"].join("\n");
            value(&view, &lines, 1, 0);
            let mut text = AttributedText::default();
            text.push(
                &lines,
                ResolvedTextStyle {
                    font_size: Points(16.0),
                    line_height: Points(line_height),
                    ..Default::default()
                },
            );
            let measured = engine.measure(&engine.prepare(&text), Some(Points(300.0)));
            // From the first line to the fourth, three lines down.
            let e = editor(&input);
            let last = lines.rfind('\n').expect("lines") as u32 + 1;
            let height = (e.position(last).y - e.position(0).y) as f32 * 4.0 / 3.0;
            assert!(
                (height - measured.height.0).abs() <= 1.5,
                "line height {line_height}: RichEdit's four lines are {height} px, the core's {:?}",
                measured.height
            );
        }
    }

    /// The field follows where it is drawn: once the views around it moved
    /// it, RichEdit's client rectangle (where an input method opens its
    /// candidates, where presses land) is where it shows after the next
    /// frame, with no key or press in between.
    #[test]
    fn a_moved_field_takes_its_place_in_the_window_as_it_is_drawn() {
        use windows::Win32::Graphics::{
            Direct2D::{
                Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
                D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        };
        let Ok(gfx) = crate::gfx::get() else {
            // No Direct3D device, not even WARP.
            return;
        };
        let surface = Surface::new(Default::default());
        let (view, input) = multiline(&surface, 20.0, (300.0, 40.0));
        value(&view, "你好世界", 1, 0);
        assert_eq!((input.client().left, input.client().top), (20, 30));
        // A composer laid out 50 points higher (the list above it shrank).
        view.state_mut().frame.origin.y = Points(-20.0);
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let size = D2D_SIZE_U {
            width: 800,
            height: 600,
        };
        // SAFETY: a COM call making a bitmap of this thread's device.
        let target = unsafe { gfx.dc.CreateBitmap(size, None, 0, &props) }.expect("target");
        crate::render::draw_into(&surface, &gfx, &target, 1.0, false, None, None, None)
            .expect("drawn");
        let client = input.client();
        assert_eq!((client.left, client.top), (20, -20));
        let e = editor(&input);
        assert_eq!(e.props().client, client);
        assert_eq!(e.position(0).y, client.top);
    }

    #[test]
    fn alignment() {
        let mut c = InputConfig::default();
        assert_eq!(xalign(&c), 0.0);
        c.rtl = true;
        assert_eq!(xalign(&c), 1.0);
        assert_eq!(dwrite_align(&c), DWRITE_TEXT_ALIGNMENT_TRAILING);
        c.align = TextAlign::Center;
        assert_eq!(xalign(&c), 0.5);
        assert_eq!(dwrite_align(&c), DWRITE_TEXT_ALIGNMENT_CENTER);
        c.align = TextAlign::Justify;
        assert_eq!(dwrite_align(&c), DWRITE_TEXT_ALIGNMENT_JUSTIFIED);
    }

    /// Replaces the 8-byte family name `"Pacifico"` inside a copy of the
    /// bundled TrueType font and updates its `name` and `head` checksums so
    /// tests can register a unique family without racing other tests.
    fn renamed_pacifico(name: &str) -> Vec<u8> {
        assert_eq!(name.len(), "Pacifico".len());
        let mut data =
            include_bytes!("../../../examples/gallery/fonts/Pacifico-Regular.ttf").to_vec();
        let num_tables = u16::from_be_bytes([data[4], data[5]]) as usize;
        let mut name_table = None;
        let mut head_table = None;
        for i in 0..num_tables {
            let entry = 12 + i * 16;
            let tag = &data[entry..entry + 4];
            let offset =
                u32::from_be_bytes(data[entry + 8..entry + 12].try_into().unwrap()) as usize;
            let length =
                u32::from_be_bytes(data[entry + 12..entry + 16].try_into().unwrap()) as usize;
            if tag == b"name" {
                name_table = Some((entry, offset, length));
            } else if tag == b"head" {
                head_table = Some((entry, offset, length));
            }
        }
        let (name_entry, name_off, name_len) = name_table.expect("name table");
        let old_ascii = b"Pacifico";
        let new_ascii = name.as_bytes();
        let old_utf16: Vec<u8> = "Pacifico"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        let new_utf16: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let slice = &mut data[name_off..name_off + name_len];
        for i in 0..=slice.len().saturating_sub(old_utf16.len()) {
            if &slice[i..i + old_utf16.len()] == old_utf16.as_slice() {
                slice[i..i + new_utf16.len()].copy_from_slice(&new_utf16);
            }
        }
        for i in 0..=slice.len().saturating_sub(old_ascii.len()) {
            if &slice[i..i + old_ascii.len()] == old_ascii.as_slice() {
                slice[i..i + new_ascii.len()].copy_from_slice(new_ascii);
            }
        }
        let checksum = |bytes: &[u8]| -> u32 {
            let mut sum = 0u32;
            for chunk in bytes.chunks(4) {
                let mut buf = [0u8; 4];
                buf[..chunk.len()].copy_from_slice(chunk);
                sum = sum.wrapping_add(u32::from_be_bytes(buf));
            }
            sum
        };
        let name_sum = checksum(&data[name_off..name_off + name_len]);
        data[name_entry + 4..name_entry + 8].copy_from_slice(&name_sum.to_be_bytes());
        if let Some((head_entry, head_off, head_len)) = head_table {
            data[head_off + 8..head_off + 12].copy_from_slice(&0u32.to_be_bytes());
            let head_sum = checksum(&data[head_off..head_off + head_len]);
            data[head_entry + 4..head_entry + 8].copy_from_slice(&head_sum.to_be_bytes());
            let adj = 0xB1B0_AFBAu32.wrapping_sub(checksum(&data));
            data[head_off + 8..head_off + 12].copy_from_slice(&adj.to_be_bytes());
        }
        data
    }

    fn face_name(input: &InputState) -> String {
        let editor = input.editor.borrow();
        let face = editor
            .as_ref()
            .expect("RichEdit")
            .props()
            .char_format
            .Base
            .szFaceName;
        let len = face.iter().position(|&c| c == 0).unwrap_or(face.len());
        String::from_utf16_lossy(&face[..len])
    }

    fn format_family(input: &InputState) -> String {
        let format = input.format().expect("DirectWrite format");
        // SAFETY: COM calls on a live format with a buffer sized from its length.
        unsafe {
            let len = format.GetFontFamilyNameLength() as usize;
            let mut buf = vec![0u16; len + 1];
            format.GetFontFamilyName(&mut buf).expect("family name");
            String::from_utf16_lossy(&buf[..len])
        }
    }

    type InkBounds = (u32, u32, u32, u32);

    /// Renders `input`'s RichEdit text into an offscreen Direct2D bitmap using
    /// the same D2D / GDI rendering path as [`InputState::record`], and returns
    /// its alpha plane and ink bounding box `(left, top, right, bottom)`.
    fn render_input(input: &InputState) -> (Vec<u8>, Option<InkBounds>) {
        let alpha: Vec<u8> = render_pixels(input).iter().map(|p| p[3]).collect();
        let mut bounds: Option<InkBounds> = None;
        for (i, _) in alpha.iter().enumerate().filter(|&(_, &a)| a > 40) {
            let (x, y) = (i as u32 % 360, i as u32 / 360);
            bounds = Some(match bounds {
                None => (x, y, x, y),
                Some((l, t, r, b)) => (l.min(x), t.min(y), r.max(x), b.max(y)),
            });
        }
        (alpha, bounds)
    }

    /// The field drawn on a clear 360 × 120 target: premultiplied BGRA.
    fn render_pixels(input: &InputState) -> Vec<[u8; 4]> {
        use windows::Win32::Graphics::{
            Direct2D::{
                Common::{
                    D2D_POINT_2U, D2D_RECT_U, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED,
                    D2D1_PIXEL_FORMAT,
                },
                D2D1_BITMAP_OPTIONS, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
                D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_MAP_OPTIONS_READ,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        };
        let gfx = crate::gfx::get().expect("gfx");
        let editor = input.editor.borrow();
        let e = editor.as_ref().expect("RichEdit");
        let client = e.props().client;
        let (w, h) = (360u32, 120u32);
        let props = |options: D2D1_BITMAP_OPTIONS| D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: options,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let size = D2D_SIZE_U {
            width: w,
            height: h,
        };
        let s = input.scale.get().max(0.01);
        // SAFETY: COM calls on live objects; mapped memory is read before Unmap.
        unsafe {
            let dc = &gfx.dc;
            let target = dc
                .CreateBitmap(size, None, 0, &props(D2D1_BITMAP_OPTIONS_TARGET))
                .expect("target bitmap");
            dc.SetTarget(&target);
            dc.SetDpi(96.0 * s, 96.0 * s);
            dc.BeginDraw();
            dc.Clear(None);
            if input.use_gdi.get() {
                let bw = (client.right - client.left).max(0) as u32;
                let bh = (client.bottom - client.top).max(0) as u32;
                let bgra = e.draw_gdi_bgra(client).expect("GDI TxDraw");
                let bmp_props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0 * s,
                    dpiY: 96.0 * s,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    colorContext: std::mem::ManuallyDrop::new(None),
                };
                let bmp = dc
                    .CreateBitmap(
                        D2D_SIZE_U {
                            width: bw,
                            height: bh,
                        },
                        Some(bgra.as_ptr().cast()),
                        bw * 4,
                        &bmp_props,
                    )
                    .expect("GDI bitmap");
                dc.SetTransform(&Matrix3x2::identity());
                let dest = rect_f(
                    client.left as f32 / s,
                    client.top as f32 / s,
                    bw as f32 / s,
                    bh as f32 / s,
                );
                dc.DrawBitmap(
                    &bmp,
                    Some(&dest),
                    1.0,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    None,
                    None,
                );
            } else {
                let k = richedit::target_scale(HWND::default(), s);
                dc.SetTransform(&Matrix3x2 {
                    M11: k,
                    M12: 0.0,
                    M21: 0.0,
                    M22: k,
                    M31: 0.0,
                    M32: 0.0,
                });
                assert!(e.draw(dc.as_raw(), client));
            }
            dc.SetTransform(&Matrix3x2::identity());
            dc.EndDraw(None, None).expect("EndDraw");
            dc.SetTarget(None);
            dc.SetDpi(96.0, 96.0);
            let read = dc
                .CreateBitmap(
                    size,
                    None,
                    0,
                    &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
                )
                .expect("read bitmap");
            read.CopyFromBitmap(
                Some(&D2D_POINT_2U { x: 0, y: 0 }),
                &target,
                Some(&D2D_RECT_U {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                }),
            )
            .expect("CopyFromBitmap");
            let mapped = read.Map(D2D1_MAP_OPTIONS_READ).expect("Map");
            let mut pixels = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                let row = std::slice::from_raw_parts(
                    mapped.bits.add((y * mapped.pitch) as usize),
                    (w * 4) as usize,
                );
                pixels.extend(row.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]));
            }
            read.Unmap().expect("Unmap");
            pixels
        }
    }

    fn make_input_with_family(
        surface: &Rc<Surface>,
        id: NodeId,
        font_family: &str,
        text: &str,
    ) -> (NshView, Rc<InputState>, InputConfig) {
        let view = NshView::new(id, nsh_core::ViewKind::Input);
        create(surface, &view);
        let input = input_of(&view).expect("input");
        let mut cfg = InputConfig {
            multiline: true,
            placeholder: "Placeholder".to_owned(),
            ..Default::default()
        };
        cfg.style.font_family = Some(nsh_core::FontFamily::new(font_family));
        cfg.style.font_size = Points(24.0);
        cfg.style.color = Color::BLACK;
        config(surface, &view, &cfg);
        content(
            &view,
            Bounds::new(Point::default(), Size::new(Points(340.0), Points(100.0))),
        );
        value(&view, text, 1, 0);
        (view, input, cfg)
    }

    /// An explicit opaque `selectionColor` turns acetate selection off, so
    /// RichEdit paints it as set instead of blending it toward the system
    /// window color; without one (or a transparent one, as OTP fields set)
    /// acetate keeps its default.
    #[test]
    fn an_explicit_selection_color_turns_acetate_selection_off() {
        use windows::Win32::UI::Controls::RichEdit::EM_GETEDITSTYLEEX;
        let surface = Surface::new(Default::default());
        let (view, input, mut cfg) = make_input_with_family(&surface, 505, "Segoe UI", "ab");
        let acetate_off = |input: &InputState| {
            editor(input).send(EM_GETEDITSTYLEEX, 0, 0).0.0 as u32 & SES_EX_NOACETATESELECTION != 0
        };
        assert!(!acetate_off(&input));

        cfg.selection_color = Some(Color(0x4772_b3ff));
        config(&surface, &view, &cfg);
        assert!(acetate_off(&input));

        cfg.selection_color = Some(Color(0x0000_0000));
        config(&surface, &view, &cfg);
        assert!(!acetate_off(&input));

        cfg.selection_color = None;
        config(&surface, &view, &cfg);
        assert!(!acetate_off(&input));
    }

    /// What RichEdit draws for selected text: the field's own pair, exactly,
    /// and the system's while a contrast theme is on, by the real setting
    /// again once Windows tells of a change.
    #[test]
    fn an_explicit_selection_color_draws_as_set_until_a_contrast_theme() {
        use windows::Win32::Graphics::Gdi::{COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, GetSysColor};
        let surface = Surface::new(Default::default());
        let (view, input, mut cfg) = make_input_with_family(&surface, 507, "Segoe UI", "MMMM");
        cfg.style.font_size = Points(48.0);
        cfg.style.color = Color(0xf5f3_ffff);
        cfg.selection_color = Some(Color(0x6659_e9ff));
        config(&surface, &view, &cfg);
        focus_editor(&input);
        set_selection(&view, 0, 4);
        // The selection's fill, its commonest color, and whether the ink shows on it.
        let drawn = |ink: COLORREF| {
            let pixels = render_pixels(&input);
            let mut counts = std::collections::HashMap::new();
            for p in pixels.iter().filter(|p| p[3] == 255) {
                *counts.entry([p[2], p[1], p[0]]).or_insert(0) += 1;
            }
            let near = |p: &[u8; 3]| {
                let ink = ink.0.to_le_bytes();
                p.iter().zip(ink).all(|(&a, b)| a.abs_diff(b) <= 8)
            };
            let inked = counts.keys().any(near);
            let fill = counts
                .into_iter()
                .max_by_key(|&(_, n)| n)
                .expect("a selection")
                .0;
            (
                COLORREF(u32::from_le_bytes([fill[0], fill[1], fill[2], 0])),
                inked,
            )
        };
        let ink = colorref(cfg.style.color);
        let own = (colorref(Color(0x6659_e9ff)), true);
        let real = crate::system::high_contrast();
        crate::system::simulate_high_contrast(false);
        assert_eq!(drawn(ink), own);

        crate::system::simulate_high_contrast(true);
        // SAFETY: plain queries.
        let (back, text) = unsafe {
            (
                GetSysColor(COLOR_HIGHLIGHT),
                GetSysColor(COLOR_HIGHLIGHTTEXT),
            )
        };
        let system = (COLORREF(back), true);
        assert_eq!(drawn(COLORREF(text)), system);

        crate::system::simulate_high_contrast(!real);
        crate::system::settings_changed(&surface);
        let (ink, pair) = if real {
            (COLORREF(text), system)
        } else {
            (ink, own)
        };
        assert_eq!(drawn(ink), pair);
    }

    #[test]
    fn families() {
        assert_eq!(family(Some("ui-monospace")), "Consolas");
        assert_eq!(family(Some("'No Such Family', serif")), "Times New Roman");
        assert_eq!(family(Some("'Segoe UI', serif")), "Segoe UI");
        assert_eq!(family(Some("serif")), "Times New Roman");
        assert_eq!(family(Some("SF Mono, monospace")), "Consolas");
        assert_eq!(family(Some("Menlo")), "Consolas");
        assert!(!family(None).is_empty());
    }

    #[test]
    fn face_name_respects_limit_without_splitting_surrogates() {
        let mut buf = [0xFFFFu16; 32];
        // 30 ASCII units + a 2-unit emoji (total 32): the emoji must be omitted
        // rather than leaving an unpaired high surrogate at index 30.
        let long = format!("{}😀", "a".repeat(30));
        copy_face_name(&mut buf, &long);
        assert_eq!(buf[30], 0);
        assert_eq!(buf[31], 0);
        assert_eq!(String::from_utf16(&buf[..30]).unwrap(), "a".repeat(30));

        // 31 ASCII units fit exactly with NUL at index 31.
        copy_face_name(&mut buf, &"b".repeat(40));
        assert_eq!(buf[31], 0);
        assert_eq!(String::from_utf16(&buf[..31]).unwrap(), "b".repeat(31));
    }

    #[test]
    fn family_stacks_and_aliases_resolve_and_render_in_richedit() {
        let surface = Surface::new(Default::default());
        let (_, fallback, _) = make_input_with_family(
            &surface,
            101,
            "No Such Family, Consolas, monospace",
            "Il1 0O",
        );
        let (_, consolas, _) = make_input_with_family(&surface, 102, "Consolas", "Il1 0O");
        let (_, segoe, _) = make_input_with_family(&surface, 103, "Segoe UI", "Il1 0O");
        let (_, alias_stack, _) =
            make_input_with_family(&surface, 104, "SF Mono, monospace", "Il1 0O");
        let (_, alias_only, _) =
            make_input_with_family(&surface, 105, "No Such Family, SF Mono", "Il1 0O");
        let (_, quoted_comma, _) =
            make_input_with_family(&surface, 106, "'ACME, Inc', Consolas", "Il1 0O");
        let (_, missing_only, _) =
            make_input_with_family(&surface, 107, "No Such Family", "Il1 0O");

        assert_eq!(face_name(&fallback), "Consolas");
        assert_eq!(format_family(&fallback), "Consolas");
        assert_eq!(face_name(&alias_stack), "Consolas");
        assert_eq!(format_family(&alias_stack), "Consolas");
        assert_eq!(face_name(&alias_only), "Consolas");
        assert_eq!(format_family(&alias_only), "Consolas");
        assert_eq!(face_name(&quoted_comma), "Consolas");
        assert_eq!(format_family(&quoted_comma), "Consolas");
        assert_eq!(face_name(&missing_only), &*crate::text::ui_family());

        let (fallback_px, fallback_ink) = render_input(&fallback);
        let (consolas_px, consolas_ink) = render_input(&consolas);
        let (segoe_px, _) = render_input(&segoe);
        let (alias_px, _) = render_input(&alias_only);
        assert!(fallback_ink.is_some(), "fallback input drew no ink");
        assert_eq!(fallback_ink, consolas_ink);
        assert_eq!(fallback_px, consolas_px);
        assert_eq!(alias_px, consolas_px);
        assert_ne!(
            fallback_px, segoe_px,
            "fallback stack rendered as Segoe UI instead of Consolas"
        );
    }

    #[test]
    fn registered_font_resolves_and_renders_after_input_creation() {
        use nsh_core::TextEngine;

        let _fonts = crate::text::tests::REGISTERING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let surface = Surface::new(Default::default());
        let (view, input, cfg) =
            make_input_with_family(&surface, 201, "PacifInp, Consolas, monospace", "gpMM");
        let (_, segoe, _) = make_input_with_family(&surface, 202, "Segoe UI", "gpMM");

        // Before registration: falls back to Consolas and caches DirectWrite format.
        assert!(!input.use_gdi.get());
        assert_eq!(face_name(&input), "Consolas");
        assert_eq!(format_family(&input), "Consolas");
        let line_height_before = input.line_height();
        let _ = input.placeholder_layout();
        let (pixels_before, ink_before) = render_input(&input);
        assert!(ink_before.is_some());

        // Register the custom font after the input was already created and configured.
        let font_data = renamed_pacifico("PacifInp");
        crate::text::DWriteTextEngine::default()
            .register_font(&font_data)
            .expect("register custom font");

        // Core::fonts_changed() re-sends the same InputConfig to the platform.
        config(&surface, &view, &cfg);

        assert!(
            input.use_gdi.get(),
            "custom font should switch RichEdit to GDI mode"
        );
        assert_eq!(
            input.text(),
            "gpMM",
            "switching RichEdit mode must preserve held text"
        );
        assert_eq!(face_name(&input), "PacifInp");
        assert_eq!(format_family(&input), "PacifInp");
        let line_height_after = input.line_height();
        // Pacifico is over 1.5 ems tall (at 24 pt, > 36 pt), much taller than Consolas.
        assert!(
            line_height_after > 36.0 && line_height_after > line_height_before + 4.0,
            "DirectWrite format did not switch to registered font: before={line_height_before}, after={line_height_after}"
        );

        let (pixels_after, ink_after) = render_input(&input);
        let (segoe_pixels, ink_segoe) = render_input(&segoe);
        // Also compare against RichEdit's own raw fallback for an unregistered
        // face name (both D2D and GDI), proving AddFontMemResourceEx actually
        // resolved the custom font rather than hitting default font substitution.
        let (_, raw_missing, _) = make_input_with_family(&surface, 203, "Segoe UI", "gpMM");
        raw_missing.with_editor(|e| {
            e.update(
                |p| copy_face_name(&mut p.char_format.Base.szFaceName, "UnregFont"),
                TXTBIT_CHARFORMATCHANGE,
            );
        });
        let (unreg_pixels, ink_unreg) = render_input(&raw_missing);
        assert!(ink_after.is_some(), "custom font input drew no ink");
        assert_ne!(
            pixels_after, pixels_before,
            "RichEdit did not render with the registered font (matched pre-registration Consolas): before={ink_before:?}, after={ink_after:?}"
        );
        assert_ne!(
            pixels_after, segoe_pixels,
            "RichEdit fell back to Segoe UI instead of the registered font: segoe={ink_segoe:?}, after={ink_after:?}"
        );
        assert_ne!(
            pixels_after, unreg_pixels,
            "RichEdit fell back to its unknown-font default instead of the registered font: unreg={ink_unreg:?}, after={ink_after:?}"
        );
        let (_, t, _, b) = ink_after.expect("custom ink");
        let (_, ut, _, ub) = ink_unreg.expect("unregistered ink");
        let custom_h = b - t;
        let unreg_h = ub - ut;
        // Pacifico's cursive glyphs are substantially taller than Windows'
        // default fallback font at 24 pt (~30 px vs ~18 px).
        assert!(
            custom_h > unreg_h + 6,
            "custom ink height did not reflect Pacifico's taller glyphs: after={ink_after:?}, unreg={ink_unreg:?}"
        );

        // Verify dark-mode white text also recovers non-empty alpha via dual-pass matting.
        let mut white_cfg = cfg.clone();
        white_cfg.style.color = Color::rgba(255, 255, 255, 255);
        config(&surface, &view, &white_cfg);
        let (_, white_ink) = render_input(&input);
        assert_eq!(
            white_ink, ink_after,
            "white custom-font text ink bounds differed from black"
        );

        // Switching back to a system font restores D2D mode and preserves text.
        let mut sys_cfg = cfg.clone();
        sys_cfg.style.font_family = Some(nsh_core::FontFamily::new("Consolas"));
        config(&surface, &view, &sys_cfg);
        assert!(!input.use_gdi.get());
        assert_eq!(input.text(), "gpMM");
        assert_eq!(face_name(&input), "Consolas");
    }

    #[test]
    fn returns() {
        use SubmitBehavior::*;
        let none = Modifiers::default();
        let shift = Modifiers {
            shift: true,
            ..none
        };
        let alt = Modifiers { alt: true, ..none };
        let ctrl = Modifiers { ctrl: true, ..none };
        // A single line always submits.
        assert_eq!(return_key(BlurAndSubmit, false, none), Some(true));
        assert_eq!(return_key(Submit, false, shift), Some(false));
        // Several lines: as `submitBehavior` says; Shift and Alt break the
        // line.
        assert_eq!(return_key(Newline, true, none), None);
        assert_eq!(return_key(Submit, true, none), Some(false));
        assert_eq!(return_key(BlurAndSubmit, true, ctrl), Some(true));
        assert_eq!(return_key(Submit, true, shift), None);
        assert_eq!(return_key(BlurAndSubmit, true, alt), None);
    }

    #[test]
    fn colors() {
        assert_eq!(
            colorref(Color::rgba(0x11, 0x22, 0x33, 0xff)),
            COLORREF(0x332211)
        );
        // A COLORREF has no alpha: transparent comes out black, so the
        // drawing takes the alpha apart.
        assert_eq!(colorref(Color::rgba(0, 0, 0, 0)), COLORREF(0));
        assert_eq!(alpha(Color::rgba(0, 0, 0, 0)), 0.0);
        assert_eq!(alpha(Color::rgba(0x11, 0x22, 0x33, 0xff)), 1.0);
        assert!((alpha(Color::rgba(0, 0, 0, 0x80)) - 0.502).abs() < 0.001);
    }

    #[test]
    fn mouse_positions() {
        assert_eq!(mouse_lparam(3, 4), 0x0004_0003);
        // Negative coordinates are signed words.
        assert_eq!(mouse_lparam(-1, 0) & 0xffff, 0xffff);
    }

    #[test]
    fn bits() {
        let mut c = InputConfig {
            editable: true,
            ..Default::default()
        };
        assert_eq!(base_bits(&c) & TXTBIT_MULTILINE, 0);
        c.multiline = true;
        c.secure = true;
        c.editable = false;
        let b = base_bits(&c);
        assert_ne!(b & TXTBIT_WORDWRAP, 0);
        assert_ne!(b & TXTBIT_USEPASSWORD, 0);
        assert_ne!(b & TXTBIT_READONLY, 0);
        assert_ne!(b & TXTBIT_D2DDWRITE, 0);
    }

    /// A selection JS sets with a value the field drops as stale (the user
    /// typed since JS saw the text) is dropped with it: its offsets are for
    /// JS's text, and the caret stays where the typing left it.
    #[test]
    fn a_selection_set_with_a_stale_value_is_dropped() {
        use nsh_core::{Command, MountItem};
        let surface = Surface::new(Default::default());
        let apply = |items: &[MountItem]| {
            let mut m = surface.mounter.borrow_mut();
            for item in items {
                m.apply(&surface, item);
            }
            m.end_batch(&surface);
        };
        apply(&[
            MountItem::Create {
                id: 30,
                kind: nsh_core::ViewKind::Input,
            },
            MountItem::Insert {
                parent: nsh_core::ROOT_ID,
                child: 30,
                before: None,
            },
            MountItem::Input {
                id: 30,
                config: Box::default(),
            },
            MountItem::InputContent {
                id: 30,
                content: Bounds::new(Point::default(), Size::new(Points(200.0), Points(40.0))),
            },
            MountItem::InputValue {
                id: 30,
                text: "a".into(),
                count: 0,
                stamp: 0,
                stage: None,
            },
        ]);
        let view = surface.mounter.borrow().views.get(30).unwrap();
        let input = input_of(&view).unwrap();
        focus(&view);
        // The user types "b" before JS's answer to "a" comes.
        char_input(&surface, "b");
        assert_eq!(input.text(), "ab");
        apply(&[
            MountItem::InputValue {
                id: 30,
                text: "A".into(),
                count: 0,
                stamp: 0,
                stage: None,
            },
            MountItem::Command {
                id: 30,
                command: Command::SetSelection { start: 1, end: 1 },
            },
        ]);
        assert_eq!(input.text(), "ab", "the stale value is dropped");
        assert_eq!(
            input.selection(),
            (2, 2),
            "the caret stays after the typing"
        );
        // A selection on its own still applies.
        apply(&[MountItem::Command {
            id: 30,
            command: Command::SetSelection { start: 1, end: 1 },
        }]);
        assert_eq!(input.selection(), (1, 1));
        // The focus map outlives the test: it must not hold the view.
        blur_all(&surface);
    }

    /// Closing a window frees the text services of the field in it, the
    /// focused one too, though the RichEdit library stays loaded.
    #[test]
    fn a_closed_windows_focused_field_is_released() {
        use nsh_core::{
            Command, MountItem, ViewKind,
            desktop::{DesktopCommand, OpenWindow, WindowAttributes, WindowKind, WindowOptions},
        };
        let app = crate::app::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let apply = |items: &[MountItem]| {
            let mut m = surface.mounter.borrow_mut();
            for item in items {
                m.apply(surface, item);
            }
            m.end_batch(surface);
        };
        let mut open = OpenWindow::default();
        open.options = WindowOptions::new("closing");
        open.options.attributes = WindowAttributes::for_kind(WindowKind::Normal);
        apply(&[
            MountItem::Create {
                id: 40,
                kind: ViewKind::Modal,
            },
            MountItem::Insert {
                parent: nsh_core::ROOT_ID,
                child: 40,
                before: None,
            },
            MountItem::Command {
                id: 40,
                command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
            },
            MountItem::Create {
                id: 41,
                kind: ViewKind::Input,
            },
            MountItem::Insert {
                parent: 40,
                child: 41,
                before: None,
            },
            MountItem::Input {
                id: 41,
                config: Box::default(),
            },
            MountItem::InputContent {
                id: 41,
                content: Bounds::new(Point::default(), Size::new(Points(200.0), Points(40.0))),
            },
        ]);
        assert!(crate::app_window::is_window(surface, 40));
        let released = Rc::new(Cell::new(false));
        {
            let view = surface.mounter.borrow().views.get(41).unwrap();
            focus(&view);
            let input = input_of(&view).unwrap();
            assert!(input.focused.get());
            input.send(WM_CHAR, 'a' as usize, 1);
            assert_eq!(input.text(), "a");
            editor(&input).set_drop_probe(released.clone());
        }
        assert!(!released.get());

        apply(&[
            MountItem::Remove { id: 40 },
            MountItem::Delete { id: 41 },
            MountItem::Delete { id: 40 },
        ]);
        let closed = !crate::app_window::is_window(surface, 40);
        let freed = released.get();
        // SAFETY: the test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
        assert!(closed);
        assert!(freed, "nothing keeps a closed window's field");
    }

    #[test]
    fn input_clips_to_bounds_and_avoids_rerecord_on_scroll_and_blink() {
        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        let surface = Surface::new(Default::default());
        surface.resized((400, 200), 1.0);
        let (view, input, _) = make_input_with_family(&surface, 301, "Segoe UI", "Hello world");
        assert!(input.clips_to_bounds());
        view.insert_before(&surface.root, None);
        view.state_mut().frame = Bounds::new(
            Point::new(Points(10.0), Points(20.0)),
            Size::new(Points(340.0), Points(100.0)),
        );
        assert!(
            crate::render::drawn_area(&view).is_some(),
            "clipped input must participate in partial-damage tracking"
        );
        let target = crate::render::target_bitmap(&gfx.dc, (400, 200), 1.0).unwrap();
        let draw_once = || {
            crate::render::draw_into_for_test(&surface, &gfx, &target, 1.0).unwrap();
        };
        draw_once();
        assert_eq!(input.record_count.get(), 1);

        // Moving the view's origin (as happens on every parent scroll frame)
        // must reuse the cached command list without re-recording RichEdit.
        view.state_mut().frame.origin.y = Points(64.0);
        draw_once();
        assert_eq!(
            input.record_count.get(),
            1,
            "unfocused origin shift must not re-record RichEdit"
        );

        // Caret blink toggle does not dirty RichEdit's text command list
        // (even while focused).
        input.focused.set(true);
        draw_once();
        let after_focus = input.record_count.get();
        input.caret_on.set(false);
        draw_once();
        assert_eq!(input.record_count.get(), after_focus);
        input.caret_on.set(true);
        draw_once();
        assert_eq!(input.record_count.get(), after_focus);
        input.focused.set(false);

        // A root-level transform is reflected in `follow()` / `draw()` window
        // origins via `to_window()` so caret and IME coordinates stay aligned.
        surface
            .root
            .state_mut()
            .style
            .transform
            .push(nsh_core::TransformKind::TranslateX, 25.0);
        input.follow(&view);
        assert_eq!(
            input.origin.get(),
            (35, 64),
            "follow() must include root transform via to_window()"
        );
        surface.root.state_mut().style.transform = Default::default();
        input.follow(&view);

        // Editing the text marks RichEdit dirty and re-records once.
        value(&view, "Updated text", 2, 0);
        draw_once();
        assert_eq!(input.record_count.get(), after_focus + 1);

        // Resizing changes DrawnKey::size_px and re-records once.
        content(
            &view,
            Bounds::new(Point::default(), Size::new(Points(260.0), Points(100.0))),
        );
        draw_once();
        assert_eq!(input.record_count.get(), after_focus + 2);

        // Switching to secure mode immediately drops any cached plaintext
        // recording so a failed re-record can never replay plaintext.
        let mut secure_cfg = input.config.borrow().clone();
        secure_cfg.secure = true;
        config(&surface, &view, &secure_cfg);
        assert!(
            input.drawn.borrow().is_none(),
            "switching to secure mode must immediately drop cached plaintext"
        );
        draw_once();
        assert_eq!(input.record_count.get(), after_focus + 3);
    }

    #[test]
    fn zoomed_ancestor_scales_ime_caret_transform_and_round_trips() {
        use windows::Win32::{
            Foundation::POINT,
            Graphics::Gdi::ClientToScreen,
            UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP},
        };

        let surface = Surface::new(Default::default());
        surface.resized((800, 600), 1.0);

        // Build a 2× zoomed ScrollView ancestor containing an Input view at 96 DPI.
        let scroll = NshView::new(401, nsh_core::ViewKind::Scroll);
        scroll.state_mut().frame = Bounds::new(
            Point::new(Points(0.0), Points(0.0)),
            Size::new(Points(400.0), Points(300.0)),
        );
        {
            let mut st = scroll.state_mut();
            let s = st.scroll.as_mut().expect("scroll state");
            s.content = Size::new(Points(400.0), Points(300.0));
            s.behavior.min_zoom = 0.5;
            s.behavior.max_zoom = 4.0;
            s.zoom = 2.0;
        }
        scroll.insert_before(&surface.root, None);

        let view = NshView::new(402, nsh_core::ViewKind::Input);
        view.state_mut().frame = Bounds::new(
            Point::new(Points(10.0), Points(20.0)),
            Size::new(Points(200.0), Points(40.0)),
        );
        view.insert_before(&scroll, None);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        config(&surface, &view, &InputConfig::default());
        content(
            &view,
            Bounds::new(Point::default(), Size::new(Points(200.0), Points(40.0))),
        );
        input.follow(&view);

        let (ox, oy) = input.origin.get();
        let expected_origin = view
            .to_window()
            .and_then(|m| m.map(0.0, 0.0))
            .map(|(x, y)| (x.round() as i32, y.round() as i32))
            .expect("zoomed origin");
        assert_eq!((ox, oy), expected_origin);

        // Caret 50 DIP from field origin in RichEdit client space must map 100 px
        // from field origin in window and screen space, and round-trip cleanly.
        let caret_re = POINT { x: ox + 50, y: oy };
        let mapped_win = {
            let e = editor(&input);
            let win = e
                .client_transform()
                .client_to_window(caret_re)
                .expect("window point");
            assert_eq!(win, POINT { x: ox + 100, y: oy });
            assert_eq!(e.client_transform().window_to_client(win), Some(caret_re));
            win
        };

        // Exercise real Win32 `ClientToScreen` / `ScreenToClient` via `tx_client_to_screen`
        // and `tx_screen_to_client` against a live HWND.
        // SAFETY: creates and destroys a hidden popup window on this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::w!("STATIC"),
                windows::core::w!(""),
                WS_POPUP,
                140,
                90,
                400,
                300,
                None,
                None,
                None,
                None,
            )
            .expect("test hwnd")
        };
        let mut win_scr = POINT::default();
        // SAFETY: live window handle and valid out point.
        assert!(unsafe { ClientToScreen(hwnd, &mut win_scr) }.as_bool());
        {
            let e = editor(&input);
            e.show_in(hwnd);
            let scr = e
                .host_client_to_screen(caret_re)
                .expect("tx_client_to_screen");
            assert_eq!(
                scr,
                POINT {
                    x: win_scr.x + mapped_win.x,
                    y: win_scr.y + mapped_win.y,
                }
            );
            assert_eq!(e.host_screen_to_client(scr), Some(caret_re));
        }

        // CSS `scale(2.0)` on an ancestor also updates transform through `draw()`.
        scroll.state_mut().scroll.as_mut().expect("scroll").zoom = 1.0;
        {
            let mut st = scroll.state_mut();
            st.style.transform_origin = nsh_core::TransformOrigin {
                x: nsh_core::geometry::DefiniteLength::Absolute(
                    nsh_core::geometry::AbsoluteLength::Points(Points::ZERO),
                ),
                y: nsh_core::geometry::DefiniteLength::Absolute(
                    nsh_core::geometry::AbsoluteLength::Points(Points::ZERO),
                ),
                z: Points::ZERO,
            };
            st.style.transform.push(nsh_core::TransformKind::Scale, 2.0);
        }
        if let Ok(gfx) = crate::gfx::get() {
            let target = crate::render::target_bitmap(&gfx.dc, (800, 600), 1.0).unwrap();
            crate::render::draw_into_for_test(&surface, &gfx, &target, 1.0).unwrap();
        } else {
            input.follow(&view);
        }
        let (ox2, oy2) = input.origin.get();
        assert_eq!((ox2, oy2), (20, 40));
        {
            let e = editor(&input);
            let caret2 = POINT {
                x: ox2 + 50,
                y: oy2,
            };
            let win2 = e
                .client_transform()
                .client_to_window(caret2)
                .expect("css scale forward");
            assert_eq!(
                win2,
                POINT {
                    x: ox2 + 100,
                    y: oy2
                }
            );
            assert_eq!(e.client_transform().window_to_client(win2), Some(caret2));
        }

        // Singular zero-scale ancestor degrades safely without NaN / div-by-zero.
        {
            let mut st = scroll.state_mut();
            st.style.transform = Default::default();
            st.style.transform.push(nsh_core::TransformKind::Scale, 0.0);
        }
        input.follow(&view);
        {
            let e = editor(&input);
            let (ox0, oy0) = input.origin.get();
            let mapped0 = e
                .client_transform()
                .client_to_window(POINT {
                    x: ox0 + 50,
                    y: oy0,
                })
                .expect("zero-scale forward stays finite");
            assert_eq!(mapped0, POINT { x: ox0, y: oy0 });
            assert_eq!(e.client_transform().window_to_client(mapped0), None);
        }

        // Unzoomed (1.0×) collapses back to Identity for bit-for-bit preservation.
        scroll.state_mut().style.transform = Default::default();
        input.follow(&view);
        assert_eq!(
            editor(&input).client_transform(),
            richedit::ClientTransform::Identity
        );

        // SAFETY: destroys the test window we created above.
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    #[test]
    fn synchronous_host_composition_defers_backend_switch_before_timer() {
        let surface = Surface::new(Default::default());
        let (view, input, cfg) = make_input_with_family(&surface, 501, "Segoe UI", "hello world");
        // Start in GDI mode so switching back to system Segoe UI (`gdi_custom == false`)
        // requests a backend switch without modifying global `font_generation`.
        input.ensure_editor_mode(true);
        assert!(input.use_gdi.get());
        assert!(editor(&input).try_set_selection(2, 7));
        editor(&input).take_notes();
        let original_host = editor(&input).host_ptr();

        // Simulate TSF `EN_STARTCOMPOSITION` recorded synchronously by the RichEdit
        // host BEFORE the `NOTES_LATER` timer has run `process()`.
        input.with_editor(Editor::start_composition);
        assert!(input.composing.get().is_none());
        assert_eq!(input.with_editor(Editor::is_composing), Some(true));

        // A queued font configuration arriving before `process()` MUST defer via
        // `pending_gdi` and keep the live editor (and its TSF composition) intact.
        config(&surface, &view, &cfg);
        assert_eq!(
            editor(&input).host_ptr(),
            original_host,
            "synchronous host composition must block editor replacement"
        );
        assert!(input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), Some(false));
        assert_eq!(input.text(), "hello world");
        assert_eq!(input.selection(), (2, 7));

        // Delivering `EN_STARTCOMPOSITION` through `process()` keeps the switch deferred.
        process(&surface, &view, &input);
        assert!(input.composing.get().is_some());
        assert_eq!(editor(&input).host_ptr(), original_host);
        assert_eq!(input.pending_gdi.get(), Some(false));

        // Once composition ends, `process()` reconciles the pending switch cleanly.
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert!(!input.is_composing());
        assert!(!input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), None);
        assert_ne!(editor(&input).host_ptr(), original_host);
        assert_eq!(input.text(), "hello world");
        assert_eq!(input.selection(), (2, 7));
    }

    #[test]
    fn failed_composition_end_migration_preserves_pending_gdi_until_retry_succeeds() {
        // It needs `font_generation` unchanged, which a registering test bumps.
        let _fonts = crate::text::tests::REGISTERING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let surface = Surface::new(Default::default());
        surface.resized((400, 200), 1.0);
        let (view, input, cfg) = make_input_with_family(&surface, 502, "Segoe UI", "alpha beta");
        view.insert_before(&surface.root, None);
        view.state_mut().frame = Bounds::new(
            Point::new(Points(10.0), Points(20.0)),
            Size::new(Points(340.0), Points(100.0)),
        );

        // Start in GDI mode; `cfg` resolves to system Segoe UI (`gdi_custom == false`)
        // with unchanged `font_generation`.
        input.ensure_editor_mode(true);
        assert!(input.use_gdi.get());
        assert!(editor(&input).try_set_selection(1, 5));
        editor(&input).take_notes();
        let original_host = editor(&input).host_ptr();
        let gen_before = crate::text::font_generation();

        // Request font switch during active composition.
        input.with_editor(Editor::start_composition);
        process(&surface, &view, &input);
        config(&surface, &view, &cfg);
        assert_eq!(input.pending_gdi.get(), Some(false));
        assert_eq!(editor(&input).host_ptr(), original_host);

        // Composition ends, but the first migration attempt fails transiently on `TxSetText`.
        richedit::fail_next_set_text();
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);

        assert_eq!(
            crate::text::font_generation(),
            gen_before,
            "test requires unchanged font_generation"
        );
        assert_eq!(
            editor(&input).host_ptr(),
            original_host,
            "failed migration must keep original editor"
        );
        assert!(input.use_gdi.get());
        assert_eq!(
            input.pending_gdi.get(),
            Some(false),
            "pending_gdi must NOT be cleared on failed migration"
        );
        assert_eq!(input.text(), "alpha beta");
        assert_eq!(input.selection(), (1, 5));

        // Next safe point (`draw()` when gfx is available, else `process()`) retries
        // without another `config()` or `font_generation` bump, succeeds, and clears `pending_gdi`.
        if let Ok(gfx) = crate::gfx::get() {
            let target = crate::render::target_bitmap(&gfx.dc, (400, 200), 1.0).unwrap();
            crate::render::draw_into_for_test(&surface, &gfx, &target, 1.0).unwrap();
        } else {
            process(&surface, &view, &input);
        }
        assert!(!input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), None);
        assert_ne!(editor(&input).host_ptr(), original_host);
        assert_eq!(input.text(), "alpha beta");
        assert_eq!(input.selection(), (1, 5));
    }

    #[test]
    fn migration_is_transactional_for_text_and_selection() {
        let surface = Surface::new(Default::default());
        let (_, input, _) = make_input_with_family(&surface, 503, "Segoe UI", "first\nsecond");
        assert!(!input.use_gdi.get());
        assert!(editor(&input).try_set_selection(2, 9));
        assert_eq!(input.selection(), (2, 9));
        let original_host = editor(&input).host_ptr();

        // 1. Source `TxGetText` failure keeps original editor, text, selection, and retry intent.
        editor(&input).fail_next_get_text();
        input.ensure_editor_mode(true);
        assert_eq!(editor(&input).host_ptr(), original_host);
        assert!(!input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), Some(true));
        assert_eq!(input.text(), "first\nsecond");
        assert_eq!(input.selection(), (2, 9));

        // 2. Source `EM_EXGETSEL` failure (after `TxGetText` succeeds) keeps original editor intact.
        editor(&input).fail_next_get_selection();
        input.ensure_editor_mode(true);
        assert_eq!(editor(&input).host_ptr(), original_host);
        assert!(!input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), Some(true));
        assert_eq!(input.text(), "first\nsecond");
        assert_eq!(input.selection(), (2, 9));

        // 3. Destination `TxSetText` failure keeps original editor intact.
        richedit::fail_next_set_text();
        input.ensure_editor_mode(true);
        assert_eq!(editor(&input).host_ptr(), original_host);
        assert!(!input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), Some(true));
        assert_eq!(input.text(), "first\nsecond");
        assert_eq!(input.selection(), (2, 9));

        // 4. Destination `EM_EXSETSEL` failure (after `TxSetText` succeeds) keeps original editor intact.
        richedit::fail_next_set_selection();
        input.ensure_editor_mode(true);
        assert_eq!(editor(&input).host_ptr(), original_host);
        assert!(!input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), Some(true));
        assert_eq!(input.text(), "first\nsecond");
        assert_eq!(input.selection(), (2, 9));

        // 5. Cancelling back to the current mode clears `pending_gdi`.
        input.ensure_editor_mode(false);
        assert_eq!(editor(&input).host_ptr(), original_host);
        assert_eq!(input.pending_gdi.get(), None);

        // 6. Unobstructed migration succeeds and preserves both text and selection.
        input.ensure_editor_mode(true);
        assert_ne!(editor(&input).host_ptr(), original_host);
        assert!(input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), None);
        assert_eq!(input.text(), "first\nsecond");
        assert_eq!(input.selection(), (2, 9));
    }

    #[test]
    fn committed_tsf_edit_before_notes_timer_emits_change_text_before_font_migration() {
        let surface = Surface::new(Default::default());
        surface.record_events();
        surface.resized((400, 200), 1.0);
        let (view, input, cfg) = make_input_with_family(&surface, 504, "Segoe UI", "ab");
        view.insert_before(&surface.root, None);
        view.state_mut().frame = Bounds::new(
            Point::new(Points(10.0), Points(20.0)),
            Size::new(Points(340.0), Points(100.0)),
        );
        view.state_mut()
            .events
            .set(EventKind::CompositionChange, true);

        // Start in GDI mode so switching back to system Segoe UI (`gdi_custom == false`)
        // requests a backend switch.
        input.ensure_editor_mode(true);
        assert!(input.use_gdi.get());
        input.send(EM_SETSEL, 1, 1);
        editor(&input).take_notes();
        surface.take_events();
        let original_host = editor(&input).host_ptr();
        let host_dropped = Rc::new(Cell::new(false));
        editor(&input).set_drop_probe(host_dropped.clone());

        // Start composition, queue a font switch, commit text, and end composition —
        // all BEFORE the deferred `NOTES_LATER` timer runs `timer_proc`.
        input.with_editor(Editor::start_composition);
        config(&surface, &view, &cfg);
        assert_eq!(input.pending_gdi.get(), Some(false));
        assert_eq!(editor(&input).host_ptr(), original_host);
        replace_selection(&input, "你");
        input.with_editor(Editor::end_composition);
        assert!(!input.is_composing());
        assert_eq!(
            input.with_editor(Editor::has_pending_edit_notes),
            Some(true),
            "committed edit before timer must hold pending edit notes"
        );

        // Normal Win32 ordering: a paint arrives before the `NOTES_LATER` timer.
        // Migration MUST defer so the source editor and its pending edit notes
        // are not dropped before `ChangeText` is reported.
        if let Ok(gfx) = crate::gfx::get() {
            let target = crate::render::target_bitmap(&gfx.dc, (400, 200), 1.0).unwrap();
            crate::render::draw_into_for_test(&surface, &gfx, &target, 1.0).unwrap();
        } else {
            input.ensure_editor_mode(false);
        }
        assert_eq!(
            editor(&input).host_ptr(),
            original_host,
            "pre-timer paint must not migrate away before ChangeText is delivered"
        );
        assert!(input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), Some(false));
        assert!(!host_dropped.get());
        assert!(surface.take_events().is_empty());

        // Dispatch through the REAL `richedit::timer_proc` entry (not calling
        // `process()` directly): `timer_proc` must keep the old `Host` and its
        // running `after_timer` closure alive across editor replacement, emit
        // exactly one `ChangeText` with the committed value, complete the
        // pending font switch, and release the old `Host` only after return.
        let fired = richedit::fire_notes_timer_for_host(original_host);
        assert!(fired, "expected scheduled NOTES_LATER timer to fire");
        assert!(
            host_dropped.get(),
            "old host must be freed cleanly once timer_proc drops its HostRef"
        );
        let events = surface.take_events();
        let changes: Vec<_> = events
            .iter()
            .filter(|(_, kind, _)| *kind == EventKind::ChangeText)
            .collect();
        assert_eq!(
            changes,
            vec![&(
                view.id(),
                EventKind::ChangeText,
                EventPayload::Text {
                    text: "a你b".into(),
                    count: 1,
                    stamp: 0,
                    splice: None,
                },
            )]
        );
        assert!(!input.use_gdi.get());
        assert_eq!(input.pending_gdi.get(), None);
        assert_ne!(editor(&input).host_ptr(), original_host);
        assert_eq!(input.text(), "a你b");
    }

    #[test]
    fn projected_ancestor_paint_preserves_ime_coordinates_in_both_directions() {
        use windows::Win32::{
            Foundation::POINT,
            Graphics::Gdi::ClientToScreen,
            UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP},
        };

        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        let surface = Surface::new(Default::default());
        surface.resized((400, 300), 1.0);

        // Ancestor with CSS `perspective(400px) rotateY(30deg)` triggers `draw_projected`.
        let card = NshView::new(505, nsh_core::ViewKind::View);
        card.insert_before(&surface.root, None);
        {
            let mut st = card.state_mut();
            st.frame = Bounds::new(
                Point::new(Points(40.0), Points(30.0)),
                Size::new(Points(240.0), Points(120.0)),
            );
            st.style.transform_origin = nsh_core::TransformOrigin {
                x: nsh_core::geometry::DefiniteLength::Absolute(
                    nsh_core::geometry::AbsoluteLength::Points(Points(120.0)),
                ),
                y: nsh_core::geometry::DefiniteLength::Absolute(
                    nsh_core::geometry::AbsoluteLength::Points(Points(60.0)),
                ),
                z: Points::ZERO,
            };
            st.style
                .transform
                .push(nsh_core::TransformKind::Perspective, 400.0);
            st.style
                .transform
                .push(nsh_core::TransformKind::RotateY, 30.0);
        }

        let (view, input, _) = make_input_with_family(&surface, 506, "Segoe UI", "projected");
        view.insert_before(&card, None);
        view.state_mut().frame = Bounds::new(
            Point::new(Points(20.0), Points(25.0)),
            Size::new(Points(180.0), Points(40.0)),
        );
        focus(&view);

        // Verify the ancestor produces a genuine non-affine projective matrix.
        let content = content_rect(&view, &input);
        let projected_m = crate::geom::Mat4::new()
            .translate(content.origin.x.0, content.origin.y.0)
            .then(&view.to_window().expect("attached to root"));
        assert!(!projected_m.is_affine(), "expected projective transform");

        // Paint through the real renderer (entering `draw_projected`).
        let target = crate::render::target_bitmap(&gfx.dc, (400, 300), 1.0).unwrap();
        crate::render::draw_into_for_test(&surface, &gfx, &target, 1.0).unwrap();

        // After painting, RichEdit's installed transform must STILL match the projected
        // ancestor (not the flattened offscreen matrix), in BOTH coordinate directions.
        // SAFETY: creates and destroys a hidden popup window on this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::w!("STATIC"),
                windows::core::w!(""),
                WS_POPUP,
                120,
                80,
                400,
                300,
                None,
                None,
                None,
                None,
            )
            .expect("test hwnd")
        };
        let mut win_scr = POINT::default();
        // SAFETY: live window handle and valid out point.
        assert!(unsafe { ClientToScreen(hwnd, &mut win_scr) }.as_bool());
        {
            let e = editor(&input);
            e.show_in(hwnd);
            let (ox, oy) = input.origin.get();
            // Sample a caret offset 160 DIP inside the field (away from the
            // card's rotateY center axis so perspective shifts x meaningfully).
            let caret_re = POINT {
                x: ox + 160,
                y: oy + 12,
            };
            let (exp_x, exp_y) = projected_m.map(160.0, 12.0).expect("projected point");
            let flat_x = ox + 160;
            assert!(
                (exp_x.round() as i32 - flat_x).abs() >= 5,
                "projected x ({exp_x}) must differ meaningfully from flat x ({flat_x})"
            );

            let scr = e
                .host_client_to_screen(caret_re)
                .expect("tx_client_to_screen");
            assert_eq!(
                scr,
                POINT {
                    x: win_scr.x + exp_x.round() as i32,
                    y: win_scr.y + exp_y.round() as i32,
                },
                "tx_client_to_screen must preserve projected coordinates after paint"
            );

            let back = e.host_screen_to_client(scr).expect("tx_screen_to_client");
            assert!(
                (back.x - caret_re.x).abs() <= 1 && (back.y - caret_re.y).abs() <= 1,
                "tx_screen_to_client must invert projected screen coords (got {back:?}, expected {caret_re:?})"
            );
        }
        // SAFETY: destroys the window created above.
        let _ = unsafe { DestroyWindow(hwnd) };
        blur(&view);
    }

    /// #3956: a system message font set to GB2312 (noMeiryoUI with a Chinese
    /// UI font) made Consolas inputs draw in another font. The input sets
    /// `ANSI_CHARSET` itself, so the system's character set never applies.
    #[test]
    fn latin_face_ignores_a_cjk_system_charset() {
        use windows::Win32::{
            Graphics::Gdi::GB2312_CHARSET,
            UI::Controls::RichEdit::{CHARFORMAT2W, EM_GETCHARFORMAT, SCF_SELECTION},
        };
        let surface = Surface::new(Default::default());
        let (_, plain, _) = make_input_with_family(&surface, 3956, "Consolas", "Il1 0O");
        let (_, input, _) = make_input_with_family(&surface, 3957, "Consolas", "Il1 0O");
        let (expected, _) = render_input(&plain);

        // What RichEdit took from such a system without a character set.
        input.with_editor(|e| {
            e.update(
                |p| {
                    p.char_format.Base.dwMask |= CFM_CHARSET;
                    p.char_format.Base.bCharSet = GB2312_CHARSET;
                },
                TXTBIT_CHARFORMATCHANGE,
            );
        });
        assert_ne!(
            render_input(&input).0,
            expected,
            "GB2312 no longer changes how Consolas draws; the test proves nothing"
        );

        input.apply_formats();
        let mut cf = CHARFORMAT2W::default();
        cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
        input.send(
            EM_GETCHARFORMAT,
            SCF_SELECTION as usize,
            &mut cf as *mut _ as isize,
        );
        assert_eq!(cf.Base.bCharSet, ANSI_CHARSET);
        assert_eq!(
            render_input(&input).0,
            expected,
            "Consolas drew in another font"
        );

        // Chinese still falls back to a font that has it.
        let (_, cjk, _) = make_input_with_family(&surface, 3958, "Consolas", "中文");
        assert!(render_input(&cjk).1.is_some(), "Chinese drew no ink");
    }

    /// #3956: under a Chinese keyboard layout (Microsoft Pinyin, typing
    /// Latin letters), RichEdit gave every typed ASCII character Calibri
    /// unless the run was ANSI. Typed Latin keeps the input's face; typed
    /// Chinese still falls back, to the face itself when it has the glyphs.
    #[test]
    fn typed_latin_keeps_the_face_under_a_chinese_keyboard() {
        use windows::{
            Win32::UI::{
                Controls::RichEdit::{CHARFORMAT2W, EM_GETCHARFORMAT, SCF_SELECTION},
                Input::KeyboardAndMouse::{
                    ACTIVATE_KEYBOARD_LAYOUT_FLAGS, ActivateKeyboardLayout, GetKeyboardLayout,
                    KLF_ACTIVATE, LoadKeyboardLayoutW,
                },
            },
            core::w,
        };
        // SAFETY: switches this test thread's layout, restored below.
        let before = unsafe { GetKeyboardLayout(0) };
        let chinese = unsafe { LoadKeyboardLayoutW(w!("00000804"), KLF_ACTIVATE) }
            .expect("Chinese (PRC) keyboard layout");
        assert_eq!(chinese.0 as usize & 0xffff, 0x0804);
        let faces = |input: &InputState| {
            (0..input.with_editor(|e| e.text_units().len()).unwrap_or(0))
                .map(|i| {
                    input.send(EM_SETSEL, i, i as isize + 1);
                    let mut cf = CHARFORMAT2W::default();
                    cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
                    input.send(
                        EM_GETCHARFORMAT,
                        SCF_SELECTION as usize,
                        &mut cf as *mut _ as isize,
                    );
                    let face = String::from_utf16_lossy(&cf.Base.szFaceName);
                    face.trim_end_matches(' ').to_owned()
                })
                .collect::<Vec<_>>()
        };
        let surface = Surface::new(Default::default());
        for (id, family) in [(3959, "Consolas"), (3960, "SimSun")] {
            let (_, input, _) = make_input_with_family(&surface, id, family, "ab");
            input.send(EM_SETSEL, 2, 2);
            for c in "iiii".chars() {
                input.send(WM_CHAR, c as usize, 1);
            }
            assert_eq!(faces(&input), vec![family; 6], "typed Latin in {family}");
            input.send(EM_SETSEL, 6, 6);
            input.send(WM_CHAR, '中' as usize, 1);
            let faces = faces(&input);
            assert_eq!(faces.len(), 7);
            // Whether RichEdit swaps Consolas for a CJK face depends on the
            // runner's installed fonts and font linking, so only the SimSun
            // case is asserted here.
            if family == "SimSun" {
                assert_eq!(faces[6], family, "typed Chinese left SimSun");
            }
        }
        // SAFETY: the layout this thread had.
        let _ = unsafe { ActivateKeyboardLayout(before, ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0)) };
    }

    #[test]
    fn translating_a_focused_field_shifts_its_cached_caret_with_the_client_rect() {
        use windows::Win32::Graphics::{
            Direct2D::{
                Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
                D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        };
        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        let surface = Surface::new(Default::default());
        let view = NshView::new(25, nsh_core::ViewKind::Input);
        view.state_mut().frame = Bounds::new(
            Point::new(Points(10.0), Points(20.0)),
            Size::new(Points(200.0), Points(40.0)),
        );
        view.insert_before(&surface.root, None);
        create(&surface, &view);
        let input = input_of(&view).expect("input");
        config(&surface, &view, &InputConfig::default());
        content(
            &view,
            Bounds::new(Point::default(), Size::new(Points(200.0), Points(40.0))),
        );
        value(&view, "Hello world", 1, 0);
        focus(&view);
        set_selection(&view, 5, 5);

        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let size = D2D_SIZE_U {
            width: 400,
            height: 200,
        };
        // SAFETY: a COM call making a bitmap of this thread's device.
        let target = unsafe { gfx.dc.CreateBitmap(size, None, 0, &props) }.expect("target");
        crate::render::draw_into(&surface, &gfx, &target, 1.0, false, None, None, None)
            .expect("initial draw");

        let before = input.caret_rect().expect("caret before move");
        assert!(
            before.0 > 0.0 && before.3 > 0.0,
            "caret at middle character must have non-zero x and height: {before:?}"
        );

        // Small overlapping translation of the field: RichEdit receives
        // TXTBIT_CLIENTRECTCHANGE without re-issuing TxSetCaretPos even across
        // a redraw, so the cached caret must shift with the client rect.
        view.state_mut().frame = Bounds::new(
            Point::new(Points(22.0), Points(36.0)),
            Size::new(Points(200.0), Points(40.0)),
        );
        input.follow(&view);
        let after_follow = input.caret_rect().expect("caret after follow");
        assert!(
            (after_follow.0 - before.0).abs() <= 1.0 && (after_follow.1 - before.1).abs() <= 1.0,
            "caret drifted after follow: before={before:?} after_follow={after_follow:?}"
        );
        crate::render::draw_into(&surface, &gfx, &target, 1.0, false, None, None, None)
            .expect("post-move draw");

        let after_draw = input.caret_rect().expect("caret after move and draw");
        assert!(
            (after_draw.0 - before.0).abs() <= 1.0 && (after_draw.1 - before.1).abs() <= 1.0,
            "caret drifted relative to moved field after draw: before={before:?} after_draw={after_draw:?}"
        );
        blur(&view);
    }

    #[test]
    fn richedit_body_and_typed_text_follow_input_locale() {
        use windows::Win32::UI::Controls::RichEdit::{
            CHARFORMAT2W, EM_GETCHARFORMAT, SCF_DEFAULT, SCF_SELECTION,
        };
        let lcid_at = |input: &InputState, pos: usize| -> u32 {
            input.send(EM_SETSEL, pos, pos as isize + 1);
            let mut cf = CHARFORMAT2W::default();
            cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
            input.send(
                EM_GETCHARFORMAT,
                SCF_SELECTION as usize,
                &mut cf as *mut _ as isize,
            );
            cf.lcid
        };
        let default_lcid = |input: &InputState| -> u32 {
            let mut cf = CHARFORMAT2W::default();
            cf.Base.cbSize = size_of::<CHARFORMAT2W>() as u32;
            input.send(
                EM_GETCHARFORMAT,
                SCF_DEFAULT as usize,
                &mut cf as *mut _ as isize,
            );
            cf.lcid
        };

        let surface = Surface::new(Default::default());
        let (view, input, mut cfg) = make_input_with_family(&surface, 3961, "Segoe UI", "直骨");

        let zh_cn = nsh_core::platform::Locale::parse("zh-CN").unwrap();
        let ja = nsh_core::platform::Locale::parse("ja").unwrap();
        let zh_hk = nsh_core::platform::Locale::parse("zh-HK").unwrap();

        cfg.locale = Some(zh_cn);
        config(&surface, &view, &cfg);
        assert_eq!(lcid_at(&input, 0), 0x0804);

        // Switching only locale must update existing RichEdit body text.
        cfg.locale = Some(ja);
        config(&surface, &view, &cfg);
        assert_eq!(lcid_at(&input, 0), 0x0411);

        // Test ambiguous identical-character middle insertion (`骨|骨` -> `骨骨|骨`)
        // and same-character replacement (`骨[骨]` -> `骨骨`) where string diffing
        // cannot identify the edited span: only the actual inserted run must get
        // `0x0411`, neighboring sentinel runs (`0x0804`) stay untouched, and
        // single-step undo remains intact.
        value(&view, "骨骨", input.count.get(), 0);
        input.with_editor(|e| e.set_range_lcid(0, 2, 0x0804));
        assert_eq!(lcid_at(&input, 0), 0x0804);
        assert_eq!(lcid_at(&input, 1), 0x0804);

        input.send(EM_SETSEL, 1, 1);
        input.send(WM_CHAR, '骨' as usize, 1);
        assert!(process(&surface, &view, &input));
        assert_eq!(
            lcid_at(&input, 1),
            0x0411,
            "middle inserted char must get target LCID"
        );
        assert_eq!(
            lcid_at(&input, 0),
            0x0804,
            "prefix sentinel must not be rewritten"
        );
        assert_eq!(
            lcid_at(&input, 2),
            0x0804,
            "suffix sentinel must not be rewritten"
        );

        // Single-step undo must still undo the typed character, not a spurious
        // format-only undo entry.
        input.send(EM_UNDO, 0, 0);
        let text_after_undo =
            String::from_utf16_lossy(&input.with_editor(|e| e.text_units()).unwrap_or_default());
        assert_eq!(text_after_undo, "骨骨");
        assert!(process(&surface, &view, &input));

        // Replacing a selected character with the identical character produces
        // the same full string, yet still inserts a fresh run that must get ja.
        input.send(EM_SETSEL, 1, 2);
        input.send(WM_CHAR, '骨' as usize, 1);
        process(&surface, &view, &input);
        assert_eq!(
            lcid_at(&input, 1),
            0x0411,
            "same-char replacement must get target LCID"
        );
        assert_eq!(
            lcid_at(&input, 0),
            0x0804,
            "prefix sentinel must stay untouched"
        );

        // Switching locale while an IME composition is active must not publish
        // the new LCID to RichEdit's default format or body until composition ends.
        input.send(EM_SETSEL, 2, 2);
        input.with_editor(Editor::start_composition);
        replace_selection(&input, "zh");
        process(&surface, &view, &input);
        assert!(input.is_composing());
        cfg.locale = Some(zh_hk);
        config(&surface, &view, &cfg);
        assert_eq!(default_lcid(&input), 0x0411);
        assert_eq!(lcid_at(&input, 1), 0x0411);

        input.send(EM_SETSEL, 2, 4);
        replace_selection(&input, "海");
        input.with_editor(Editor::end_composition);
        process(&surface, &view, &input);
        assert!(!input.is_composing());
        assert_eq!(default_lcid(&input), 0x0C04);
        assert_eq!(lcid_at(&input, 0), 0x0C04);
        assert_eq!(lcid_at(&input, 1), 0x0C04);
        assert_eq!(lcid_at(&input, 2), 0x0C04);
    }
}

// Modified for Kumochi: check staged clears, undoable joins and the range each edit says it replaced in a multiline editor.
//! Run on macOS: `cargo test --locked --offline -p nsh-platform-macos --test ime -- --appkit`
//! Separate because the full native target needs `nsh_gpu`, omitted from this copy's dev-dependencies.
//!
//! An input method's composition (marked text, set through
//! `NSTextInputClient` as an input method sets it) when its input loses the
//! keyboard focus: the composed text stays, committed, and the app hears it
//! (`onChangeText`) before the composition ends, as a browser's blur
//! commits a composition. For a single line (the window's field editor) the
//! app blurs, and for a multiline input (a text view) whose focus the window
//! gives to another field.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_core::{
    InputSplice, InputStage, InputWrite, StampedEdit, StampedValue, element::input, prelude::*,
};
use nsh_platform_macos as platform;
use platform::{
    objc2::{AnyThread, MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained, sel},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSTextField, NSTextInputClient,
        NSTextView, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRange, NSRect, NSRunLoop, NSSize, NSString},
};

/// What the inputs reported, in order.
static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The test sets it for the app to blur the single line.
static BLUR: AtomicBool = AtomicBool::new(false);
static WRITE: Mutex<Option<StampedValue>> = Mutex::new(None);
/// A draft edit: the text after it and the range it said it replaced.
type Edit = (String, Option<(u32, u32, u32)>);
static EDITS: Mutex<Vec<Edit>> = Mutex::new(Vec::new());
/// Text the app inserts in the draft through its element reference.
static INSERT: Mutex<Option<String>> = Mutex::new(None);

/// The standalone target opens its window only on explicit request.
pub fn main() {
    if std::env::args().any(|arg| arg == "--appkit") {
        run();
    }
}

fn record(event: String) {
    EVENTS.lock().unwrap().push(event);
}

/// A single line and a multiline input that tell their changes and
/// compositions.
#[component]
fn Fields() -> impl IntoElement {
    let line = element_ref();
    let box_ref = element_ref();
    let draft = signal(StampedValue {
        text: String::new(),
        stamp: 1,
        stage: None,
    });
    set_interval(Duration::from_millis(10), move || {
        if BLUR.swap(false, Ordering::SeqCst) {
            line.blur();
        }
        if let Some(value) = WRITE.lock().unwrap().take() {
            draft.set(value);
        }
        if let Some(text) = INSERT.lock().unwrap().take() {
            box_ref.insert_text(text);
        }
    });
    let field = |name: &'static str| {
        input()
            .test_id(name)
            .w(px(300.0))
            .h(px(40.0))
            .on_stamped_change(move |e: &StampedEdit| {
                record(format!("{name} change {}", e.text));
                if e.splice.is_some() {
                    record(format!("{name} ranged"));
                }
            })
            .on_composition_change(move |c: &Composition| {
                record(format!("{name} composition {} {}", c.composing, c.text));
            })
    };
    view()
        .flex_1()
        .p(px(16.0))
        .gap(px(8.0))
        .child(field("line").element_ref(&line))
        .child(field("area").multiline(true))
        .child(field("incomplete").multiline(true))
        .child(field("limited").max_length(3u32))
        .child(field("limited_area").multiline(true).max_length(3u32))
        .child(field("accepted").max_length(3u32))
        .child(field("accepted_area").multiline(true).max_length(3u32))
        .child(
            input()
                .test_id("draft")
                .element_ref(&box_ref)
                .multiline(true)
                .w(px(300.0))
                .h(px(40.0))
                .stamped_value(move || draft.get())
                .on_stamped_change(|e: &StampedEdit| {
                    let range = e.splice.map(|s| (s.start, s.end, s.inserted));
                    EDITS.lock().unwrap().push((e.text.clone(), range));
                    record(format!("draft edit {} {}", e.stamp, e.text))
                })
                .on_composition_change(|c: &Composition| {
                    record(format!("draft mark {}", c.composing))
                })
                .on_input_write(|w: &InputWrite| {
                    record(format!("draft write {} {}", w.stamp, w.shown))
                }),
        )
        .child(
            view()
                .test_id("batch")
                .w(move || px(draft.get().stamp as f32))
                .h(px(1.0)),
        )
}

fn pump(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

/// Runs the main run loop until `done` holds, for at most 5 s.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(
            Instant::now() < deadline,
            "{what} never happened: {:?}",
            EVENTS.lock().unwrap()
        );
        pump(10);
    }
}

/// The view with identifier `id` under `view`.
fn view_with_id(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|i| i.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|c| view_with_id(&c, id))
}

/// The first view under `view` (itself included) that `matches`.
fn find(view: &NSView, matches: &dyn Fn(&NSView) -> bool) -> Option<Retained<NSView>> {
    if matches(view) {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|c| find(&c, matches))
}

/// Gives input `id` the keyboard focus and composes `text` in it as an
/// input method does (`setMarkedText:selectedRange:replacementRange:` on
/// the text view that edits).
fn compose(window: &NSWindow, root: &NSView, id: &str, marked: &NSString) {
    let input = view_with_id(root, id).unwrap_or_else(|| panic!("no input {id}"));
    // A multiline input's text view (its placeholder is a label, a text
    // field), else a single line's field.
    let editor = find(&input, &|v| v.downcast_ref::<NSTextView>().is_some())
        .or_else(|| find(&input, &|v| v.downcast_ref::<NSTextField>().is_some()))
        .expect("the input's editor");
    assert!(
        window.makeFirstResponder(Some(&editor)),
        "{id} takes the focus"
    );
    pump(50);
    mark(window, marked);
}

/// Composes `marked` in the focused input as an input method does, in place
/// of what it composed before.
fn mark(window: &NSWindow, marked: &NSString) {
    let responder = window.firstResponder().expect("a first responder");
    // SAFETY: NSTextInputClient's method, on the text view that edits (the
    // field editor of a field), on the main thread.
    let _: () = unsafe {
        msg_send![
            &*responder,
            setMarkedText: marked,
            selectedRange: NSRange::new(marked.length(), 0),
            replacementRange: NSRange::new(isize::MAX as usize, 0)
        ]
    };
}

/// Commits `text` in the focused input as an input method does
/// (`insertText:replacementRange:`, in place of what it marked) and returns
/// the editor's text.
fn commit(window: &NSWindow, text: &str) -> String {
    let responder = window.firstResponder().expect("a first responder");
    // SAFETY: NSTextInputClient's method, on the text view that edits, on
    // the main thread.
    let _: () = unsafe {
        msg_send![
            &*responder,
            insertText: &*NSString::from_str(text),
            replacementRange: NSRange::new(isize::MAX as usize, 0)
        ]
    };
    editor_text(window)
}

/// The editor with the keyboard focus.
fn editor(window: &NSWindow) -> Retained<NSTextView> {
    let responder = window.firstResponder().expect("a first responder");
    responder
        .downcast::<NSTextView>()
        .unwrap_or_else(|_| panic!("a text view"))
}

/// The text of the editor with the keyboard focus.
fn editor_text(window: &NSWindow) -> String {
    editor(window).string().to_string()
}

/// How many times `name` reported `event`.
fn reported(name: &str, event: &str) -> usize {
    let event = format!("{name} {event}");
    EVENTS
        .lock()
        .unwrap()
        .iter()
        .filter(|e| **e == event)
        .count()
}

/// Checks that `name` reported `text` composed, then committed before the
/// composition's end.
fn assert_committed(name: &str, text: &str) {
    let change = format!("{name} change {text}");
    let end = format!("{name} composition false ");
    until(&format!("{name}'s composition end"), || {
        EVENTS.lock().unwrap().contains(&end)
    });
    let events = EVENTS.lock().unwrap().clone();
    let at = |e: &str| events.iter().position(|x| x == e);
    let started = at(&format!("{name} composition true {text}"));
    assert!(started.is_some(), "{name} composed {text}: {events:?}");
    assert!(
        at(&change).is_some_and(|c| c > started.unwrap() && c < at(&end).unwrap()),
        "{name}: the committed text comes after the composition and before its end: {events:?}"
    );
    assert_eq!(reported(name, "ranged"), 0, "{name}: a composition says no range");
}

/// Composes pinyin past the room `maxLength` (3) leaves in empty input
/// `name`: the composition stays whole while it is composed (no pinyin
/// becomes text), as in a browser.
fn compose_nihao(window: &NSWindow, root: &NSView, name: &str) {
    for (i, pinyin) in ["n", "ni", "nih", "niha", "nihao"].iter().enumerate() {
        if i == 0 {
            compose(window, root, name, &NSString::from_str(pinyin));
        } else {
            mark(window, &NSString::from_str(pinyin));
        }
        assert_eq!(editor_text(window), *pinyin, "{name} composing {pinyin}");
    }
    until(&format!("{name}'s composition"), || {
        reported(name, "composition true nihao") == 1
    });
}

/// Checks that `name` committed `text` once, with the composition ended
/// after it (its `ends`th end), and never committed pinyin.
fn assert_clipped_commit(window: &NSWindow, name: &str, text: &str, ends: usize) {
    until(&format!("{name}'s commit of {text}"), || {
        reported(name, &format!("change {text}")) == 1
            && reported(name, "composition false ") == ends
    });
    assert!(
        !editor(window).hasMarkedText(),
        "{name}: no composition is left after {text}"
    );
    let events = EVENTS.lock().unwrap().clone();
    let at = |e: &str| events.iter().rposition(|x| x == e);
    assert!(
        at(&format!("{name} change {text}")) < at(&format!("{name} composition false ")),
        "{name}: {text} is reported before the composition's end: {events:?}"
    );
    assert!(
        !events
            .iter()
            .filter_map(|e| e.strip_prefix(&format!("{name} change ")))
            .any(|text| text.chars().any(|c| c.is_ascii_lowercase())),
        "{name}: no pinyin is committed: {events:?}"
    );
    assert_eq!(reported(name, "ranged"), 0, "{name}: a clipped commit says no range");
}

/// `maxLength` (3) of input `name` limits what an input method commits, not
/// what it composes: what the pinyin turns into is clipped when committed,
/// as a browser does.
fn commits_past_max_length(window: &NSWindow, root: &NSView, name: &str) {
    compose_nihao(window, root, name);
    assert_eq!(commit(window, "你好"), "你好", "{name}: the commit fits");
    assert_clipped_commit(window, name, "你好", 1);
    mark(window, &NSString::from_str("ma"));
    assert_eq!(
        editor_text(window),
        "你好ma",
        "{name}: a composition past the room"
    );
    assert_eq!(
        commit(window, "妈妈"),
        "你好妈",
        "{name}: the commit is clipped"
    );
    assert_clipped_commit(window, name, "你好妈", 2);
}

/// A composition past the room `maxLength` (3) leaves in input `name` that
/// is accepted as it is (`unmarkText`, as a return during a composition
/// does), not committed: what it leaves is clipped as a commit is.
fn accepts_past_max_length(window: &NSWindow, root: &NSView, name: &str) {
    compose_nihao(window, root, name);
    editor(window).unmarkText();
    assert_eq!(
        editor_text(window),
        "nih",
        "{name}: the accepted text is clipped"
    );
    until(&format!("{name}'s accepted text"), || {
        reported(name, "change nih") == 1 && reported(name, "composition false ") == 1
    });
    assert!(
        !editor(window).hasMarkedText(),
        "{name}: no composition is left"
    );
    assert_eq!(reported(name, "ranged"), 0, "{name}: an accepted composition says no range");
}

fn stage(root: &NSView, stamp: u64, text: &str, join: Option<InputSplice>) {
    let value = StampedValue {
        text: text.into(),
        stamp,
        stage: Some(InputStage::new(join)),
    };
    *WRITE.lock().unwrap() = Some(value);
    until("the native batch carrying the write", || {
        view_with_id(root, "batch").is_some_and(|v| v.frame().size.width == stamp as f64)
    });
}

fn shown(root: &NSView, stamp: u64, text: &str, join: Option<InputSplice>) {
    stage(root, stamp, text, join);
    until("the field accepted the write", || {
        reported("draft", &format!("write {stamp} true")) == 1
    });
}

fn staged_clear(window: &NSWindow, root: &NSView) {
    for (base, suffix) in [(2, "日本"), (5, "")] {
        shown(root, base, "sent", None);
        let field = editor(window);
        field.setSelectedRange(NSRange::new(4, 0));
        mark(window, &NSString::from_str("に"));
        assert!(field.hasMarkedText());
        let start = EVENTS.lock().unwrap().len();
        stage(root, base + 1, "", None);
        assert_eq!(editor_text(window), "sentに");
        assert!(field.hasMarkedText());
        let rejected = format!("write {} false", base + 1);
        assert_eq!(reported("draft", &rejected), 0);
        if suffix.is_empty() {
            mark(window, &NSString::new());
        } else {
            commit(window, suffix);
        }
        until("the field rejected the interrupted clear", || {
            reported("draft", &rejected) == 1
        });
        assert!(!field.hasMarkedText());
        assert_eq!(editor_text(window), format!("sent{suffix}"));
        {
            let events = EVENTS.lock().unwrap();
            let at = |event: &str| events[start..].iter().position(|e| e == event).unwrap();
            let end = at("draft mark false");
            assert!(end < at(&format!("draft {rejected}")));
            if !suffix.is_empty() {
                assert!(at(&format!("draft edit {base} sent日本")) < end);
            }
        }
        shown(root, base + 2, suffix, None);
        assert_eq!(editor_text(window), suffix);
    }
}

fn staged_join(window: &NSWindow, root: &NSView) {
    let field = editor(window);
    shown(root, 8, "a😀日本z", None);
    field.setSelectedRange(NSRange::new(3, 2));
    let insert = |at| {
        Some(InputSplice {
            start: at,
            end: at,
            inserted: 1,
        })
    };
    shown(root, 9, "!a😀日本z", insert(0));
    assert_eq!(field.selectedRange(), NSRange::new(4, 2));
    assert_eq!(editor_text(window), "!a😀日本z");
    let manager = field.undoManager().expect("the window's undo manager");
    manager.undo();
    assert_eq!(editor_text(window), "a😀日本z");
    until("undo reached the app", || {
        reported("draft", "edit 9 a😀日本z") == 1
    });
    manager.redo();
    assert_eq!(editor_text(window), "!a😀日本z");
    until("redo reached the app", || {
        reported("draft", "edit 9 !a😀日本z") == 1
    });
    field.setSelectedRange(NSRange::new(7, 0));
    shown(root, 10, "!a😀日本z!", insert(7));
    assert_eq!(field.selectedRange(), NSRange::new(7, 0));
    assert_eq!(commit(window, "y"), "!a😀日本zy!");
    until("the edit used the joined stamp", || {
        reported("draft", "edit 10 !a😀日本zy!") == 1
    });
}

/// The draft's edits since the last call, once its events have reached the app.
fn edits() -> Vec<Edit> {
    pump(100);
    std::mem::take(&mut *EDITS.lock().unwrap())
}

/// Each edit says the range of the text before it that it replaced, in UTF-16 units, and how
/// much it put there: typing, the same letter over a selection, a deletion and text outside
/// the basic plane. The app's own write is no edit, and a composition, committed or
/// cancelled, an undo and a redo say no range.
fn edit_ranges(window: &NSWindow, root: &NSView) {
    let field = editor(window);
    let edit = |text: &str, range| vec![(text.to_owned(), Some(range))];
    shown(root, 20, "ab", None);
    edits();
    field.setSelectedRange(NSRange::new(2, 0));
    assert_eq!(commit(window, "c"), "abc");
    assert_eq!(edits(), edit("abc", (2, 2, 1)), "typed at the end");
    field.setSelectedRange(NSRange::new(0, 1));
    assert_eq!(commit(window, "a"), "abc");
    assert_eq!(edits(), edit("abc", (0, 1, 1)), "the same letter over itself");
    field.setSelectedRange(NSRange::new(1, 2));
    assert_eq!(commit(window, "😀"), "a😀");
    assert_eq!(edits(), edit("a😀", (1, 3, 2)), "an emoji over a selection");
    field.setSelectedRange(NSRange::new(1, 2));
    // SAFETY: NSResponder's action on the text view that edits, on the main thread.
    let _: () = unsafe { msg_send![&*field, deleteBackward: None::<&NSView>] };
    assert_eq!(editor_text(window), "a");
    assert_eq!(edits(), edit("a", (1, 3, 0)), "a deleted selection");

    // A composition over the sent word is one edit that says no range.
    shown(root, 21, "sent", None);
    edits();
    field.setSelectedRange(NSRange::new(0, 4));
    mark(window, &NSString::from_str("に"));
    mark(window, &NSString::from_str("にほ"));
    assert_eq!(commit(window, "日本"), "日本");
    assert_eq!(edits(), [("日本".to_owned(), None)], "a composition over it all");
    assert_eq!(commit(window, "語"), "日本語");
    assert_eq!(edits(), edit("日本語", (2, 2, 1)), "the edit after a commit");

    // Escape during a composition over a selection commits nothing: what it leaves says no
    // range, and a composition cancelled at the caret is no edit at all.
    shown(root, 22, "ab", None);
    edits();
    field.setSelectedRange(NSRange::new(2, 0));
    mark(window, &NSString::from_str("x"));
    // SAFETY: NSResponder's method on the text view that edits, on the main thread.
    let _: () = unsafe { msg_send![&*field, doCommandBySelector: sel!(cancelOperation:)] };
    assert_eq!(editor_text(window), "ab");
    assert_eq!(edits(), Vec::<Edit>::new(), "cancelled at the caret");
    field.setSelectedRange(NSRange::new(0, 1));
    mark(window, &NSString::from_str("x"));
    // SAFETY: as above.
    let _: () = unsafe { msg_send![&*field, doCommandBySelector: sel!(cancelOperation:)] };
    assert_eq!(editor_text(window), "b");
    assert_eq!(edits(), [("b".to_owned(), None)], "cancelled over a selection");
    field.setSelectedRange(NSRange::new(1, 0));
    assert_eq!(commit(window, "c"), "bc");
    assert_eq!(edits(), edit("bc", (1, 1, 1)), "the edit after a cancel");

    // Undo and redo change the text and say no range.
    shown(root, 23, "ab", None);
    edits();
    field.setSelectedRange(NSRange::new(2, 0));
    assert_eq!(commit(window, "c"), "abc");
    assert_eq!(edits(), edit("abc", (2, 2, 1)), "typed before an undo");
    let manager = field.undoManager().expect("the window's undo manager");
    manager.undo();
    assert_eq!(editor_text(window), "ab");
    assert_eq!(edits(), [("ab".to_owned(), None)], "undo");
    manager.redo();
    assert_eq!(editor_text(window), "abc");
    assert_eq!(edits(), [("abc".to_owned(), None)], "redo");

    // An edit the editor asked about and never made says nothing of the next one, once the
    // app's value matches the text there.
    let asked = field
        .shouldChangeTextInRange_replacementString(NSRange::new(0, 1), Some(&NSString::from_str("a")));
    assert!(asked, "the edit is allowed");
    shown(root, 24, "abc", None);
    field.setSelectedRange(NSRange::new(3, 0));
    assert_eq!(commit(window, "d"), "abcd");
    assert_eq!(edits(), edit("abcd", (3, 3, 1)), "after a value already shown");

    // An edit the app makes through the input's reference says no range, whatever the editor
    // asked about before it.
    shown(root, 25, "aa", None);
    edits();
    let asked = field
        .shouldChangeTextInRange_replacementString(NSRange::new(0, 0), Some(&NSString::from_str("a")));
    assert!(asked, "the edit is allowed");
    field.setSelectedRange(NSRange::new(2, 0));
    *INSERT.lock().unwrap() = Some("a".to_owned());
    until("the app's insertion", || editor_text(window) == "aaa");
    assert_eq!(edits(), [("aaa".to_owned(), None)], "an insertion the app made");
}

/// Checks composition reporting and commit through real native editors.
// `AppOptions` is non-exhaustive: its fields are set after `default()`.
#[allow(clippy::field_reassign_with_default)]
pub fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(700.0, 100.0), NSSize::new(400.0, 420.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe {
        window.setReleasedWhenClosed(false);
    }
    let mut options = platform::AppOptions::default();
    options.size = (400, 420);
    let surface = platform::AppView::new(mtm, options);
    window.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(platform::Root::of::<Fields>()));
    window.makeKeyAndOrderFront(None);
    let root = surface.view();
    until("the inputs' mount", || {
        view_with_id(&root, "area").is_some()
    });

    // The app blurs a single line while it composes.
    compose(&window, &root, "line", &NSString::from_str("にほん"));
    until("the line's composition", || {
        EVENTS
            .lock()
            .unwrap()
            .contains(&"line composition true にほん".to_owned())
    });
    BLUR.store(true, Ordering::SeqCst);
    assert_committed("line", "にほん");

    // The window gives the focus from a multiline input that composes to
    // another field.
    compose(&window, &root, "area", &NSString::from_str("かな"));
    until("the area's composition", || {
        EVENTS
            .lock()
            .unwrap()
            .contains(&"area composition true かな".to_owned())
    });
    let line = view_with_id(&root, "line").expect("the line");
    let field = find(&line, &|v| v.downcast_ref::<NSTextField>().is_some()).expect("its field");
    window.makeFirstResponder(Some(&field));
    assert_committed("area", "かな");

    // A transient, incomplete UTF-16 composition is reported lossily without
    // replacing AppKit's native text or crashing in NSString's UTF-8 conversion.
    let mut units = [0x306b, 0xd800, 0x307b];
    // SAFETY: The initialized buffer contains units.len() UTF-16 units.
    let incomplete = unsafe {
        NSString::initWithCharacters_length(
            NSString::alloc(),
            std::ptr::NonNull::new(units.as_mut_ptr()).unwrap(),
            units.len(),
        )
    };
    compose(&window, &root, "incomplete", &incomplete);
    until("the incomplete composition", || {
        EVENTS
            .lock()
            .unwrap()
            .contains(&"incomplete composition true に�ほ".to_owned())
    });
    let responder = window.firstResponder().unwrap();
    let editor = responder.downcast_ref::<NSTextView>().unwrap();
    assert_eq!(editor.string().characterAtIndex(1), 0xd800);
    window.makeFirstResponder(Some(&field));
    assert_committed("incomplete", "に�ほ");

    // `maxLength` limits what is committed, not what an input method
    // composes, in a single line and in a multiline input.
    commits_past_max_length(&window, &root, "limited");
    commits_past_max_length(&window, &root, "limited_area");
    accepts_past_max_length(&window, &root, "accepted");
    accepts_past_max_length(&window, &root, "accepted_area");

    let draft = view_with_id(&root, "draft").expect("the draft");
    let area = find(&draft, &|v| v.downcast_ref::<NSTextView>().is_some()).unwrap();
    assert!(window.makeFirstResponder(Some(&area)));
    staged_clear(&window, &root);
    staged_join(&window, &root);
    println!(
        "ime: staged clears wait for conversion; joins preserve selection, undo and the caret"
    );
    edit_ranges(&window, &root);
    println!("ime: each edit says the range it replaced; a composition and an undo say none");

    println!("ime: a composition is committed and reported when its input loses the focus");
    surface.stop();
    window.close();
}

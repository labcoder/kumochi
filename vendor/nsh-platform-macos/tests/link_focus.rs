// Added for Kumochi: link focus, scrolling and selection through a text replacement
// (docs/development/shell-nsh.md).
//! The keyboard on a text's links, read from the window's own focus: Tab and
//! Shift+Tab stop at each in text order, Return presses the one with the focus
//! and Space doesn't, an accessibility client is told which it is and can move it,
//! a dialog keeps Tab to its own links and gives the focus back, and a link that
//! hides or goes gives the focus up. AppKit views live on the main thread, so this test
//! runs without libtest's harness, on the process's own. Its window is never shown.

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        sync::{
            Mutex,
            atomic::{AtomicU8, Ordering},
        },
        time::{Duration, Instant},
    };

    use nsh_core::{
        element::{Root, modal},
        prelude::*,
    };
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{
            MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject, sel,
        },
        objc2_app_kit::{
            NSApplication, NSBackingStoreType, NSEvent, NSEventModifierFlags, NSEventType,
            NSMenuItem, NSWindow, NSWindowStyleMask,
        },
        objc2_foundation::{NSArray, NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
    };

    /// What the page heard since the last look, in order.
    static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());
    /// What the page shows now: [`BOTH`] links, a dialog over them, the
    /// second link hidden, or the first gone too.
    static SHOWN: AtomicU8 = AtomicU8::new(BOTH);
    const BOTH: u8 = 0;
    const DIALOG: u8 = 1;
    const HIDDEN: u8 = 2;
    const GONE: u8 = 3;
    const SELECT: u8 = 4;
    const REPLACE: u8 = 5;
    const SETTINGS: u8 = 6;

    fn heard(what: &str, name: &str) {
        HEARD
            .lock()
            .expect("the events")
            .push(format!("{what} {name}"));
    }

    fn button(name: &'static str) -> impl IntoElement {
        view()
            .w(px(80.0))
            .h(px(20.0))
            .label(name)
            .on_press(move |_: &PressEvent| heard("press", name))
    }

    fn link(name: &'static str) -> Text {
        text(name)
            .on_press(move |_: &PressEvent| heard("press", name))
            .on_focus(move || heard("focus", name))
            .on_blur(move || heard("blur", name))
    }

    #[component]
    fn Page() -> impl IntoElement {
        let shown = signal(BOTH);
        let area = element_ref();
        set_interval(Duration::from_millis(5), move || {
            let now = SHOWN.load(Ordering::SeqCst);
            if now != shown.get_untracked() {
                shown.set(now);
                if now == SELECT {
                    area.select_all();
                }
            }
        });
        view()
            .size_full()
            .child(button("before"))
            .child(
                text("From the ")
                    .child(when(move || shown.get() != GONE, || link("hills")))
                    .child(text(" to the "))
                    .child(
                        link("sea")
                            .app_class(move || (shown.get() >= HIDDEN).then(|| "invisible".into())),
                    )
                    .child(text(".")),
            )
            .child(button("after"))
            .child(
                view()
                    .label("Chat")
                    .style_with(move |s| {
                        if shown.get() == SETTINGS {
                            s.hidden()
                        } else {
                            s
                        }
                    })
                    .accessibility_elements_hidden(move || shown.get() == SETTINGS)
                    .child(
                        view()
                            .element_ref(&area)
                            .native_id(nsh_core::selection::SelectionModel::RETAIN_SELECTION)
                            .selectable(true)
                            .on_text_selection_change(|e: &TextSelectionEvent| {
                                heard("selection", &e.text)
                            })
                            .child(dynamic(move || {
                                if shown.get() >= REPLACE {
                                    view().key("finished").child(text("Warm tea."))
                                } else {
                                    view().key("writing").child(text("Warm tea"))
                                }
                            })),
                    ),
            )
            .child(when(move || shown.get() == SETTINGS, || button("Settings")))
            .child(when(
                move || shown.get() == DIALOG,
                || {
                    heard("show", "dialog");
                    modal().auto_focus(false).child(
                        text("")
                            .child(link("stay"))
                            .child(text(" or "))
                            .child(link("go")),
                    )
                },
            ))
    }

    static EDGE: AtomicU8 = AtomicU8::new(TOP);
    const TOP: u8 = 0;
    const BOTTOM: u8 = 1;
    const CLEAR: u8 = 2;

    #[component]
    fn Answer() -> impl IntoElement {
        scroll()
            .size_full()
            .scrollbar_inset(EdgeInsets {
                bottom: px(40.0),
                ..EdgeInsets::default()
            })
            .on_scroll(|e: &ScrollEvent| {
                let edge = if e.offset.y.0 <= 0.5 {
                    TOP
                } else if e.offset.y.0 + e.size.height.0 >= e.content_size.height.0 - 0.5 {
                    BOTTOM
                } else if e.offset.y.0 + e.size.height.0 - 40.0 > 128.0 {
                    CLEAR
                } else {
                    3
                };
                EDGE.store(edge, Ordering::SeqCst);
            })
            .child(
                text("")
                    .child(link("guide"))
                    .child(text("\nmore".repeat(20)))
                    .flex_shrink_0(),
            )
            .child(
                text("")
                    .absolute()
                    .top(px(128.0))
                    .left(px(100.0))
                    .child(link("covered")),
            )
            .child(
                text("Read these words then ")
                    .w(px(80.0))
                    .number_of_lines(1)
                    .child(link("cut")),
            )
            .child(
                view()
                    .role(nsh_core::AccessibilityRole::Link)
                    .label("picture")
                    .size(px(32.0))
                    .on_press(|_: &PressEvent| heard("press", "picture")),
            )
            .child(view().h(px(40.0)).flex_shrink_0())
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.01);
            NSRunLoop::currentRunLoop().runUntilDate(&soon);
        }
    }

    /// Lets what was sent before arrive.
    fn settle() {
        let soon = NSDate::dateWithTimeIntervalSinceNow(0.2);
        NSRunLoop::currentRunLoop().runUntilDate(&soon);
    }

    /// The link `name` of the text that has the focus, as a client finds it.
    fn element(window: &NSWindow, name: &str) -> Retained<AnyObject> {
        let text = window.firstResponder().expect("a text has the focus");
        // SAFETY: NSAccessibility getters of a live view and its elements.
        let children: Option<Retained<NSArray>> =
            unsafe { msg_send![&*text, accessibilityChildren] };
        children
            .expect("its links")
            .iter()
            .find(|child| {
                // SAFETY: as above.
                let label: Option<Retained<NSString>> =
                    unsafe { msg_send![&**child, accessibilityLabel] };
                label.is_some_and(|label| label.to_string() == name)
            })
            .expect("the link's element")
    }

    fn says_focused(element: &AnyObject) -> bool {
        // SAFETY: an NSAccessibility getter of a live element.
        unsafe { msg_send![element, isAccessibilityFocused] }
    }

    /// A key, sent to the window as AppKit sends it.
    fn key(window: &NSWindow, code: u16, chars: &str, flags: NSEventModifierFlags) {
        let chars = NSString::from_str(chars);
        for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                kind,
                NSPoint::new(0.0, 0.0),
                flags,
                0.0,
                window.windowNumber(),
                None,
                &chars,
                &chars,
                false,
                code,
            )
            .expect("a key event");
            window.sendEvent(&event);
        }
    }

    /// The label of what an accessibility client finds focused in `window`.
    fn focused(window: &NSWindow) -> String {
        let responder = window.firstResponder().expect("something has the focus");
        // SAFETY: NSAccessibility getters of a live view and its element.
        let label: Option<Retained<NSString>> = unsafe {
            let element: Option<Retained<AnyObject>> =
                msg_send![&*responder, accessibilityFocusedUIElement];
            element.and_then(|element| msg_send![&*element, accessibilityLabel])
        };
        label.map(|label| label.to_string()).unwrap_or_default()
    }

    pub(super) fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        // SAFETY: a plain titled window, released by the test's end.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0, 160.0)),
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: retained until closed below.
        unsafe { window.setReleasedWhenClosed(false) };
        let app = AppView::new(
            mtm,
            AppOptions {
                size: (320, 160),
                ..AppOptions::default()
            },
        );
        let root = app.view();
        window.setContentView(Some(&root));
        app.load(Root::of::<Page>().into());
        let page = root.subviews().objectAtIndex(0);
        window.makeFirstResponder(Some(&page));

        let tab = || key(&window, 48, "\t", NSEventModifierFlags::empty());
        let back = || key(&window, 48, "\u{19}", NSEventModifierFlags::Shift);
        let take = || std::mem::take(&mut *HEARD.lock().expect("the events"));
        until("the page to mount", || {
            tab();
            focused(&window) == "before"
        });
        take();

        tab();
        assert_eq!(focused(&window), "hills", "Tab stops at the first link");
        tab();
        assert_eq!(focused(&window), "sea", "then at the second");
        tab();
        assert_eq!(focused(&window), "after", "then past the text");
        back();
        assert_eq!(focused(&window), "sea", "Shift+Tab comes back to the last");
        back();
        assert_eq!(focused(&window), "hills");
        back();
        assert_eq!(focused(&window), "before");
        tab();
        until("the links to hear the focus", || {
            HEARD.lock().expect("the events").len() >= 9
        });
        assert_eq!(
            take(),
            [
                "focus hills",
                "blur hills",
                "focus sea",
                "blur sea",
                "focus sea",
                "blur sea",
                "focus hills",
                "blur hills",
                "focus hills"
            ]
        );

        key(&window, 49, " ", NSEventModifierFlags::empty());
        key(&window, 36, "\r", NSEventModifierFlags::empty());
        until("the press", || {
            !HEARD.lock().expect("the events").is_empty()
        });
        assert_eq!(take(), ["press hills"], "Return alone, once");
        assert_eq!(focused(&window), "hills", "the focus stays on the link");

        assert!(says_focused(&element(&window, "hills")));
        let sea = element(&window, "sea");
        assert!(!says_focused(&sea), "one link has the focus");
        // SAFETY: NSAccessibility's setter, on a live element.
        let _: () = unsafe { msg_send![&*sea, setAccessibilityFocused: true] };
        assert_eq!(focused(&window), "sea", "a client moves the focus");
        assert!(says_focused(&sea));
        until("the move", || HEARD.lock().expect("the events").len() >= 2);
        assert_eq!(take(), ["blur hills", "focus sea"]);
        back();

        SHOWN.store(DIALOG, Ordering::SeqCst);
        until("the dialog", || {
            HEARD.lock().expect("the events").last().map(String::as_str) == Some("show dialog")
        });
        settle();
        assert_eq!(focused(&window), "hills", "the dialog took no focus");
        tab();
        assert_eq!(focused(&window), "stay", "Tab goes into the dialog");
        tab();
        assert_eq!(focused(&window), "go");
        tab();
        assert_eq!(focused(&window), "stay", "and around its only text");
        back();
        assert_eq!(focused(&window), "go", "both ways");
        SHOWN.store(BOTH, Ordering::SeqCst);
        until("the dialog to give the focus back", || {
            focused(&window) == "hills"
        });

        tab();
        settle();
        take();
        // A hidden link hears its one blur; one that is gone hears nothing.
        let hidden: &[&str] = &["blur sea", "press before"];
        for (step, hears) in [(HIDDEN, hidden), (GONE, &["press before"])] {
            let held = window.firstResponder();
            SHOWN.store(step, Ordering::SeqCst);
            until("the focus to leave a link that goes", || {
                window.firstResponder() != held
            });
            tab();
            assert_eq!(focused(&window), "before", "Tab starts again at the top");
            key(&window, 36, "\r", NSEventModifierFlags::empty());
            until("the press", || {
                HEARD.lock().expect("the events").last().map(String::as_str) == Some("press before")
            });
            settle();
            assert_eq!(take(), hears, "and Return pressed nothing between");
            if step == HIDDEN {
                tab();
                assert_eq!(focused(&window), "hills");
                settle();
                take();
            }
        }

        for step in [SELECT, REPLACE] {
            SHOWN.store(step, Ordering::SeqCst);
            until("the selection on the new text node", || {
                HEARD
                    .lock()
                    .expect("the events")
                    .iter()
                    .any(|e| e.starts_with("selection "))
            });
            settle();
            assert_eq!(
                take().last().map(String::as_str),
                Some("selection Warm tea")
            );
        }
        let right = || key(&window, 124, "\u{f703}", NSEventModifierFlags::Shift);
        // SAFETY: the standard Copy action, validated without using the pasteboard.
        let copy = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str("Copy"),
                Some(sel!(copy:)),
                &NSString::from_str("c"),
            )
        };
        let can_copy = || -> bool {
            // SAFETY: the app's root view answers validateMenuItem: with a BOOL.
            unsafe { msg_send![&*page, validateMenuItem: &*copy] }
        };
        assert!(can_copy());
        SHOWN.store(SETTINGS, Ordering::SeqCst);
        until("Settings to take the focus", || {
            tab();
            focused(&window) == "Settings"
        });
        settle();
        take();
        right();
        let enabled = can_copy();
        key(&window, 0, "a", NSEventModifierFlags::Command);
        settle();
        key(&window, 53, "\u{1b}", NSEventModifierFlags::empty());
        settle();
        let events = take();
        assert!(
            !enabled && !events.iter().any(|e| e.starts_with("selection ")),
            "Chat is hidden: Copy enabled={enabled}, {events:?}"
        );
        SHOWN.store(REPLACE, Ordering::SeqCst);
        settle();
        take();
        right();
        until("Shift+Right to extend the visible answer", || {
            HEARD.lock().expect("the events").last().map(String::as_str)
                == Some("selection Warm tea.")
        });
        assert!(can_copy());
        app.stop();
        let app = AppView::new(
            mtm,
            AppOptions {
                size: (320, 160),
                ..AppOptions::default()
            },
        );
        let root = app.view();
        window.setContentView(Some(&root));
        app.load(Root::of::<Answer>().into());
        window.makeFirstResponder(Some(&root.subviews().objectAtIndex(0)));
        until("Tab to the first link", || {
            tab();
            focused(&window) == "guide"
        });
        key(&window, 119, "\u{f72b}", NSEventModifierFlags::empty());
        let at_bottom = || EDGE.load(Ordering::SeqCst) == BOTTOM;
        let at_top = || EDGE.load(Ordering::SeqCst) == TOP;
        until("End to scroll past the link", at_bottom);
        settle();
        assert_eq!(focused(&window), "guide");
        take();
        let guide = element(&window, "guide");
        // SAFETY: NSAccessibility's press action on the link returned by this window.
        let pressed: bool = unsafe { msg_send![&*guide, accessibilityPerformPress] };
        assert!(pressed);
        until("the accessibility press", || {
            !HEARD.lock().expect("the events").is_empty()
        });
        assert_eq!(take(), ["press guide"]);
        assert!(at_bottom());
        let enter = || key(&window, 36, "\r", NSEventModifierFlags::empty());
        enter();
        settle();
        assert!(take().is_empty(), "the first Return only reveals");
        until("the link to come back", at_top);
        enter();
        until("the second Return to press", || {
            !HEARD.lock().expect("the events").is_empty()
        });
        assert_eq!(take(), ["press guide"]);
        tab();
        assert_eq!(focused(&window), "covered");
        let clear = || EDGE.load(Ordering::SeqCst) == CLEAR;
        until("Tab to bring the link above the bar", clear);
        settle();
        key(&window, 115, "\u{f729}", NSEventModifierFlags::empty());
        until("Home to put the link under the bar", at_top);
        settle();
        take();
        enter();
        settle();
        assert!(take().is_empty(), "the link is under the bar");
        until("Return to bring the link above the bar", clear);
        enter();
        until("the uncovered press", || {
            !HEARD.lock().expect("the events").is_empty()
        });
        assert_eq!(take(), ["press covered"]);
        tab();
        assert_eq!(focused(&window), "picture", "no stop past the ellipsis");
        until("Tab to reveal the picture", at_bottom);
        key(&window, 115, "\u{f729}", NSEventModifierFlags::empty());
        until("Home to scroll the picture away", at_top);
        settle();
        take();
        enter();
        settle();
        assert!(take().is_empty(), "first reveal the picture");
        until("the picture to come back", at_bottom);
        enter();
        until("the picture press", || {
            !HEARD.lock().expect("the events").is_empty()
        });
        assert_eq!(take(), ["press picture"]);
        key(&window, 115, "\u{f729}", NSEventModifierFlags::empty());
        until("Home to scroll the picture away again", at_top);
        let space = || key(&window, 49, " ", NSEventModifierFlags::empty());
        space();
        settle();
        assert!(take().is_empty(), "Space reveals the picture");
        until("Space to bring the picture back", at_bottom);
        space();
        until("Space to press the picture", || {
            !HEARD.lock().expect("the events").is_empty()
        });
        assert_eq!(take(), ["press picture"]);
        back();
        assert_eq!(focused(&window), "covered");
        back();
        assert_eq!(
            focused(&window),
            "guide",
            "Tab still reaches offscreen links"
        );
        app.stop();
        window.close();
        println!("link_focus: ok");
    }
}

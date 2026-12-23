//! The screen watch's Windows sources: what may have changed the screen since a hold's
//! release. Each sets one of the watch's bits and wakes the UI for it: from this thread's half
//! only when it sets a bit that was clear, and at most once per trigger class (one in GPUI, or
//! one click and one wheel under `KeepShownMarksOnClick`) from the mouse thread for each arm.
//! Which key it was, where the pointer was and which app came forward stay in this module.
//!
//! Keys, the window in front, the session and the display are heard on the UI thread: by the
//! proxy's keyboard and message arms, which call in here, and by one foreground hook. The mouse
//! is heard on a thread of its own (`sources.rs`), so a mouse that reports thousands of
//! times a second puts nothing on the UI's queue. Only the bit and a wake with nothing in it
//! cross between the two.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::presence::focus::{self, process_of};
use crate::app_switch::Over;
use crate::input::{Edge, Event, Key, PhysicalKey, TalkHeld};
use crate::platform::screen_watch::{Changed, Wake};

mod sources;

pub use sources::ScreenSources;

thread_local! {
    /// The UI thread's half of the running watch. The proxy's arms and the foreground hook
    /// have no context of their own.
    static UI: RefCell<Ui> = RefCell::new(Ui::default());
    /// Reads the process in front now; tests put a scripted one here.
    static FRONT: Cell<fn() -> u32> = const { Cell::new(front_process) };
}

/// Why the app in front is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    /// A watch was just armed.
    Seed,
    /// The foreground hook's notice.
    Notice,
    /// The shell's activation message, which comes beside most notices and alone when a window
    /// that opened behind first comes forward. It can only clear.
    Activated,
}

#[derive(Default)]
struct Ui {
    /// The running watch's bit and its wake; none while stopped.
    armed: Option<(Changed, Wake)>,
    /// The talk keys still down from the hold that was released.
    held: TalkHeld,
    /// The app the running watch began over.
    over: Over,
}

impl Ui {
    /// Something may have changed the screen. Setting the bit queues a wake, which happens
    /// once while a watch listens: the presenter's read of a set bit stops the watch.
    fn change(&self) {
        if let Some((changed, wake)) = &self.armed
            && changed.set()
        {
            wake();
        }
    }

    /// `process`'s window is in front now, at the watch's start (the seed), at a notice
    /// or at the shell's activation message.
    /// Another app than the one the watch began over sets the foreground bit, which clears the
    /// marks. Any other notice from outside Kumochi keeps them but still invalidates a pending
    /// capture, as a click does: another window of that app may now be in the picture. A
    /// stopped watch hears nothing, so a stale notice can't move a newer baseline.
    fn front(&mut self, process: u32, read: Read) {
        let Some((changed, wake)) = &self.armed else {
            return;
        };
        let ours = process == std::process::id();
        let (set, kept) = if self.over.front(process) {
            (changed.set_foreground(), None)
        } else if read == Read::Notice {
            let app = match process {
                _ if ours => "ours",
                0 => "unknown",
                _ => "same or first",
            };
            (!ours && changed.set_click(), Some(app))
        } else {
            (false, None)
        };
        if set {
            wake();
        }
        // Logged only once the bit is visible: the pump may judge a release on another thread
        // while the write runs, and it must already see a capture this notice refused.
        if let Some(app) = kept {
            tracing::info!(app, "screen watch kept marks through a foreground change");
        }
    }

    /// One keyboard or lifecycle event, as the adapter reduced it: a talk key or another key,
    /// down or up, or a reset. `foreign` says whether the window in front is another
    /// process's. A key going down there counts, unless it is a repeat of a talk key the
    /// released hold still had down.
    fn key(&mut self, event: Event, modifier: Option<PhysicalKey>, foreign: impl FnOnce() -> bool) {
        // A saved custom chord's keys can be any the adapter names only by their identity.
        let modifier = match event {
            Event::Key {
                key: Key::Other(id),
                ..
            } => modifier.or(Some(id)),
            _ => modifier,
        };
        match event {
            // Before anything is asked about the window in front, so a talk key that comes up
            // over Kumochi leaves no stale bit.
            Event::Key { edge: Edge::Up, .. } => {
                if let Some(id) = modifier {
                    for key in &mut self.held.0 {
                        if *key == Some(id) {
                            *key = None;
                        }
                    }
                }
            }
            Event::Key {
                edge: Edge::Down, ..
            } => {
                let repeat = modifier.is_some() && self.held.0.contains(&modifier);
                if !repeat && self.armed.is_some() && foreign() {
                    self.change();
                }
            }
            // Keys were lost, or the session, the desktop or the power state changed.
            Event::Reset | Event::Escape => {
                self.held = TalkHeld::default();
                self.change();
            }
            _ => {}
        }
    }
}

/// A keyboard or lifecycle event the proxy heard, already reduced by the keyboard adapter. It
/// reaches only the watch armed on the calling thread; on any other thread it does nothing.
pub fn heard(event: Event, modifier: Option<PhysicalKey>, dismiss_escape: Option<u64>) {
    if event == Event::Escape && dismiss_escape.is_some() {
        return;
    }
    // A proxy disarmed as the thread's locals are torn down may find this one gone: nothing hears.
    UI.try_with(|ui| {
        ui.borrow_mut().key(event, modifier, || {
            // SAFETY: a plain query with no arguments.
            let front = unsafe { GetForegroundWindow() };
            foreign(front)
        });
    })
    .ok();
}

/// The display or its scaling changed, or an input record couldn't be read: an answer a
/// source can't get counts as a change. Like [`heard`], it acts on the calling thread's watch.
pub fn changed() {
    UI.with_borrow(Ui::change);
}

/// The foreground hook's notice: another window may have come to the front. What is in front
/// now is read, never the notice's own window, which may since have closed or been recycled.
/// Like [`heard`], it acts on the calling thread's watch.
pub(super) fn foreground() {
    front(Read::Notice);
}

/// The shell's activation message, from the watch's own listener or the one a shell runs for its
/// whole life. What is in front now is read, as for a notice. Like [`heard`], it acts on the
/// calling thread's watch.
// shortcut: read once, as the message arrives, when the new window was already in front in 18 of
// 18 switches measured; read again later if marks are seen to stay after a switch.
pub fn activated() {
    front(Read::Activated);
}

/// A watch was just armed: the app in front now is the one its picture and marks are over.
pub(super) fn seed() {
    front(Read::Seed);
}

fn front(read: Read) {
    let process = FRONT.get()();
    UI.try_with(|ui| ui.borrow_mut().front(process, read)).ok();
}

/// The process of the window in front now; 0 when none can be named.
fn front_process() -> u32 {
    process_of(focus::foreground())
}

/// Whether `window` is another process's. One that can't be named counts as another's.
fn foreign(window: HWND) -> bool {
    // SAFETY: a plain query with no arguments.
    window.is_invalid() || process_of(window) != unsafe { GetCurrentProcessId() }
}

/// Arms the UI thread's half for a new watch, with the talk keys its hold still had down.
#[cfg_attr(
    not(any(test, feature = "test-support")),
    expect(unreachable_pub, reason = "exported only for the shells' tests")
)]
pub fn arm(changed: Changed, wake: Wake, held: TalkHeld) {
    UI.with_borrow_mut(|ui| {
        ui.armed = Some((changed, wake));
        ui.held = held;
        ui.over = Over::new(std::process::id());
    });
}

/// Makes the key, foreground and message arms inert at once.
#[cfg_attr(
    not(any(test, feature = "test-support")),
    expect(unreachable_pub, reason = "exported only for the shells' tests")
)]
pub fn disarm() {
    UI.with_borrow_mut(|ui| ui.armed = None);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_channel::Receiver;

    use super::{Read, UI, Wake, arm, changed, disarm};
    use crate::input::{Edge, Event, Key, PhysicalKey, TalkHeld};
    use crate::platform::screen_watch::Changed;

    /// `heard`, with another process's window in front.
    pub(super) fn heard_for_test(event: Event) {
        UI.with_borrow_mut(|ui| ui.key(event, fixture_modifier(event), || true));
    }

    pub(super) fn fixture_modifier(event: Event) -> Option<PhysicalKey> {
        match event {
            Event::Key {
                key: crate::input::Key::ChordFirst,
                ..
            } => PhysicalKey::new(0x1D),
            Event::Key {
                key: crate::input::Key::ChordSecond,
                ..
            } => PhysicalKey::new(0x38),
            _ => None,
        }
    }

    const OTHER: Key = Key::Other(crate::input::PhysicalKey::new(0x1E).unwrap());

    /// A wake that queues one `()` for each call.
    pub(super) fn wake() -> (Wake, Receiver<()>) {
        let (events, wakes) = async_channel::unbounded();
        let wake = move || {
            events.try_send(()).ok();
        };
        (Arc::new(wake), wakes)
    }

    fn watch(held: TalkHeld) -> (Changed, Receiver<()>) {
        let (events, wakes) = wake();
        let bit = Changed::default();
        arm(bit.clone(), events, held);
        (bit, wakes)
    }

    /// Hears one key with another app's window in front.
    fn key(key: Key, edge: Edge) {
        heard_for_test(Event::Key { key, edge });
    }

    /// The wakes queued so far, and whether the bit is set. The bit is asked by setting it,
    /// so each bit is asked once.
    fn seen(bit: &Changed, wakes: &Receiver<()>) -> (usize, bool) {
        let mut count = 0;
        while wakes.try_recv().is_ok() {
            count += 1;
        }
        (count, !bit.set())
    }

    #[test]
    fn a_held_talk_key_s_repeats_are_the_hold_s_until_it_comes_up() {
        for (held, key_held, key_free) in [
            (
                TalkHeld([crate::input::PhysicalKey::new(0x1D), None, None, None]),
                Key::ChordFirst,
                Key::ChordSecond,
            ),
            (
                TalkHeld([None, crate::input::PhysicalKey::new(0x38), None, None]),
                Key::ChordSecond,
                Key::ChordFirst,
            ),
        ] {
            let (bit, wakes) = watch(held);
            key(key_held, Edge::Down);
            key(key_held, Edge::Down);
            assert_eq!(wakes.len(), 0, "repeats of the hold's own key");
            key(key_held, Edge::Up);
            key(key_held, Edge::Down);
            assert_eq!(seen(&bit, &wakes), (1, true), "a fresh press of it counts");

            // The talk key that was already up counts from the start.
            let (bit, wakes) = watch(held);
            key(key_free, Edge::Down);
            assert_eq!(seen(&bit, &wakes), (1, true));
            disarm();
        }

        let (bit, wakes) = watch(TalkHeld([
            PhysicalKey::new(0x1D),
            PhysicalKey::new(0x38),
            None,
            None,
        ]));
        // Kumochi is in front for both key-ups, which is never asked.
        UI.with_borrow_mut(|ui| {
            for key in [Key::ChordSecond, Key::ChordFirst] {
                let event = Event::Key {
                    key,
                    edge: Edge::Up,
                };
                ui.key(event, fixture_modifier(event), || {
                    panic!("a key-up doesn't ask what is in front")
                });
            }
        });
        assert_eq!(seen(&bit, &wakes), (0, false));
        bit.clear();
        key(Key::ChordFirst, Edge::Down);
        assert_eq!(seen(&bit, &wakes), (1, true));
        disarm();
    }

    #[test]
    fn a_key_counts_only_in_another_process_s_window_and_wakes_once_a_watch() {
        let (bit, wakes) = watch(TalkHeld::default());
        // Kumochi's own window is in front for this one.
        let typed = Event::Key {
            key: OTHER,
            edge: Edge::Down,
        };
        UI.with_borrow_mut(|ui| ui.key(typed, None, || false));
        key(OTHER, Edge::Up);
        assert_eq!(wakes.len(), 0, "typed into Kumochi, and a key-up elsewhere");
        key(OTHER, Edge::Down);
        key(OTHER, Edge::Down);
        changed();
        assert_eq!(seen(&bit, &wakes), (1, true), "one wake for a watch");
        disarm();
    }

    #[test]
    fn lifecycle_changes_wake_but_the_deadline_does_not() {
        let (bit, wakes) = watch(TalkHeld([
            crate::input::PhysicalKey::new(0x1D),
            None,
            None,
            None,
        ]));
        UI.with_borrow_mut(|ui| ui.key(Event::Reset, None, || panic!("a reset asks nothing")));
        assert_eq!(seen(&bit, &wakes), (1, true));

        // The reset also gave the held key back: its next press is a fresh one.
        let (events, wakes) = wake();
        let bit = Changed::default();
        UI.with_borrow_mut(|ui| ui.armed = Some((bit.clone(), events)));
        key(Key::ChordFirst, Edge::Down);
        assert_eq!(seen(&bit, &wakes), (1, true));

        let lifecycle = |event| {
            UI.with_borrow_mut(|ui| {
                ui.key(event, None, || panic!("foreground is irrelevant"));
            });
        };
        let (bit, wakes) = watch(TalkHeld::default());
        changed();
        assert_eq!(seen(&bit, &wakes), (1, true));
        lifecycle(Event::Deadline);
        lifecycle(Event::Escape);
        assert_eq!(seen(&bit, &wakes), (0, true), "no second wake");

        for (event, expected) in [(Event::Escape, (1, true)), (Event::Deadline, (0, false))] {
            let (bit, wakes) = watch(TalkHeld::default());
            lifecycle(event);
            assert_eq!(seen(&bit, &wakes), expected, "{event:?}");
        }
        disarm();
    }

    #[test]
    fn a_notice_of_the_app_the_watch_began_over_keeps_the_marks_but_not_a_pending_capture() {
        let ours = std::process::id();
        // Process ids are multiples of four, so neither is this test's.
        let (editor, browser) = (ours.wrapping_add(4), ours.wrapping_add(8));
        let front = |process, read| UI.with_borrow_mut(|ui| ui.front(process, read));

        let (bit, wakes) = watch(TalkHeld::default());
        front(editor, Read::Seed);
        assert_eq!(
            (bit.is_set(), wakes.len()),
            (false, 0),
            "the seed is no notice"
        );
        // Kumochi's panel or picker takes the front: nothing at all.
        front(ours, Read::Notice);
        assert_eq!((bit.is_set(), wakes.len()), (false, 0));
        // It hands the front back, or another window of the editor comes forward.
        front(editor, Read::Notice);
        front(0, Read::Notice);
        assert_eq!(wakes.len(), 1, "one wake for the capture");
        assert!(!bit.take() && !bit.take_foreground(), "the marks stay");
        assert!(bit.take_click(), "a pending capture is invalidated");
        front(browser, Read::Notice);
        front(editor, Read::Notice);
        assert_eq!(wakes.len(), 2, "one more wake for the switch");
        assert!(!bit.take(), "not the plain change bit");
        assert!(bit.take_foreground());
        disarm();
    }

    /// Most switches bring a notice and an activation, in either order.
    #[test]
    fn an_activation_only_clears_whichever_signal_of_a_switch_comes_first() {
        let ours = std::process::id();
        let (editor, browser) = (ours.wrapping_add(4), ours.wrapping_add(8));
        let front = |process, read| UI.with_borrow_mut(|ui| ui.front(process, read));

        let (bit, wakes) = watch(TalkHeld::default());
        front(editor, Read::Seed);
        for unchanged in [editor, ours, 0, editor] {
            front(unchanged, Read::Activated);
            assert_eq!(
                (bit.is_set(), wakes.len()),
                (false, 0),
                "a pending capture is left alone"
            );
        }
        front(browser, Read::Notice);
        front(browser, Read::Activated);
        assert_eq!(wakes.len(), 1);
        assert!(bit.take_foreground());
        assert!(!bit.is_set(), "the activation added nothing");
        disarm();

        let (bit, wakes) = watch(TalkHeld::default());
        front(editor, Read::Seed);
        front(browser, Read::Activated);
        assert_eq!(wakes.len(), 1);
        assert!(bit.take_foreground());
        assert!(!bit.is_set(), "only the foreground bit");
        // The notice then finds the new app already known, as for another window of it.
        front(browser, Read::Notice);
        assert_eq!(wakes.len(), 2);
        assert!(!bit.take() && !bit.take_foreground());
        assert!(bit.take_click());
        disarm();
    }

    #[test]
    fn the_picker_takes_only_its_escape_before_the_watch() {
        let (bit, wakes) = watch(TalkHeld::default());
        super::heard(Event::Escape, None, Some(7));
        assert_eq!((bit.is_set(), wakes.len()), (false, 0));
        super::heard(Event::Escape, None, None);
        assert_eq!((bit.is_set(), wakes.len()), (true, 1));
        super::heard(Event::Escape, None, Some(7));
        assert_eq!((bit.is_set(), wakes.len()), (true, 1));
        disarm();
    }

    #[test]
    fn a_stopped_watch_hears_nothing_and_the_next_takes_its_own_keys_and_bit() {
        let (first, first_wakes) = watch(TalkHeld([
            crate::input::PhysicalKey::new(0x1D),
            None,
            None,
            None,
        ]));
        disarm();
        UI.with_borrow_mut(|ui| {
            ui.key(
                Event::Key {
                    key: OTHER,
                    edge: Edge::Down,
                },
                None,
                || panic!("a stopped watch doesn't ask what is in front"),
            );
        });
        changed();
        UI.with_borrow_mut(|ui| ui.key(Event::Reset, None, || true));
        assert_eq!(first_wakes.len(), 0);

        // The new release had no key down, so the old watch's held key is a fresh press now.
        let (second, second_wakes) = watch(TalkHeld::default());
        key(Key::ChordFirst, Edge::Down);
        assert_eq!(seen(&second, &second_wakes), (1, true));
        assert_eq!(seen(&first, &first_wakes), (0, false));
        disarm();
    }

    /// A custom chord's key is known by its identity alone, so its repeats are the hold's until it
    /// comes up. Mutation: exempt only the default's modifiers.
    #[test]
    fn a_held_custom_key_s_repeats_are_the_hold_s_until_it_comes_up() {
        let f6 = PhysicalKey::new(0x40);
        let (bit, wakes) = watch(TalkHeld([f6, None, None, None]));
        let f6 = Key::Other(f6.expect("a key"));
        key(f6, Edge::Down);
        assert_eq!(seen(&bit, &wakes), (0, false));
        key(f6, Edge::Up);
        key(f6, Edge::Down);
        assert!(seen(&bit, &wakes).1, "a fresh press changes the screen");
        disarm();
    }

    #[test]
    fn a_foreign_keyboard_and_an_unknown_key_cannot_borrow_the_held_modifier_exemption() {
        let own = PhysicalKey::new(0x1D);
        let held = TalkHeld([own, None, None, None]);
        let event = Event::Key {
            key: Key::ChordFirst,
            edge: Edge::Down,
        };
        for other in [PhysicalKey::new(512 + 0x1D), None] {
            let (bit, wakes) = watch(held);
            UI.with_borrow_mut(|ui| {
                ui.key(event, own, || {
                    panic!("retained physical repeat asks nothing")
                });
                ui.key(event, other, || true);
            });
            assert_eq!(seen(&bit, &wakes), (1, true));
            disarm();
        }
    }
}

//! The Mac's listener: the dock's event tap, focused on a shortcut editor's window while it is key
//! in the active app or hearing the saved custom chord from any app, behind the shared router. Both
//! readings are shell-core's (`MacKeys::focus_shortcut` and `listen_shortcut`).

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::message::ShortcutChord;
use kumochi_shell_core::input::shortcut::{
    self as shortcut_keys,
    binding::{Action, Route},
};
use kumochi_shell_core::platform::macos::keys::MacKeys;
use kumochi_shell_core::platform::macos::voice_over::VoiceOverWatch;
use nsh_core::NodeId;
use nsh_core::element::run_on_main_thread;
use nsh_platform_macos::native_view;
use nsh_platform_macos::objc2::MainThreadMarker;
use nsh_platform_macos::objc2::rc::Retained;
use nsh_platform_macos::objc2_app_kit::{NSApplication, NSWindow};

use super::Mac;
use crate::platform::keys::Legacy;
use crate::platform::listener::{Continuity, Listen, Router};
use crate::platform::shell::NativeEvent;

thread_local! {
    static ROUTER: Router<Mac> = const { Router::new() };
    static VOICE_OVER: std::cell::OnceCell<VoiceOverWatch> = const { std::cell::OnceCell::new() };
}

impl Listen for Mac {
    type Keys = MacKeys;
    /// The tap resets without naming a window.
    type Proxy = ();
    type Window = Retained<NSWindow>;

    fn fronted(node: NodeId) -> Option<Retained<NSWindow>> {
        let mtm = MainThreadMarker::new()?;
        native_view(mtm, node)
            .and_then(|view| view.window())
            .filter(|window| in_front(window))
    }

    fn reset(keys: &MacKeys, (): ()) {
        keys.reset_shortcut();
    }

    fn neutral(keys: &MacKeys) -> bool {
        keys.shortcut_neutral()
    }

    fn listen(keys: &Rc<MacKeys>, (): (), chord: ShortcutChord) -> bool {
        super::keys::follow(chord);
        keys.listen_shortcut(chord, super::keys::hear)
    }

    fn focus(
        keys: &MacKeys,
        window: &Retained<NSWindow>,
        chord: Option<ShortcutChord>,
        tell: impl Fn(shortcut_keys::Event, Instant) -> Option<Instant> + 'static,
    ) -> bool {
        let window = window.clone();
        keys.focus_shortcut(chord, move || in_front(&window), tell)
    }

    fn can_focus(keys: &MacKeys, window: &Retained<NSWindow>) -> bool {
        keys.can_focus_shortcut() && in_front(window)
    }
}

/// Whether `window` takes the keyboard now: it's key, and Kumochi is the active app.
fn in_front(window: &NSWindow) -> bool {
    MainThreadMarker::new()
        .is_some_and(|mtm| window.isKeyWindow() && NSApplication::sharedApplication(mtm).isActive())
}

pub(super) fn wire(tell: Sender<NativeEvent>) {
    ROUTER.with(|router| router.wire(tell));
}

/// Tells the pump whether `VoiceOver` runs, now and at each change, for the UI thread's life:
/// the shortcut section names its clash with a Control + Option chord.
pub(super) fn watch_voice_over(tell: Sender<NativeEvent>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    VOICE_OVER.with(|watch| {
        watch.get_or_init(|| {
            VoiceOverWatch::new(
                move |running| {
                    // A closed pump is quitting, and has no section left to tell.
                    tell.try_send(NativeEvent::VoiceOver(running)).ok();
                },
                mtm,
            )
        });
    });
}

/// Installs `to` on the UI thread, unless a newer route came first.
pub(super) fn route(to: Route) {
    drop(run_on_main_thread(move || {
        ROUTER.with(|router| router.install(to));
    }));
}

pub(super) fn press(
    opening: u64,
    node: Option<NodeId>,
    serial: u64,
    action: Action,
    live: Option<Arc<AtomicBool>>,
) {
    ROUTER.with(|router| router.press(opening, node, serial, action, live));
}

pub(super) fn armed(keys: &Rc<MacKeys>) {
    ROUTER.with(|router| router.armed(keys, ()));
}

pub(super) fn disarm() {
    ROUTER.with(Router::disarm);
}

/// The tap delivered `event`: one that breaks the keys' continuity ends the default's lease,
/// which the keys take again once they prove neutral.
pub(super) fn heard(event: kumochi_shell_core::input::Event, keys: &MacKeys) {
    let continuity = if event.breaks_continuity() {
        Continuity::Broke
    } else {
        Continuity::Kept
    };
    ROUTER.with(|router| router.heard(continuity, keys));
}

pub(super) fn legacy() -> Legacy {
    ROUTER.with(Router::legacy)
}

//! Windows' listener: the dock's Raw Input keys, focused on an editor's window while it is in front
//! or hearing the saved custom chord from any, behind the shared router.

use std::{
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

use async_channel::Sender;
use kumochi_protocol::message::ShortcutChord;
use kumochi_shell_core::{
    input::shortcut::{
        self as shortcut_keys,
        binding::{Action, Route},
    },
    link::LinkHandle,
    platform::{keys::dispatch::Keys, presence::focus},
    voice::gates::CutView,
};
use nsh_core::{NodeId, element::run_on_main_thread};
use nsh_platform_windows::element_bounds;
use windows::Win32::Foundation::HWND;

pub(super) use crate::platform::keys::Legacy;
use crate::platform::{
    listener::{Continuity, Listen, Router},
    shell::NativeEvent,
};

thread_local! {
    static ROUTER: Router<super::Windows> = const { Router::new() };

    #[cfg(test)]
    pub(super) static NEXT_NEUTRAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Listen for super::Windows {
    type Keys = Keys;
    /// The dock's proxy window, which a reset's release goes to.
    type Proxy = HWND;
    type Window = HWND;

    fn fronted(node: NodeId) -> Option<HWND> {
        element_bounds(node)
            .map(|bounds| bounds.window)
            .filter(|&window| window == focus::foreground())
    }

    fn reset(keys: &Keys, proxy: HWND) {
        keys.reset_shortcut(proxy);
    }

    fn neutral(keys: &Keys) -> bool {
        #[cfg(test)]
        if NEXT_NEUTRAL.take() {
            return true;
        }
        keys.shortcut_neutral()
    }

    fn listen(keys: &Rc<Keys>, proxy: HWND, chord: ShortcutChord) -> bool {
        super::keys::follow(chord);
        let weak = Rc::downgrade(keys);
        keys.listen_shortcut(chord, move |event, at| {
            super::keys::hear(proxy, &weak, event, at)
        })
    }

    fn focus(
        keys: &Keys,
        window: &HWND,
        chord: Option<ShortcutChord>,
        tell: impl Fn(shortcut_keys::Event, Instant) -> Option<Instant> + 'static,
    ) -> bool {
        keys.focus_shortcut(*window, chord, tell)
    }

    fn can_focus(keys: &Keys, window: &HWND) -> bool {
        keys.can_focus_shortcut(*window)
    }
}

pub(super) fn wire(tell: Sender<NativeEvent>) {
    ROUTER.with(|router| router.wire(tell));
}

impl crate::platform::Keys for super::Windows {
    /// Plain Esc is the dock keys' own hotkey.
    const PLAIN_ESCAPE: crate::platform::EscapeSource = crate::platform::EscapeSource::Keys;

    fn watch(link: LinkHandle, route: Sender<NativeEvent>, cuts: CutView) {
        super::keys::watch(link, route, cuts);
    }

    fn wire(route: Sender<NativeEvent>) {
        wire(route);
    }

    fn route(to: Route) {
        drop(run_on_main_thread(move || {
            ROUTER.with(|router| router.install(to));
        }));
    }

    fn escape(ask: crate::platform::shell::EscapeAsk) {
        super::keys::escape(ask);
    }

    fn release_talk(gesture: kumochi_protocol::message::GestureId) {
        super::keys::release_talk(gesture);
    }

    fn press(
        opening: u64,
        node: Option<NodeId>,
        serial: u64,
        action: Action,
        live: Option<Arc<AtomicBool>>,
    ) {
        ROUTER.with(|router| router.press(opening, node, serial, action, live));
    }
}

pub(super) fn armed(keys: &Rc<Keys>, proxy: HWND) {
    ROUTER.with(|router| router.armed(keys, proxy));
}

pub(super) fn disarm() {
    ROUTER.with(Router::disarm);
}

/// The keys heard a message, after delivering what it meant; `continuity` is whether their
/// shortcut epoch stayed put.
pub(super) fn heard(continuity: Continuity, keys: &Keys) {
    ROUTER.with(|router| router.heard(continuity, keys));
}

/// Installs `route` at once, as the engine thread's task would.
#[cfg(test)]
pub(super) fn install(route: Route) {
    ROUTER.with(|router| router.install(route));
}

pub(super) fn legacy() -> Legacy {
    ROUTER.with(Router::legacy)
}

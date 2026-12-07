//! The root's helpers that name no system: the windows it opens and what it may do, the UI
//! thread's asks, and the host of the shortcut section. The root, the typing panel and the pop-out
//! use them on every system.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use kumochi_protocol::constants;
use kumochi_shell_core::input::shortcut::binding::Action;
use nsh_core::access::{Capabilities, WindowsGrant};
use nsh_core::desktop::{
    WindowAttributes, WindowFrameStyle, WindowKind, WindowLevel, WindowPointerEvents,
};
use nsh_core::element::{
    AnyElement, IntoElement, Owner, element_ref, global, px, run_on_main_thread, spawn, timer_until,
};

use crate::platform::shell::before;
use crate::platform::shortcut::{self, Section};
use crate::platform::{Keys as _, Os};

static NEXT_OPENING: AtomicU64 = AtomicU64::new(0);

/// The app window's frame: a normal, resizable window with a taskbar entry, whose close press the
/// pump decides.
pub(crate) fn app_window_attributes() -> WindowAttributes {
    let mut attrs = WindowAttributes::default();
    attrs.title = Some(constants::DISPLAY_NAME.to_owned());
    attrs.min_size = Some(Some(nsh_core::element::size(px(520.0), px(480.0))));
    attrs.close_on_press = Some(false);
    attrs.taskbar = Some(true);
    attrs.resizable = Some(true);
    attrs
}

/// How long the app window may take to appear before the pump hears it never will.
// shortcut: a budget, not a measured bound; a window normally opens within a frame or two.
pub(crate) const APP_SHOWN_BY: Duration = Duration::from_secs(5);

/// Runs `task` on the UI thread after the batches before it, and again behind a dock turn it finds
/// open, then hands `then` its answer from a task `root` owns: `Some(None)` if it never comes
/// back, and `None` if `due` comes first, which ends the task there; the closure still runs, and
/// whatever the pump asks next is queued behind it.
pub(crate) fn ask<T: Send + 'static>(
    task: impl FnOnce() -> Option<T> + Clone + Send + 'static,
    due: Option<Instant>,
    root: Owner,
    then: impl FnOnce(Option<Option<T>>) + 'static,
) {
    let mut reply = Box::pin(run_on_main_thread(task.clone()));
    root.run(|| {
        spawn(async move {
            let answered = loop {
                let answered = match due {
                    Some(due) => before(reply.as_mut(), timer_until(due)).await,
                    None => Some(reply.as_mut().await),
                };
                match answered {
                    Some(Ok(None)) => reply = Box::pin(run_on_main_thread(task.clone())),
                    answered => break answered.map(|answer| answer.ok().flatten()),
                }
            };
            then(answered);
        })
    });
}

/// The main window, the dock: hidden until its first placement, frameless, never focused or
/// activated, above the dock level, click-through, transparent and off the taskbar, and fixed but
/// for where the shell puts it.
pub(crate) fn dock_window_attributes() -> WindowAttributes {
    let mut attributes = WindowAttributes::default();
    // A close press asks the one quit instead of closing at once.
    attributes.close_on_press = Some(false);
    attributes.frame = Some(WindowFrameStyle::None);
    for off in [
        &mut attributes.resizable,
        &mut attributes.movable,
        &mut attributes.minimizable,
        &mut attributes.maximizable,
        &mut attributes.focusable,
        &mut attributes.activate,
        &mut attributes.taskbar,
        &mut attributes.shadow,
    ] {
        *off = Some(false);
    }
    attributes.level = Some(WindowLevel::AboveDock);
    attributes.pointer_events = Some(WindowPointerEvents::None);
    attributes.transparent = Some(true);
    attributes
}

pub(crate) fn app_capabilities() -> Capabilities {
    let mut windows = WindowsGrant::default();
    windows.overlay = true;
    windows.kinds = vec![WindowKind::Normal, WindowKind::Panel];
    windows.max = Some(4);
    let mut capabilities = Capabilities::default();
    capabilities.application = true;
    capabilities.clipboard = true;
    capabilities.windows = Some(windows);
    capabilities
}

/// Each mounted section owns an opening, including a revisit in the same window.
pub(crate) fn shortcut_section() -> AnyElement {
    let opening = NEXT_OPENING.fetch_add(1, Ordering::Relaxed) + 1;
    let model = global::<Section>();
    let window = nsh_core::element::desktop::current_window();
    let area = element_ref();
    let current = Rc::new(RefCell::new(None::<Arc<AtomicBool>>));
    shortcut::section(model, area, move |serial, action| {
        if action != Action::Leave && !window.state().is_some_and(|state| state.focused) {
            return;
        }
        let live = match action {
            Action::Capture | Action::Try | Action::Restore => {
                let next = Arc::new(AtomicBool::new(true));
                if let Some(old) = current.replace(Some(Arc::clone(&next))) {
                    old.store(false, Ordering::Release);
                }
                Some(next)
            }
            Action::Save => current.borrow().clone(),
            Action::Leave => {
                if let Some(old) = current.take() {
                    old.store(false, Ordering::Release);
                }
                None
            }
        };
        let node = (action != Action::Leave).then(|| area.node()).flatten();
        drop(run_on_main_thread(move || {
            Os::press(opening, node, serial, action, live);
        }));
    })
    .into_element()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use nsh_core::access::Access;
    use nsh_core::element::{
        Component, NoEvent, ParentElement, Root, Scope, image, video, view, web_view,
    };
    use nsh_core::{Core, MountItem, NativeProps, Points, Size, WebSource};

    use super::*;

    #[test]
    fn the_window_grant_admits_the_click_through_dock_and_its_typing_panel() {
        let access = nsh_core::access::Access {
            declared: app_capabilities(),
            granted: None,
        };
        assert_eq!(
            access.check_window(WindowKind::Normal, &dock_window_attributes(), 0),
            Ok(())
        );
        assert_eq!(
            access.check_window(WindowKind::Panel, &WindowAttributes::default(), 1),
            Ok(())
        );
        assert_eq!(
            access.check_window(WindowKind::Normal, &app_window_attributes(), 2),
            Ok(()),
            "the setup and maintenance host still has a slot"
        );
        assert_eq!(
            access.check_window(WindowKind::Normal, &app_window_attributes(), 3),
            Ok(()),
            "the pop-out has a separate normal window slot"
        );
        assert!(access.allows_application(), "the root owns explicit quit");
    }

    #[test]
    fn the_dock_window_is_a_click_through_overlay_that_never_takes_focus() {
        let a = dock_window_attributes();
        assert_eq!(
            (
                a.close_on_press,
                a.frame,
                a.level,
                a.pointer_events,
                a.transparent
            ),
            (
                Some(false),
                Some(WindowFrameStyle::None),
                Some(WindowLevel::AboveDock),
                Some(WindowPointerEvents::None),
                Some(true)
            )
        );
        assert_eq!(
            [
                a.resizable,
                a.movable,
                a.minimizable,
                a.maximizable,
                a.focusable,
                a.activate,
                a.taskbar,
                a.shadow
            ],
            [Some(false); 8]
        );
        assert_eq!(
            a.closable, None,
            "the quit's close route is the framework's own"
        );
    }

    const REMOTE: &str = "https://example.invalid/kumo";

    struct Remote;

    impl Component for Remote {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            view()
                .child(image(REMOTE))
                .child(video(REMOTE.to_owned()))
                .child(web_view(REMOTE.to_owned()))
        }
    }

    /// The sources a remote image, video and web view mount with under `access`.
    fn remote_sources(access: Access) -> Vec<Option<String>> {
        let mut core = Core::new(
            crate::platform::TextEngine::default(),
            Size::new(Points(440.0), Points(500.0)),
        );
        core.set_access(Arc::new(access));
        core.mount_root(&Root::new::<Remote>(|| ()));
        core.commit()
            .expect("mounted")
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Image { source, .. } => {
                    Some(source.as_ref().map(|source| source.uri.to_string()))
                }
                MountItem::NativeProps {
                    props: NativeProps::Video(props),
                    ..
                } => Some(props.source.as_deref().map(str::to_owned)),
                MountItem::NativeProps {
                    props: NativeProps::WebView(props),
                    ..
                } => Some(match &props.source {
                    WebSource::Uri(uri) => Some(uri.to_string()),
                    _ => None,
                }),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_roots_capabilities_refuse_every_remote_source() {
        // As the engine builds a Rust app's access from its root's declared capabilities.
        let access = Access {
            declared: app_capabilities(),
            granted: None,
        };
        assert_eq!(remote_sources(access), [None, None, None]);
    }

    #[test]
    fn a_root_that_declares_nothing_would_load_every_remote_source() {
        assert_eq!(
            remote_sources(Access::all()),
            [
                Some(REMOTE.to_owned()),
                Some(REMOTE.to_owned()),
                Some(REMOTE.to_owned())
            ]
        );
    }
}

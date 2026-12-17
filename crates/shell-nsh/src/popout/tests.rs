use kumochi_shell_core::presence::wanted::{Effect, Event, Surfaces};
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_core::desktop::{
    DesktopCommand, Display, DisplayId, OpenWindow, WindowMode, WindowPlacement,
};
use nsh_core::element::{Component, Environment, NoEvent, Root, Runtime, Scope, computed, point};
use nsh_core::geometry::Bounds;
use nsh_core::platform::Os;
use nsh_core::storage::Storage;
use nsh_core::{Command, Core, MountItem, Points};

use super::*;
use crate::platform::shell::Told;

fn generation() -> Generation {
    let [Some(Effect::ShowWindow { generation, .. }), ..] =
        Surfaces::default().step(Instant::now(), Event::OpenWindow(Tab::Tasks))
    else {
        panic!("a window was asked");
    };
    generation
}

#[test]
fn a_queued_window_restore_loses_authority_when_the_session_retires() {
    use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED, TEST_BINDING};
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::link::Session;

    let _fixture = TEST_BINDING.lock().expect("shortcut test fixture");
    let session = Session::detached(3, Incarnation(1));
    let request = ShortcutRestore {
        lease: PairedLease(
            Lease {
                serial: 7,
                epoch: 41,
            },
            session.clone(),
        ),
        retired: Arc::default(),
        landing: Landing::Tab(Tab::Chat),
    };
    REQUESTED.store(7, Ordering::SeqCst);
    ACTIVE.store(41, Ordering::SeqCst);
    let admitted = request.current();
    session.close();
    let retired = request.current();
    ACTIVE.store(0, Ordering::SeqCst);
    REQUESTED.store(0, Ordering::SeqCst);
    assert_eq!((admitted, retired), (true, false));
}

struct BackgroundRestore<const REFUSED_SHORTCUT: bool>;

impl<const REFUSED_SHORTCUT: bool> Component for BackgroundRestore<REFUSED_SHORTCUT> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Minimized,
        }));
        let header = Header::mounted(view.selected(Landing::Tab(Tab::Tasks)));
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            writer: Cell::default(),
        })));
        if REFUSED_SHORTCUT {
            refuse_shortcut(&popout);
        }
        let bounds = rect(100.0, 80.0, 920.0, 720.0);
        let restored = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        popout.report_state(Some(restored));
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Window(WindowEvent::Report(current, WindowReport::Shown))) if current == generation
        ));
        assert!(header.admitted.get_untracked());
        assert_eq!(header.navigation.get_untracked().tab(), Tab::Tasks);
        let mut focused = restored;
        focused.focused = true;
        popout.report_state(Some(focused));
        assert_eq!(header.navigation.get_untracked().tab(), Tab::Tasks);
        assert!(
            reports.is_empty(),
            "focus alone did not report a second restore"
        );
        nsh_core::element::text("restored")
    }
}

fn refuse_shortcut(popout: &Popout) {
    use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED, TEST_BINDING};
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::link::Session;

    let _fixture = TEST_BINDING.lock().expect("shortcut test fixture");
    let request = ShortcutRestore {
        lease: PairedLease(
            Lease {
                serial: u64::MAX,
                epoch: 41,
            },
            Session::detached(3, Incarnation(1)),
        ),
        retired: Arc::default(),
        landing: Landing::Tab(Tab::Chat),
    };
    let serial = REQUESTED.swap(u64::MAX, Ordering::SeqCst);
    let active = ACTIVE.swap(41, Ordering::SeqCst);
    let live = request.current();
    popout.shortcut.replace(Some(request.clone()));
    popout.finish_shortcut(&request, Some(false));
    ACTIVE.store(active, Ordering::SeqCst);
    REQUESTED.store(serial, Ordering::SeqCst);
    assert!(live, "only the native failure can retire this attempt");
    assert!(popout.shortcut.borrow().is_none());
}

#[test]
fn a_minimized_window_restores_in_the_background_without_selecting_a_tab() {
    mount_restore::<false>();
}

#[test]
fn a_failed_shortcut_cannot_select_a_tab_on_later_manual_focus() {
    mount_restore::<true>();
}

fn mount_restore<const REFUSED_SHORTCUT: bool>() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<BackgroundRestore<REFUSED_SHORTCUT>>(|| ()));
    let batch = core.commit().expect("the restored window fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "restored"
    )));
}

#[test]
fn minimized_state_is_not_a_hide_receipt_and_a_late_receipt_cannot_close_a_reopen() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let popout = Popout::new(
        Owner::detached(),
        natives,
        ViewState::new(),
        signal(Mood::Ready),
        Settings::new(crate::platform::shortcut_section),
        HeaderKumo {
            facts: computed(|| Told::UNLINKED),
            spoken: VoiceLevel::default(),
        },
    );
    let generation = generation();
    popout.life.set(Some(Life {
        generation,
        stage: Stage::Hiding,
    }));
    let mut minimized = WindowState::default();
    minimized.minimized = true;
    popout.report_state(Some(minimized));
    assert!(
        reports.is_empty(),
        "the minimized taskbar entry can still be visible"
    );
    popout.finish_hide(generation, false);
    assert!(
        matches!(reports.try_recv(), Ok(NativeEvent::Window(WindowEvent::Report(current, WindowReport::Closed))) if current == generation)
    );
    popout.life.set(Some(Life {
        generation,
        stage: Stage::Opening,
    }));
    popout.finish_hide(generation, true);
    assert!(reports.is_empty(), "a late hide cannot close an arrival");
}

#[test]
fn an_unconfirmed_hide_closes_the_window_and_a_confirmed_one_keeps_it() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let popout = Popout::new(
        Owner::detached(),
        natives,
        ViewState::new(),
        signal(Mood::Ready),
        Settings::new(crate::platform::shortcut_section),
        HeaderKumo {
            facts: computed(|| Told::UNLINKED),
            spoken: VoiceLevel::default(),
        },
    );
    let generation = generation();
    for (hidden, kept) in [(true, true), (false, false)] {
        // The framework's app-root ref has no platform window and ignores close requests.
        popout
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Hiding,
        }));
        popout.finish_hide(generation, hidden);
        assert_eq!(popout.window.borrow().is_some(), kept, "hidden: {hidden}");
        assert!(
            matches!(reports.try_recv(), Ok(NativeEvent::Window(WindowEvent::Report(current, WindowReport::Closed))) if current == generation)
        );
    }
}

#[test]
fn minimizing_a_window_before_its_first_focus_refuses_the_arrival() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (natives, reports) = async_channel::unbounded();
    let popout = Popout::new(
        Owner::detached(),
        natives,
        ViewState::new(),
        signal(Mood::Ready),
        Settings::new(crate::platform::shortcut_section),
        HeaderKumo {
            facts: computed(|| Told::UNLINKED),
            spoken: VoiceLevel::default(),
        },
    );
    let generation = generation();
    popout.life.set(Some(Life {
        generation,
        stage: Stage::Opening,
    }));
    let mut minimized = WindowState::default();
    minimized.minimized = true;
    popout.report_state(Some(minimized));
    assert!(
        matches!(reports.try_recv(), Ok(NativeEvent::Window(WindowEvent::Report(current, WindowReport::Closed))) if current == generation)
    );
    assert!(popout.life.get_untracked().is_none());
}

struct Remembered<const X: i32>;

impl<const X: i32> Component for Remembered<X> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        if X != 0 {
            Storage::set_item(
                "nsh.window:popout",
                format!(r#"{{"bounds":{{"origin":{{"x":{X},"y":150}},"size":{{"width":805,"height":610}}}}}}"#),
            ).expect("the saved placement");
        }
        view().child(declaration().content(view))
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Points> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

fn opens<const X: i32>() -> OpenWindow {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(1.0), px(1.0)),
    );
    core.set_environment(Environment {
        os: Os::Windows,
        ..Environment::default()
    });
    let mut primary = Display::default();
    primary.id = DisplayId::from_name(b"primary");
    primary.primary = true;
    primary.bounds = rect(0.0, 0.0, 1600.0, 1000.0);
    primary.visible_bounds = rect(0.0, 0.0, 1600.0, 970.0);
    core.set_displays(vec![primary].into());
    core.mount_root(&Root::new::<Remembered<X>>(|| ()));
    core.commit()
        .expect("the window mounted")
        .items
        .into_iter()
        .find_map(|item| {
            if let MountItem::Command {
                command: Command::Desktop(command),
                ..
            } = item
                && let DesktopCommand::OpenWindow(open) = *command
            {
                Some(*open)
            } else {
                None
            }
        })
        .expect("the platform's open-window request")
}

#[test]
fn first_open_centers_on_primary_and_kept_bounds_must_be_reachable() {
    let fresh = opens::<0>();
    assert_eq!(fresh.options.kind, WindowKind::Normal);
    assert_eq!(fresh.options.default_position, Some(WindowPosition::Center));
    assert_eq!(
        fresh.options.display,
        Some(DisplayId::from_name(b"primary"))
    );
    assert_eq!(fresh.options.default_size, Some(size(px(920.0), px(720.0))));
    assert_eq!(
        fresh.options.attributes.min_size,
        Some(Some(size(px(520.0), px(480.0))))
    );
    assert_eq!(fresh.options.attributes.taskbar, Some(true));
    assert_eq!(fresh.placement, None);
    assert_eq!(
        opens::<120>().placement.map(|p| p.bounds),
        Some(rect(120.0, 150.0, 805.0, 610.0))
    );
    assert_eq!(
        opens::<1700>().placement.map(|p| p.bounds),
        Some(rect(397.5, 180.0, 805.0, 610.0))
    );
}

struct OpeningWithoutFocus;

impl Component for OpeningWithoutFocus {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Opening,
        }));
        popout.focus_landing.set(Some(Landing::Tab(Tab::Settings)));
        let header = Header::mounted(view.selected(Landing::Tab(Tab::Settings)));
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            writer: Cell::default(),
        })));
        let bounds = rect(100.0, 80.0, 520.0, 760.0);
        let shown = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        assert!(shown.visible && !shown.focused);
        popout.report_state(Some(shown));
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Window(WindowEvent::Report(current, WindowReport::Shown))) if current == generation
        ));
        assert!(
            header.admitted.get_untracked(),
            "visible contents show without focus"
        );
        assert!(matches!(
            popout.life.get_untracked(),
            Some(Life { generation: current, stage: Stage::Shown }) if current == generation
        ));
        assert_eq!(
            popout.focus_landing.get(),
            Some(Landing::Tab(Tab::Settings)),
            "the tab still waits for focus"
        );
        let mut focused = shown;
        focused.focused = true;
        popout.report_state(Some(focused));
        assert!(
            reports.is_empty(),
            "focus after admission reports nothing more"
        );
        assert_eq!(popout.focus_landing.get(), None);
        nsh_core::element::text("shown")
    }
}

#[test]
fn an_opening_window_shows_its_contents_when_visible_though_focus_never_comes() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<OpeningWithoutFocus>(|| ()));
    let batch = core.commit().expect("the opening window fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "shown"
    )));
}

struct ReusedWithoutFocus;

impl Component for ReusedWithoutFocus {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (natives, reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Shown,
        }));
        popout
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        let header = Header::mounted(view.selected(Landing::Tab(Tab::Tasks)));
        header.admitted.set(true);
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            writer: Cell::default(),
        })));
        popout.show(generation, Landing::Tab(Tab::Settings));
        assert_eq!(header.navigation.get_untracked().tab(), Tab::Settings);
        assert!(header.admitted.get_untracked(), "the contents stay shown");
        assert_eq!(
            popout.focus_landing.get(),
            Some(Landing::Tab(Tab::Settings)),
            "the field still waits for focus"
        );
        assert!(reports.is_empty(), "a reuse reports nothing new");
        nsh_core::element::text("reused")
    }
}

struct RefusedLandingThenRestore;

impl Component for RefusedLandingThenRestore {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED, TEST_BINDING};
        use kumochi_protocol::message::Incarnation;
        use kumochi_shell_core::link::Session;
        use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};

        let _fixture = TEST_BINDING.lock().expect("shortcut test fixture");
        let (natives, _reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Shown,
        }));
        popout
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        let header = Header::mounted(view.selected(Landing::Tab(Tab::Chat)));
        header.admitted.set(true);
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            writer: Cell::default(),
        })));
        // The tray asks for a Settings row, but the window never gets focus.
        let landing = Landing::Settings(SettingsTarget::Row(Row::ShowScreen));
        popout.show(generation, landing);
        let bounds = rect(100.0, 80.0, 920.0, 720.0);
        let state = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        popout.report_state(Some(state));
        assert_eq!(
            popout.focus_landing.get(),
            Some(landing),
            "a refused focus keeps the landing"
        );
        // The window shortcut then owns the next focus.
        let request = ShortcutRestore {
            lease: PairedLease(
                Lease {
                    serial: 7,
                    epoch: 41,
                },
                Session::detached(3, Incarnation(1)),
            ),
            retired: Arc::default(),
            landing: Landing::Tab(Tab::Chat),
        };
        REQUESTED.store(7, Ordering::SeqCst);
        ACTIVE.store(41, Ordering::SeqCst);
        popout.restore_shortcut(generation, Landing::Tab(Tab::Chat), request.lease);
        assert_eq!(
            popout.focus_landing.get(),
            None,
            "the restore takes the landing"
        );
        let pending = popout.shortcut.borrow().clone().expect("the restore waits");
        popout.finish_shortcut(&pending, Some(true));
        let mut focused = state;
        focused.focused = true;
        popout.report_state(Some(focused));
        ACTIVE.store(0, Ordering::SeqCst);
        REQUESTED.store(0, Ordering::SeqCst);
        assert_eq!(
            header.navigation.get_untracked().tab(),
            Tab::Chat,
            "the shortcut's tab lands, not the refused row"
        );
        nsh_core::element::text("landed")
    }
}

struct SettingsLandingBecomesRow;

impl Component for SettingsLandingBecomesRow {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED, TEST_BINDING};
        use kumochi_protocol::message::Incarnation;
        use kumochi_shell_core::link::Session;
        use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};

        let _fixture = TEST_BINDING.lock().expect("shortcut test fixture");
        let (natives, _reports) = async_channel::unbounded();
        let view = ViewState::new();
        let popout = Popout::new(
            Owner::detached(),
            natives,
            view,
            signal(Mood::Ready),
            Settings::new(crate::platform::shortcut_section),
            HeaderKumo {
                facts: computed(|| Told::UNLINKED),
                spoken: VoiceLevel::default(),
            },
        );
        let generation = generation();
        popout.life.set(Some(Life {
            generation,
            stage: Stage::Shown,
        }));
        popout
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        let header = Header::mounted(view.selected(Landing::Tab(Tab::Chat)));
        header.admitted.set(true);
        popout.mounted.replace(Some(Rc::new(Mounted {
            header,
            field: element_ref(),
            writer: Cell::default(),
        })));
        let landing = Landing::Settings(SettingsTarget::Row(Row::ShowScreen));
        popout.show(generation, landing);
        let bounds = rect(100.0, 80.0, 920.0, 720.0);
        let mut focused =
            WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        focused.focused = true;
        popout.report_state(Some(focused));
        assert_eq!(
            header.row.get(),
            Some(Row::ShowScreen),
            "a shown landing becomes the row focus"
        );
        header.row.set(None);
        let request = ShortcutRestore {
            lease: PairedLease(
                Lease {
                    serial: 7,
                    epoch: 41,
                },
                Session::detached(3, Incarnation(1)),
            ),
            retired: Arc::default(),
            landing,
        };
        REQUESTED.store(7, Ordering::SeqCst);
        ACTIVE.store(41, Ordering::SeqCst);
        popout.restore_shortcut(generation, landing, request.lease);
        let pending = popout.shortcut.borrow().clone().expect("the restore waits");
        popout.finish_shortcut(&pending, Some(true));
        ACTIVE.store(0, Ordering::SeqCst);
        REQUESTED.store(0, Ordering::SeqCst);
        assert_eq!(
            header.row.get(),
            Some(Row::ShowScreen),
            "a restored shortcut lands its row"
        );
        nsh_core::element::text("rowed")
    }
}

/// A Settings landing becomes the row focus, both from a shown window and from a restored
/// shortcut. Mutation: either `n.settings(Some(target))` becomes `n.settings(None)`.
#[test]
fn a_settings_landing_becomes_the_row_focus() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<SettingsLandingBecomesRow>(|| ()));
    let batch = core.commit().expect("the row landing fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "rowed"
    )));
}

/// A refused landing is dropped when the window shortcut restores: the shortcut's tab lands,
/// not the old row. Mutation: clear the tab alone, leaving the row pending.
#[test]
fn a_restored_shortcut_drops_a_refused_landing() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<RefusedLandingThenRestore>(|| ()));
    let batch = core.commit().expect("the restored landing fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "landed"
    )));
}

/// A tray open that reuses a shown pop-out for another tab shows that tab at once, though focus
/// is refused; only the tab's field waits for focus. Mutation: select the tab only on a fresh
/// generation.
#[test]
fn a_reused_window_shows_the_requested_tab_though_focus_never_comes() {
    let mut core = Core::new(
        crate::platform::TextEngine::default(),
        size(px(520.0), px(600.0)),
    );
    core.mount_root(&Root::new::<ReusedWithoutFocus>(|| ()));
    let batch = core.commit().expect("the reused window fixture mounted");
    assert!(batch.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "reused"
    )));
}

use std::cell::Cell;
use std::future::{pending, ready};
use std::task::{Context, Poll, Waker};

use kumochi_shell_core::platform::presence::WindowError;
use kumochi_shell_core::platform::presence::focus::Foreground;
use kumochi_shell_core::presence::exclusion::machine::Slot;
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::navigation::{Intent, Section, SettingsTarget};
use kumochi_shell_core::presence::surface::{Outcome, SurfaceId};
use nsh_core::element::{Component, Environment, NoEvent, Root, Runtime, Scope};
use nsh_core::keymap::{KeyMatch, Keystroke};
use nsh_core::platform::Os;
use nsh_core::{
    AccessibilityRole, Command, Core, EventKind, EventPayload, MountItem, NodeId, PayloadValue,
    Points, PressEvent, ROOT_ID, Size,
};
use nsh_platform_windows::DWriteTextEngine;
use windows::Win32::Foundation::HWND;

use super::super::binding::tests::{Window, panel_under};
use super::super::dock::tests::inside;
use super::menu::{Handoff, Menu};
use super::serving::{Claim, SERVING, Serving, location};
use super::*;

#[test]
fn a_queued_shortcut_open_loses_authority_before_it_can_take_focus() {
    use crate::platform::shortcut::{ACTIVE, Lease, REQUESTED, TEST_BINDING};
    use kumochi_protocol::message::Incarnation;
    use kumochi_shell_core::link::Session;
    use std::sync::atomic::Ordering;

    let _fixture = TEST_BINDING.lock().expect("shortcut test fixture");
    let now = Instant::now();
    let due = now + ANSWER;
    let (stop, _stopped) = async_channel::bounded(1);
    let permit = Lease {
        serial: 7,
        epoch: 41,
    };
    let pair = Session::detached(3, Incarnation(1));
    let arrival = Arrival {
        opening: 1,
        due,
        stop,
        shortcut: Some(PairedLease(permit, pair.clone())),
    };
    REQUESTED.store(7, Ordering::SeqCst);
    ACTIVE.store(41, Ordering::SeqCst);
    let admitted = arrival.live(now);
    pair.alive().store(false, Ordering::Release);
    let late = arrival.live(now);
    ACTIVE.store(0, Ordering::SeqCst);
    REQUESTED.store(0, Ordering::SeqCst);
    assert_eq!((admitted, late), (true, false));
}

/// A top-level window of the test's thread, 0x0 and shown without activation, as the pin
/// shows the panel.
fn shown() -> Window {
    let window = Window::top_level();
    shape::make_passive(window.0);
    presence::place(window.0, [0, 0, 0, 0]).expect("shown");
    window
}

/// An activation that counts its calls and takes nothing.
fn counted(tries: &Cell<u32>) -> impl Fn(HWND) -> Result<Option<Foreground>, WindowError> {
    move |_| {
        tries.set(tries.get() + 1);
        Ok(None)
    }
}

/// Serves `opening`; the tests have no dock to measure.
fn serve(opening: u64) {
    let frame = frame(opening, Position::Center);
    assert!(matches!(frame, Some(Err(WindowError::NotWin32))), "no dock");
}

fn hidden<const RESTORE: bool>(opening: u64) -> Option<bool> {
    hide(&TypingAsk::Hide {
        opening,
        restore: RESTORE,
    })
}

#[test]
fn header_navigation_waits_for_activation_and_drops_older_window_callbacks() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let now = Instant::now();
    let nav = signal(Navigation::default());
    let retired = Header {
        navigation: nav,
        admitted: signal(false),
        targets: None,
    };
    panel.window_life.set(Some(2));
    panel.header.set(Some(retired));
    let (_arrival, _stopped) = panel.begin(2, now);
    for stage in [Admission::Focusing, Admission::Confirming] {
        panel.admission.set(stage);
        retired.navigate(None, panel.view, |n| {
            n.choose(Tab::Tasks, Intent::Activated)
        });
        assert_eq!(nav.get_untracked().tab(), Tab::Chat, "tab press");
        retired.navigate(None, panel.view, |n| n.settings(None));
        assert_eq!(nav.get_untracked().tab(), Tab::Chat, "Ctrl+,");
        assert!(reports.is_empty());
    }

    panel.finish(2, TypingEvent::Activated(2), now);
    panel.finish(2, TypingEvent::Activated(2), now);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Activated(2)))
    ));
    assert!(reports.is_empty(), "one outcome");

    panel.discard();
    let replacement = Header {
        navigation: signal(Navigation::default()),
        admitted: signal(false),
        targets: None,
    };
    let (_arrival, _stopped) = panel.begin(3, now);
    panel.window_life.set(Some(3));
    panel.header.set(Some(replacement));
    panel.finish(3, TypingEvent::Activated(3), now);

    retired.navigate(None, panel.view, |n| {
        n.choose(Tab::Tasks, Intent::Activated)
    });
    assert_eq!(nav.get_untracked().tab(), Tab::Chat, "discarded window");
    replacement.navigate(None, panel.view, |n| n.settings(None));
    assert_eq!(
        replacement.navigation.get_untracked().tab(),
        Tab::Settings,
        "current window"
    );

    assert!(
        panel
            .end_opening(&TypingAsk::Hide {
                opening: 3,
                restore: false,
            })
            .is_some()
    );
    replacement.navigate(None, panel.view, |n| {
        n.choose(Tab::Tasks, Intent::Activated)
    });
    assert_eq!(
        replacement.navigation.get_untracked().tab(),
        Tab::Settings,
        "closing no longer owns input"
    );
}

#[test]
fn reopening_the_same_window_returns_to_chat_and_requires_fresh_admission() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, _reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let now = Instant::now();
    let nav = signal(Navigation::default());
    panel.window_life.set(Some(1));
    let header = Header {
        navigation: nav,
        admitted: signal(false),
        targets: None,
    };
    panel.header.set(Some(header));
    let (_first, _stopped) = panel.begin(1, now);
    panel.finish(1, TypingEvent::Activated(1), now);
    header.navigate(None, panel.view, |n| {
        n.settings(Some(SettingsTarget::Section(Section::Privacy)))
    });
    assert_eq!(nav.get_untracked().tab(), Tab::Settings);

    let (_second, _stopped) = panel.begin(2, now);
    header.navigate(None, panel.view, |n| {
        n.choose(Tab::Tasks, Intent::Activated)
    });
    assert_eq!(nav.get_untracked().tab(), Tab::Chat, "reset on reopen");
    assert_eq!(nav.get_untracked().section(), Section::Appearance);
}

struct MountedPanel<const ACTIVE: bool>;

impl<const ACTIVE: bool> Component for MountedPanel<ACTIVE> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (send, _reports) = async_channel::unbounded();
        let settings = Settings::new(crate::platform::shortcut_section);
        let panel = Panel::make(
            send,
            Owner::current(),
            None,
            None,
            Some(settings),
            ViewState::new(),
        );
        panel.window_life.set(Some(1));
        let field = element_ref();
        panel.field.set(Some(field));
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(1, now);
        let bodies = panel.bodies(1, field);
        if ACTIVE {
            panel.finish(1, TypingEvent::Activated(1), now);
        }
        bodies
    }
}

fn mount_panel<const ACTIVE: bool>() -> (Core<DWriteTextEngine>, Vec<MountItem>) {
    mount::<MountedPanel<ACTIVE>>()
}

fn mount<C: Component<Props = ()>>() -> (Core<DWriteTextEngine>, Vec<MountItem>) {
    let mut core = Core::new(
        DWriteTextEngine::default(),
        Size::new(Points(520.0), Points(600.0)),
    );
    core.set_tokens(crate::ui::theme::tokens().expect("product theme"));
    core.set_environment(Environment {
        os: Os::Windows,
        ..Environment::default()
    });
    core.mount_root(&Root::new::<C>(|| ()));
    let items = core.commit().expect("mounted panel").items;
    (core, items)
}

struct PanelWindow;

impl Component for PanelWindow {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (send, _reports) = async_channel::unbounded();
        Panel::new(send, Owner::current()).content(1)
    }
}

struct AppSettings<const OFFLINE: bool = false>;

impl<const OFFLINE: bool> Component for AppSettings<OFFLINE> {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        use kumochi_protocol::message::KumoRate;
        use kumochi_shell_core::settings::AppearanceChange;

        use crate::platform::erase::{self, Page, Screen};
        let screen = signal(Screen {
            page: Page::Settings,
            opening: Some(1),
            window: 1,
            appearance_generation: (!OFFLINE).then_some(1),
            ..Screen::default()
        });
        let settings = Settings {
            screen,
            ..Settings::new(crate::platform::shortcut_section)
        };
        if OFFLINE {
            settings
                .appearance
                .saved
                .update(|s| s.kumo_rate = KumoRate::Uncapped);
        }
        erase::content(
            1,
            settings,
            signal(Section::Appearance),
            move |press| {
                if let erase::Press::Appearance { change, .. } = press {
                    screen.update(|s| {
                        if matches!(change, AppearanceChange::KumoRate(_)) {
                            s.appearance_saving.kumo_rate = true;
                        } else {
                            s.appearance_error = true;
                        }
                    });
                }
            },
            |_, _, _, _| {},
            || {},
            |_| {},
        )
    }
}

#[test]
fn a_save_refusal_announces_the_error_without_replacing_the_appearance_control() {
    let (mut core, items) = mount::<AppSettings>();
    let radio = appearance_radio(&items, "Dusk");
    assert!(core.component_event(radio, EventKind::Focus, &EventPayload::None));
    activate_tab(&mut core, radio);
    let updated = core.commit().expect("the save refusal is shown");
    assert!(updated.items.iter().any(|item| matches!(
        item, MountItem::ViewProps { props, .. }
            if props.accessibility.live_region == nsh_core::LiveRegion::Polite
    )));
    assert!(core.listens(radio, EventKind::Press), "same Look control");
}

fn appearance_radio(items: &[MountItem], label: &str) -> NodeId {
    let text = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == label => Some(*id),
            _ => None,
        })
        .expect("radio label");
    path_from_root(items, text)
        .into_iter()
        .rev()
        .find(|node| {
            items.iter().any(|item| {
                matches!(
                    item, MountItem::ViewProps { id, props }
                        if id == node && props.accessibility.role == AccessibilityRole::Radio
                )
            })
        })
        .expect("radio control")
}

fn rate_radios(items: &[MountItem]) -> (NodeId, NodeId) {
    (
        appearance_radio(items, "Balanced (up to 60 FPS)"),
        appearance_radio(items, "Uncapped"),
    )
}

#[test]
fn rate_radios_show_saving_and_keep_the_confirmed_choice_until_the_reply() {
    let (mut core, mut items) = mount::<AppSettings>();
    let (balanced, uncapped) = rate_radios(&items);
    let look = appearance_radio(&items, "Dusk");
    activate_tab(&mut core, uncapped);
    items.extend(core.commit().expect("render the pending rate save").items);
    for (node, selected, disabled) in [
        (balanced, true, true),
        (uncapped, false, true),
        (look, false, false),
    ] {
        let props = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == node => {
                    Some(&props.accessibility.state)
                }
                _ => None,
            })
            .expect("mounted radio properties");
        assert_eq!((props.selected, props.disabled), (selected, disabled));
    }
    assert!(items.iter().any(|item| matches!(
        item, MountItem::Text { text, .. } if text.text == "Saving…"
    )));
}

#[test]
fn an_offline_rate_row_still_draws_its_saved_selection() {
    let (_, items) = mount::<AppSettings<true>>();
    let (balanced, uncapped) = rate_radios(&items);
    let fill = |node| {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == node => Some(style.background_color),
                _ => None,
            })
            .expect("mounted radio fill")
    };
    assert_ne!(fill(balanced), fill(uncapped), "Uncapped remains visible");
}

#[test]
fn the_panel_window_root_listens_for_an_unfocused_escape() {
    let (core, _) = mount::<PanelWindow>();
    assert!(core.key_interest(ROOT_ID));
}

#[test]
fn the_panel_root_only_dismisses_on_plain_unconsumed_escape() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    panel.window_life.set(Some(1));
    panel.opening.set(Some(2));
    panel.admission.set(Admission::Acquiring);
    let mut key = nsh_core::KeyEvent::default();
    key.key = "Escape".into();
    key.modifiers.shift = true;
    panel.control_escape(1, &key);
    assert!(reports.is_empty(), "Shift+Escape belongs to the control");
    key.modifiers.shift = false;
    key.default_prevented = true;
    panel.control_escape(1, &key);
    assert!(reports.is_empty(), "the control already handled Escape");
    key.default_prevented = false;
    panel.control_escape(1, &key);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Escape(2)))
    ));
}

fn tab_node(items: &[MountItem], label: &str) -> NodeId {
    items
        .iter()
        .rev()
        .find_map(|item| match item {
            MountItem::ViewProps { id, props }
                if props.accessibility.role == AccessibilityRole::Tab
                    && props.accessibility.label.as_deref() == Some(label) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .expect("tab mounted")
}

fn activate_tab(core: &mut Core<DWriteTextEngine>, id: NodeId) {
    assert!(core.component_event(
        id,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default())
    ));
}

#[test]
fn both_settings_hosts_offer_the_shortcut_controls() {
    let (mut panel, mut panel_items) = mount_panel::<true>();
    activate_tab(&mut panel, tab_node(&panel_items, "Settings"));
    panel_items.extend(panel.commit().expect("panel Settings opened").items);
    for (mut core, items) in [(panel, panel_items), mount::<AppSettings>()] {
        activate_tab(&mut core, tab_node(&items, "Shortcut"));
        let section = core.commit().expect("Shortcut section opened");
        assert!(shortcut_try_label(&section.items).is_some());
    }
}

fn shortcut_try_label(items: &[MountItem]) -> Option<NodeId> {
    items.iter().find_map(|item| match item {
        MountItem::Text { id, text, .. } if text.text == "Try it here" => Some(*id),
        _ => None,
    })
}

fn mounted_dusk_shortcut() -> Vec<MountItem> {
    let (mut core, items) = mount::<AppSettings>();
    core.set_appearance(crate::ui::theme::appearance(
        kumochi_protocol::message::Look::Dusk,
    ));
    activate_tab(&mut core, tab_node(&items, "Shortcut"));
    core.commit().expect("Dusk Shortcut opened").items
}

#[test]
fn shortcut_editor_status_uses_the_dusk_foreground() {
    use kumochi_shell_core::strings::{Strings, Text};

    let status = Strings::english().get(Text::ShortcutUnverified);
    let items = mounted_dusk_shortcut();
    let text = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { text, .. } if text.text == status => Some(text),
            _ => None,
        })
        .expect("shortcut status");
    assert_eq!(text.spans[0].style.color.0, 0xF5F3_FFFF);
}

#[test]
fn shortcut_editor_exposes_the_focusable_pad_as_a_named_group() {
    assert!(mounted_dusk_shortcut().iter().any(|item| matches!(
        item,
        MountItem::ViewProps { props, .. }
            if props.accessibility.role == AccessibilityRole::Group
                && props.accessibility.label.as_deref() == Some("Shortcut")
                && props.focus_stop(false)
    )));
}

#[test]
fn shortcut_editor_dims_the_disabled_save_action() {
    let items = mounted_dusk_shortcut();
    let (label, text) = items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { id, text, .. } if text.text == "Save shortcut" => Some((*id, text)),
            _ => None,
        })
        .expect("save control label");
    let path = path_from_root(&items, label);
    let fill = items.iter().rev().find_map(|item| match item {
        MountItem::ViewStyle { id, style }
            if path.contains(id) && style.background_color.0 & 0xff != 0 =>
        {
            Some(style.background_color.0)
        }
        _ => None,
    });
    assert_eq!(
        (text.spans[0].style.color.0, fill),
        (0xB4B1_C9FF, Some(0xF5F3_FF0F))
    );
}

#[test]
fn leaving_panel_settings_unmounts_the_shortcut_editor() {
    let (mut core, mut items) = mount_panel::<true>();
    let settings = tab_node(&items, "Settings");
    let chat = tab_node(&items, "Chat");
    activate_tab(&mut core, settings);
    items.extend(core.commit().expect("panel Settings opened").items);
    activate_tab(&mut core, tab_node(&items, "Shortcut"));
    let section = core.commit().expect("Shortcut section opened");
    let first = shortcut_try_label(&section.items).expect("shortcut practice control mounted");
    let path = path_from_root(&section.items, first);

    activate_tab(&mut core, chat);
    let left = core.commit().expect("Chat selected");
    assert!(
        left.items
            .iter()
            .any(|item| matches!(item, MountItem::Delete { id } if path.contains(id)))
    );
    assert_eq!(shortcut_try_label(&left.items), None);

    activate_tab(&mut core, settings);
    let returned = core.commit().expect("panel Settings reopened");
    let next = shortcut_try_label(&returned.items).expect("shortcut practice control remounted");
    assert_ne!(next, first);
}

fn path_from_root(items: &[MountItem], id: NodeId) -> Vec<NodeId> {
    let mut path = vec![id];
    while let Some(parent) = items.iter().rev().find_map(|item| match item {
        MountItem::Insert { parent, child, .. } if Some(child) == path.last() => Some(*parent),
        _ => None,
    }) {
        path.push(parent);
    }
    path.reverse();
    path
}

fn mounted_input(items: &[MountItem]) -> NodeId {
    items
        .iter()
        .find_map(|item| match item {
            MountItem::Input { id, .. } => Some(*id),
            _ => None,
        })
        .expect("a composer")
}

#[test]
fn the_header_precedes_the_composer_in_the_mounted_focus_tree() {
    let (_core, items) = mount_panel::<true>();
    let header = path_from_root(&items, tab_node(&items, "Chat"));
    let composer = path_from_root(&items, mounted_input(&items));
    let common = header
        .iter()
        .zip(&composer)
        .take_while(|(a, b)| a == b)
        .count();
    let parent = header[common - 1];
    let mut children = Vec::new();
    for item in items {
        if let MountItem::Insert {
            parent: owner,
            child,
            before,
        } = item
            && owner == parent
        {
            let at = before
                .and_then(|next| children.iter().position(|id| *id == next))
                .unwrap_or(children.len());
            children.insert(at, child);
        }
    }
    assert_eq!(children.first(), Some(&header[common]));
    assert_eq!(children.get(1), Some(&composer[common]));
}

#[test]
fn only_the_active_body_is_exposed_to_a_screen_reader() {
    let (mut core, items) = mount_panel::<true>();
    let field = path_from_root(&items, mounted_input(&items));
    let appearance = path_from_root(&items, tab_node(&items, "Appearance"));
    let hidden = |path: &[NodeId], batches: &[MountItem]| {
        path.iter().any(|node| {
            batches.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if id == node => {
                    Some(props.accessibility.hidden)
                }
                _ => None,
            }) == Some(true)
        })
    };
    assert!(!hidden(&field, &items), "Chat starts exposed");
    assert!(
        hidden(&appearance, &items),
        "inactive Settings is not exposed"
    );
    let settings = tab_node(&items, "Settings");
    let mut mounted = items;
    activate_tab(&mut core, settings);
    mounted.extend(core.commit().expect("Settings selected").items);
    assert!(hidden(&field, &mounted), "inactive Chat is not exposed");
    assert!(!hidden(&appearance, &mounted), "active Settings is exposed");
}

#[test]
fn a_sidebar_press_moves_the_single_focus_stop_off_the_former_section() {
    let (mut panel, mut items) = mount_panel::<true>();
    activate_tab(&mut panel, tab_node(&items, "Settings"));
    items.extend(panel.commit().expect("Settings selected").items);
    for (mut core, mut items) in [(panel, items), mount::<AppSettings>()] {
        let previous = tab_node(&items, "Appearance");
        let selected = tab_node(&items, "Privacy");
        assert!(core.component_event(previous, EventKind::Focus, &EventPayload::None));
        assert!(core.component_event(
            selected,
            EventKind::Press,
            &EventPayload::Press(PressEvent {
                clicks: 1,
                ..PressEvent::default()
            })
        ));
        let batch = core.commit().expect("Privacy selected").items;
        assert!(batch.iter().any(|item| matches!(
            item, MountItem::Command { id, command: Command::Focus } if *id == selected
        )));
        items.extend(batch);
        let stop = |node| {
            items.iter().rev().find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == node => Some(props.focus_stop(true)),
                _ => None,
            })
        };
        assert_eq!((stop(previous), stop(selected)), (Some(false), Some(true)));
    }
}

#[test]
fn tabs_are_disabled_and_take_no_focus_during_arrival() {
    let (_core, items) = mount_panel::<false>();
    for label in ["Chat", "Tasks", "Settings"] {
        let tab = tab_node(&items, label);
        let props = items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewProps { id, props } if *id == tab => Some(props),
                _ => None,
            })
            .expect("tab properties");
        assert!(props.accessibility.state.disabled, "{label} is enabled");
        assert!(!props.focus_stop(true), "{label} can take focus");
    }
}

#[test]
fn a_tabs_entire_pointer_target_is_clickable_without_an_extra_tab_stop() {
    let (_core, items) = mount_panel::<true>();
    let tab = tab_node(&items, "Chat");
    let pointer = items
        .iter()
        .find_map(|item| match item {
            MountItem::Insert { parent, child, .. } if *parent == tab => Some(*child),
            _ => None,
        })
        .expect("pointer target inside the roving tab");
    let frame = |node| {
        items
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Frame { id, frame } if *id == node => Some(*frame),
                _ => None,
            })
            .expect("target laid out")
    };
    assert_eq!(frame(pointer).origin, nsh_core::Point::default());
    assert_eq!(frame(pointer).size, frame(tab).size, "padding is clickable");
    assert!(items.iter().rev().any(|item| matches!(
        item, MountItem::ViewProps { id, props } if *id == pointer && !props.focus_stop(true)
    )));
}

#[test]
fn ctrl_comma_focuses_the_settings_section_from_every_tab() {
    for start in ["Chat", "Tasks", "Settings"] {
        let (mut core, initial) = mount_panel::<true>();
        let settings = tab_node(&initial, "Settings");
        let appearance = tab_node(&initial, "Appearance");
        let shortcut = Keystroke::parse("ctrl+,", Os::Windows).expect("a Windows shortcut");
        let binding = initial
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::Keymap(map) => match map.find(shortcut, start == "Chat", false) {
                    KeyMatch::Fire(id) => Some(id),
                    _ => None,
                },
                _ => None,
            })
            .expect("Ctrl+, is available even while the composer is focused");
        if start != "Chat" {
            activate_tab(&mut core, tab_node(&initial, start));
            core.commit().expect("selected starting tab");
        }
        assert!(core.component_event(
            ROOT_ID,
            EventKind::KeyCommand,
            &EventPayload::Value(PayloadValue::Number(f64::from(binding)))
        ));
        let next = core.commit().expect("selected Settings");
        if start != "Settings" {
            assert!(
                next.items.iter().any(|item| matches!(
                    item, MountItem::ViewProps { id, props }
                        if *id == settings && props.accessibility.state.selected
                )),
                "from {start}"
            );
        }
        assert!(
            next.items.iter().any(|item| matches!(
                item, MountItem::Command { id, command: Command::Focus } if *id == appearance
            )),
            "Ctrl+, must focus the current section from {start}"
        );
    }
}

#[test]
fn switching_tabs_keeps_the_edited_field_mounted() {
    let (mut core, initial) = mount_panel::<true>();
    let input = initial
        .iter()
        .find_map(|item| match item {
            MountItem::Input { id, .. } => Some(*id),
            _ => None,
        })
        .expect("a composer");
    let draft = "a draft";
    core.input_changed(input, draft, 1);
    assert!(core.component_event(
        input,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: draft.into(),
            count: 1,
        }
    ));
    for tab in ["Tasks", "Settings", "Chat"] {
        let id = tab_node(&initial, tab);
        activate_tab(&mut core, id);
        let next = core.commit().expect("a tab switch");
        assert!(
            next.items.iter().any(|item| matches!(
                item, MountItem::ViewProps { id: changed, props }
                    if *changed == id && props.accessibility.state.selected
            )),
            "{tab} selected"
        );
        assert!(
            !next.items.iter().any(|item| matches!(
                item, MountItem::Remove { id } | MountItem::Delete { id } if *id == input
            )),
            "{tab} detached the edited field"
        );
        assert!(
            !next.items.iter().any(|item| matches!(
                item, MountItem::InputValue { id, text, .. } if *id == input && text != draft
            )),
            "{tab} replaced the draft"
        );
    }
}

#[test]
fn a_window_ref_without_a_show_refuses_once_and_does_not_revive() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let now = Instant::now();
    let (arrival, stopped) = panel.begin(1, now);
    panel.window_life.set(Some(1));
    // The framework's app-root ref has no platform window and ignores close requests.
    panel
        .window
        .replace(Some(nsh_core::element::desktop::main_window()));
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        pin!(panel.await_arrival(1, stopped, ready(()))).poll(&mut cx),
        Poll::Ready(())
    );
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Refused(1)))
    ));
    assert!(panel.window.borrow().is_none() && panel.window_life.get().is_none());
    assert!(
        !arrival.live(now),
        "even a native call already queued is fenced"
    );
    let (next, cancelled) = panel.begin(2, now);
    panel.open(1, None);
    panel.finish(1, TypingEvent::Activated(1), now);
    assert!(reports.is_empty() && next.live(now));
    panel.finish(2, TypingEvent::Activated(2), now);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Activated(2)))
    ));
    assert_eq!(
        pin!(panel.await_arrival(2, cancelled, pending())).poll(&mut cx),
        Poll::Ready(())
    );
    assert!(reports.is_empty(), "activation cancelled the timeout");
    let (late, _stopped) = panel.begin(3, now);
    panel.finish(3, TypingEvent::Activated(3), late.due);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Refused(3)))
    ));
}

#[test]
fn hiding_or_refusing_a_reopen_keeps_the_mounted_field_and_fences_late_focus() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    for refused_first in [false, true] {
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        let now = Instant::now();
        panel.window_life.set(Some(1));
        panel
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));

        let (opening, _stopped) = panel.begin(2, now);
        assert!(opening.live(now));
        if refused_first {
            panel.finish(2, TypingEvent::Refused(2), now);
            assert!(matches!(
                reports.try_recv(),
                Ok(NativeEvent::Typing(TypingEvent::Refused(2)))
            ));
        }
        assert!(
            panel
                .end_opening(&TypingAsk::Hide {
                    opening: 2,
                    restore: false
                })
                .is_some()
        );
        assert!(
            !opening.live(now),
            "the pending native activation is fenced"
        );

        let (reopened, _reopened_stopped) = panel.begin(3, now);
        panel.finish(2, TypingEvent::Activated(2), now);
        assert!(
            reports.is_empty(),
            "the old activation never focuses the field"
        );
        assert!(reopened.live(now));
        assert_eq!(
            panel.window_life.get(),
            Some(1),
            "draft survives; refused_first={refused_first}"
        );
        assert!(panel.window.borrow().is_some());
    }
}

/// The dock's confirmed geometry for `opening` on a work area at `scale`.
fn panel_at(opening: u64, area: [i32; 4], scale: f32) -> DockGeometry {
    DockGeometry {
        panel: Some(opening),
        ..DockGeometry::new(Position::TopCenter, area, scale, None).expect("the area fits a dock")
    }
}

#[test]
fn a_display_change_keeps_an_unfinished_arrival_until_its_placement_is_lost() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    for (stage, name) in [
        (Admission::Placing, "placing"),
        (Admission::Shaping, "shaping"),
        (Admission::Acquiring, "acquiring"),
    ] {
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        let now = Instant::now();
        let (arrival, _stopped) = panel.begin(1, now);
        panel.window_life.set(Some(1));
        panel
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        let first = panel_at(1, [0, 0, 1920, 1040], 1.0);
        panel.fit(|f| f.open(first.into()));
        panel.admission.set(stage);

        let moved = panel_at(1, [0, 0, 2560, 1400], 1.5);
        panel.placed(Some(moved));
        assert!(
            reports.is_empty(),
            "a valid replacement is not a refusal while {name}"
        );
        assert!(
            panel
                .arriving
                .borrow()
                .as_ref()
                .is_some_and(|a| a.opening == 1 && a.due == arrival.due && a.live(now)),
            "the same opening keeps its deadline"
        );
        assert!(panel.fit.get().wanted() == Some(moved.into()));
        assert!(panel.admission.get() == stage, "no step is repeated");

        panel.placed(None);
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Refused(1)))
        ));
        assert!(panel.arriving.borrow().is_none() && !arrival.live(now));
        panel.placed(Some(first));
        assert!(reports.is_empty(), "a refusal stays refused");
        assert!(panel.fit.get().wanted() == Some(moved.into()));
    }
}

#[test]
fn tray_departure_rechecks_the_confirmed_panel_not_just_the_process() {
    let (window, proxy, unrelated) = (shown(), shown(), shown());
    let _marker = panel_under(window.0);
    let at = |front, menu| location(window.0, front, Some(proxy.0), menu);
    assert_eq!(
        at(window.0, Menu::Closed),
        Location::Panel,
        "focus restored"
    );
    assert_eq!(at(proxy.0, Menu::Open), Location::Transient, "tray menu");
    assert_eq!(
        at(window.0, Menu::Open),
        Location::Transient,
        "keep observing until the panel-owned menu closes"
    );
    assert_eq!(
        at(unrelated.0, Menu::Open),
        Location::Elsewhere(unrelated.0.0.addr()),
        "leaving through an unrelated foreground is still a departure"
    );
    assert_eq!(
        at(proxy.0, Menu::Closed),
        Location::Elsewhere(proxy.0.0.addr()),
        "menu gone"
    );
    assert_eq!(
        at(unrelated.0, Menu::Closed),
        Location::Elsewhere(unrelated.0.0.addr()),
        "same PID alone isn't ownership"
    );
    assert_eq!(
        at(HWND::default(), Menu::Closed),
        Location::Unknown,
        "null is not a departure"
    );
    presence::hide(window.0).expect("hidden");
    assert_eq!(
        at(window.0, Menu::Closed),
        Location::Elsewhere(0),
        "an invisible field isn't active"
    );
    serve(1);
    assert_eq!(departure(2), None, "another opening");
    assert_eq!(hidden::<false>(1), Some(true));
    assert_eq!(departure(1), None, "retired");
}

#[test]
fn tray_menu_joins_the_secondary_press_but_not_an_unrelated_taskbar_visit() {
    let before = Instant::now();
    let until = before + Duration::from_nanos(1);
    let pressed = Menu::Pressed(until);
    assert!(
        pressed.keeps_taskbar(before, || false),
        "release-to-menu handoff"
    );
    assert!(
        !pressed.keeps_taskbar(until, || false),
        "an abandoned gesture expires"
    );
    assert!(
        pressed.keeps_taskbar(until, || true),
        "still physically held on this icon"
    );
    assert!(
        Menu::Closed.keeps_taskbar(until, || true),
        "Explorer took foreground before notifying the owner"
    );
    assert!(
        Menu::Open.keeps_taskbar(until, || false),
        "tracking the menu"
    );
    assert!(
        !Menu::Closed.keeps_taskbar(until, || false),
        "menu ended; the taskbar is not generally ours"
    );
}

#[test]
fn tray_menu_uses_the_proxy_after_an_app_switch_even_before_chat_settles() {
    let panel = HWND(std::ptr::without_provenance_mut(1));
    let taskbar = HWND(std::ptr::without_provenance_mut(2));
    let other = HWND(std::ptr::without_provenance_mut(3));
    let is_tray = |w| w == taskbar;
    let mut active = Serving {
        claim: Claim::FieldConfirmed,
        active_window: Some(panel),
        ..Default::default()
    };
    active.observe(panel, 1);
    active.observe(taskbar, 2);
    assert!(active.owns_menu(panel, panel, is_tray));
    assert!(
        active.owns_menu(panel, taskbar, is_tray),
        "the explicit icon menu belongs to Chat"
    );
    assert!(
        !active.owns_menu(panel, other, is_tray),
        "only the normal proxy menu may borrow the new foreground"
    );
    assert!(
        !active.owns_menu(other, taskbar, is_tray),
        "a replaced HWND has no claim"
    );
    assert!(
        !Serving {
            claim: Claim::Tried,
            ..active
        }
        .owns_menu(panel, taskbar, is_tray),
        "no field confirmation yet"
    );
}

#[test]
fn tray_menu_continuity_is_lost_when_an_app_intervenes_before_explorer() {
    let panel = HWND(std::ptr::without_provenance_mut(1));
    let app = HWND(std::ptr::without_provenance_mut(2));
    let explorer = HWND(std::ptr::without_provenance_mut(3));
    let is_tray = |w| w == explorer;
    let mut serving = Serving {
        opening: 7,
        claim: Claim::FieldConfirmed,
        active_window: Some(panel),
        handoff: Handoff::new(30),
        ..Default::default()
    };
    assert!(serving.owns_menu(panel, panel, is_tray));
    serving.observe(panel, 29);
    serving.observe(explorer, 30);
    assert!(
        !serving.owns_menu(panel, explorer, is_tray),
        "queued events from an earlier opening are not evidence"
    );
    serving.observe(panel, 31);
    serving.observe(app, 32);
    assert!(!serving.owns_menu(panel, app, is_tray));
    serving.observe(explorer, 32);
    assert!(
        !serving.owns_menu(panel, explorer, is_tray),
        "Chat → app → Explorer is not a direct transfer from Chat, even before the two departure samples"
    );
    serving.observe(panel, 34);
    serving.observe(HWND::default(), 35);
    serving.observe(explorer, 36);
    assert!(
        !serving.owns_menu(panel, explorer, is_tray),
        "unknown breaks continuity too"
    );
    serving.observe(panel, 37);
    assert!(
        !serving.owns_menu(panel, explorer, is_tray),
        "a live taskbar sample alone cannot supply the missing event"
    );
    serving.observe(explorer, 38);
    assert!(
        serving.owns_menu(panel, explorer, is_tray),
        "the next witnessed direct handoff qualifies"
    );
}

#[test]
fn tray_menu_ignores_terminal_picks_from_a_retired_opening_or_icon() {
    use kumochi_shell_core::platform::presence::TrayPick;
    let panel = HWND(std::ptr::without_provenance_mut(1));
    let opened = Serving {
        opening: 8,
        active_window: Some(panel),
        claim: Claim::FieldConfirmed,
        menu: Menu::Open,
        ..Default::default()
    };
    let finish = |ticket, live: bool| {
        menu::finish_menu(ticket, panel, live.then_some(Ok(Some(TrayPick::Quit))))
            .expect("a menu pick")
    };
    SERVING.set(Some(opened));
    assert_eq!(
        finish(7, true),
        None,
        "the same HWND now serves a different opening"
    );
    assert_eq!(
        finish(8, true),
        Some(TrayPick::Quit),
        "its current menu was not disturbed"
    );
    assert_eq!(finish(8, true), None, "once only");
    SERVING.set(Some(opened));
    assert_eq!(
        finish(8, false),
        None,
        "the icon or panel retired inside the nested loop"
    );
    assert_eq!(finish(8, true), None, "a stale answer stays dropped");
    SERVING.set(None);
    assert_eq!(finish(8, true), None, "quit retired the opening");
}

#[test]
fn a_discarded_fields_late_edit_cannot_overwrite_the_root_draft() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, _) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    panel.opening.set(Some(1));
    panel.window_life.set(Some(1));
    panel.edited(1, "draft");
    panel.discard();
    panel.edited(1, "retired");
    panel.window_life.set(Some(2));
    panel.edited(1, "stale");
    assert_eq!(panel.view.draft.get_untracked(), "draft");
    panel.edited(2, "");
    assert!(
        panel.view.draft.get_untracked().is_empty(),
        "clearing the draft is also an edit"
    );
}

#[test]
fn the_retiring_panels_blur_cannot_overwrite_the_new_windows_draft() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, _) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let now = Instant::now();
    panel.window_life.set(Some(1));
    let (_opening, _stopped) = panel.begin(1, now);
    panel.finish(1, TypingEvent::Activated(1), now);
    panel.edited(1, "dock edit");
    let window = panel.view.claim();
    panel.edited(1, "final composition");
    assert_eq!(panel.view.draft.get_untracked(), "final composition");
    panel.view.edit(window, "new window edit");
    panel.edited(1, "late dock composition");
    assert_eq!(panel.view.draft.get_untracked(), "new window edit");
}

#[test]
fn a_reused_fields_late_callbacks_are_not_reported_for_the_next_opening() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (send, reports) = async_channel::unbounded();
    let panel = Panel::new(send, Owner::detached());
    let now = Instant::now();
    panel.window_life.set(Some(1));
    panel
        .window
        .replace(Some(nsh_core::element::desktop::main_window()));
    let (_first, _stopped) = panel.begin(1, now);
    panel.finish(1, TypingEvent::Activated(1), now);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Activated(1)))
    ));
    panel.admission.set(Admission::Confirming);
    assert!(
        panel
            .end_opening(&TypingAsk::Hide {
                opening: 1,
                restore: false
            })
            .is_some()
    );
    panel.edited(1, "final commit");
    assert_eq!(
        panel.view.draft.get_untracked(),
        "final commit",
        "an ordinary close keeps the composition the blur committed"
    );

    for stage in [Admission::Placing, Admission::Shaping] {
        let (_second, _stopped) = panel.begin(2, now);
        panel.admission.set(stage);
        panel.escape(1);
        panel.field_focused(1);
        assert!(
            reports.is_empty(),
            "Escape and focus sent before the reopen was shown belong to the first opening"
        );
        assert!(panel.admission.get() == stage);
    }
    panel.admission.set(Admission::Acquiring);
    panel.escape(1);
    assert!(
        matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Escape(2)))
        ),
        "the shown panel's own Escape closes it"
    );
    for stage in [Admission::Focusing, Admission::Confirming] {
        panel.admission.set(stage);
        panel.escape(1);
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Escape(2)))
        ));
    }
    panel.admission.set(Admission::Acquiring);
    panel.field_focused(1);
    assert!(
        reports.is_empty() && panel.admission.get() == Admission::Acquiring,
        "a focus before the foreground is taken confirms nothing"
    );

    panel.finish(2, TypingEvent::Refused(2), now);
    assert!(matches!(
        reports.try_recv(),
        Ok(NativeEvent::Typing(TypingEvent::Refused(2)))
    ));
    panel.escape(1);
    panel.field_focused(1);
    assert!(reports.is_empty(), "a refused opening reports nothing more");

    let (_third, _stopped) = panel.begin(3, now);
    panel.admission.set(Admission::Acquiring);
    panel.window_life.set(Some(3));
    panel.escape(1);
    assert!(
        reports.is_empty(),
        "a discarded field's Escape reports nothing"
    );
}

#[test]
fn an_opening_activates_once() {
    let window = shown();
    let _marker = panel_under(window.0);
    let tries = Cell::new(0);
    serve(1);
    let activated = Some(TypingEvent::Activated(1));
    assert_eq!(show(1, counted(&tries), || window.0), activated);
    let again = show(1, counted(&tries), || window.0);
    assert_eq!(again, Some(TypingEvent::Shown(1)), "once");
    assert_eq!(tries.get(), 1);
}

#[test]
fn foreground_transaction_refuses_a_mouse_active_window_before_sampling_the_front() {
    let window = Window::top_level();
    presence::place(window.0, [0, 0, 0, 0]).expect("shown");
    let _marker = panel_under(window.0);
    serve(1);
    let tries = Cell::new(0);
    assert_eq!(
        show(1, counted(&tries), || window.0),
        Some(TypingEvent::Refused(1))
    );
    assert_eq!(
        tries.get(),
        0,
        "a click could already have replaced the foreground"
    );
}

#[test]
fn foreground_transaction_keeps_the_acquired_window_until_field_rollback() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    for (stage, late) in [
        (Admission::Acquiring, false),
        (Admission::Focusing, false),
        (Admission::Confirming, true),
    ] {
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        let now = Instant::now();
        let (arrival, _stopped) = panel.begin(7, now);
        panel.window_life.set(Some(7));
        panel
            .window
            .replace(Some(nsh_core::element::desktop::main_window()));
        panel.admission.set(stage);
        if late {
            panel.finish(7, TypingEvent::Activated(7), arrival.due);
        } else {
            panel.finish(7, TypingEvent::Refused(7), now);
        }
        assert!(matches!(
            reports.try_recv(),
            Ok(NativeEvent::Typing(TypingEvent::Refused(7)))
        ));
        assert_eq!(
            panel.window_life.get(),
            Some(7),
            "the acquired HWND must survive until rollback"
        );
        panel.finish(7, TypingEvent::Activated(7), now);
        assert!(
            reports.is_empty(),
            "a late callback cannot complete a refused opening"
        );
        assert_eq!(
            panel.end_opening(&TypingAsk::Hide {
                opening: 7,
                restore: false
            }),
            Some(TypingAsk::Hide {
                opening: 7,
                restore: true
            })
        );
        assert_eq!(
            panel.end_opening(&TypingAsk::Hide {
                opening: 7,
                restore: true
            }),
            None,
            "the failed opening retires only once"
        );
        assert_eq!(
            panel.window_life.get(),
            Some(7),
            "hide must not discard before its native restore turn"
        );
    }
}

#[test]
fn foreground_transaction_confirmed_and_cancelled_openings_respect_the_dismissal_origin() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    for (restore, confirmed, expected_restore) in [
        (false, true, false),
        (true, true, true),
        (false, false, true),
    ] {
        let (send, reports) = async_channel::unbounded();
        let panel = Panel::new(send, Owner::detached());
        let now = Instant::now();
        let (_arrival, _stopped) = panel.begin(2, now);
        panel.admission.set(Admission::Confirming);
        if confirmed {
            panel.finish(2, TypingEvent::Activated(2), now);
            assert!(matches!(
                reports.try_recv(),
                Ok(NativeEvent::Typing(TypingEvent::Activated(2)))
            ));
        }
        assert_eq!(
            panel.end_opening(&TypingAsk::Hide {
                opening: 1,
                restore: !restore
            }),
            None,
            "a stale close does not change ownership"
        );
        assert_eq!(
            panel.end_opening(&TypingAsk::Hide {
                opening: 2,
                restore
            }),
            Some(TypingAsk::Hide {
                opening: 2,
                restore: expected_restore
            })
        );
        panel.finish(2, TypingEvent::Activated(2), now);
        assert!(reports.is_empty(), "a late receipt cannot reactivate");
    }
}

#[test]
fn foreground_transaction_returns_only_from_the_verified_panel_that_still_owns_focus() {
    // These handles are identity tokens only; no OS call ever receives them.
    let panel = HWND(std::ptr::without_provenance_mut(1));
    let other = HWND(std::ptr::without_provenance_mut(2));
    let held = Serving {
        active_window: Some(panel),
        ..Default::default()
    };
    assert_eq!(held.return_owner(Some(panel), panel), Some(panel));
    assert_eq!(
        held.return_owner(Some(panel), other),
        None,
        "the user switched away"
    );
    assert_eq!(
        held.return_owner(Some(other), other),
        None,
        "a replacement marker is not the acquired window"
    );
    assert_eq!(
        held.return_owner(None, panel),
        None,
        "a discarded window no longer proves ownership"
    );
    assert_eq!(
        Serving::default().return_owner(Some(panel), panel),
        None,
        "the panel never acquired focus"
    );
}

#[test]
fn foreground_transaction_a_reopen_waits_for_the_deferred_native_retirement() {
    let active = HWND(std::ptr::without_provenance_mut(1));
    SERVING.set(Some(Serving {
        opening: 1,
        claim: Claim::Tried,
        active_window: Some(active),
        ..Default::default()
    }));
    let surface = SurfaceId {
        slot: Slot::Dock,
        life: 1,
    };
    assert_eq!(
        inside(surface, HWND::default(), Outcome::Done, || assert_eq!(
            hidden::<true>(1),
            None
        )),
        Outcome::Done
    );
    assert!(
        frame(2, Position::Center).is_none(),
        "the next frame cannot replace the unretired claim"
    );
    assert_eq!(
        hidden::<true>(1),
        Some(true),
        "rollback still owns the first ticket"
    );
    serve(2);
    assert_eq!(hidden::<false>(2), Some(true));
}

#[test]
fn an_activation_that_asks_again_inside_it_is_not_repeated() {
    let window = shown();
    let _marker = panel_under(window.0);
    let tries = Cell::new(0);
    let inner = Cell::new(None);
    serve(1);
    let reentered = |hwnd| {
        assert_eq!(
            hidden::<true>(1),
            None,
            "retirement waits for the saved foreground"
        );
        assert!(
            frame(2, Position::Center).is_none(),
            "a superseding ticket cannot erase an in-flight claim"
        );
        inner.set(show(1, counted(&tries), || window.0));
        counted(&tries)(hwnd)
    };
    let activated = Some(TypingEvent::Activated(1));
    assert_eq!(show(1, reentered, || window.0), activated);
    assert_eq!(inner.get(), Some(TypingEvent::Shown(1)), "latched before");
    assert_eq!(tries.get(), 1);
}

#[test]
fn the_field_is_offered_only_once_the_panel_is_read_back_in_front() {
    let window = shown();
    let _marker = panel_under(window.0);
    serve(1);
    let refused = show(1, |_| Ok(None), HWND::default);
    assert_eq!(refused, Some(TypingEvent::Refused(1)), "not in front");
    serve(2);
    let refused = show(2, |_| Err(WindowError::Activate), || window.0);
    assert_eq!(refused, Some(TypingEvent::Refused(2)), "kept out");
    serve(3);
    let activated = show(3, |_| Ok(None), || window.0);
    assert_eq!(activated, Some(TypingEvent::Activated(3)));
}

#[test]
fn an_unidentified_or_hidden_panel_is_refused() {
    let window = Window::top_level();
    let tries = Cell::new(0);
    serve(1);
    let refused = show(1, counted(&tries), || window.0);
    assert_eq!(refused, Some(TypingEvent::Refused(1)), "no marker");
    let _marker = panel_under(window.0);
    serve(2);
    let refused = show(2, counted(&tries), || window.0);
    assert_eq!(refused, Some(TypingEvent::Refused(2)), "not shown");
    assert_eq!(tries.get(), 0, "never activated");
}

#[test]
fn an_older_openings_asks_do_nothing() {
    let window = shown();
    let _marker = panel_under(window.0);
    let tries = Cell::new(0);
    serve(1);
    serve(2);
    let stale = show(1, counted(&tries), || window.0);
    assert_eq!(stale, Some(TypingEvent::Shown(1)));
    assert_eq!(hidden::<true>(1), Some(false));
    assert_eq!(tries.get(), 0, "never activated for the older one");
    let activated = Some(TypingEvent::Activated(2));
    assert_eq!(show(2, counted(&tries), || window.0), activated);
    assert_eq!(hidden::<false>(2), Some(true));
    assert_eq!(hidden::<false>(2), Some(false), "served once");
}

#[test]
fn a_typing_ask_inside_a_dock_turn_waits_for_it() {
    let window = shown();
    let _marker = panel_under(window.0);
    let dock = Window::top_level();
    let surface = SurfaceId {
        slot: Slot::Dock,
        life: 1,
    };
    let turn = inside(surface, dock.0, Outcome::Done, || {
        assert!(frame(1, Position::Center).is_none());
        assert_eq!(show(1, |_| Ok(None), || window.0), None);
        assert_eq!(hidden::<false>(1), None);
    });
    assert_eq!(turn, Outcome::Done);
    serve(1);
    let activated = show(1, |_| Ok(None), || window.0);
    assert_eq!(activated, Some(TypingEvent::Activated(1)));
    assert_eq!(hidden::<false>(1), Some(true));
}

#[test]
fn a_restoring_hide_inside_a_dock_turn_waits_with_the_panel_still_serving() {
    let window = shown();
    let _marker = panel_under(window.0);
    let dock = Window::top_level();
    let surface = SurfaceId {
        slot: Slot::Dock,
        life: 1,
    };
    serve(1);
    let activated = show(1, |_| Ok(None), || window.0);
    assert_eq!(activated, Some(TypingEvent::Activated(1)));
    let turn = inside(surface, dock.0, Outcome::Done, || {
        assert_eq!(hidden::<true>(1), None);
    });
    assert_eq!(turn, Outcome::Done);
    assert!(
        presence::shown(window.0),
        "the deferred hide leaves the panel up"
    );
    assert_eq!(
        SERVING
            .get()
            .and_then(|s| s.return_owner(binding::panel(), window.0)),
        Some(window.0),
        "the panel can still hand the foreground back"
    );
    assert_eq!(hidden::<true>(1), Some(true));
    assert!(SERVING.get().is_none());
}

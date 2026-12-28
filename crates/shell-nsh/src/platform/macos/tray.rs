//! The menu bar item, through `NativeShell`'s tray. It's set as the root mounts with no menu of its
//! own: a click asks the pump, which admits the menu, and with it holds capture, before the menu
//! opens under the item, and hears the pick when it closes. Its rows match Windows' tray menu.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use async_channel::Sender;
use kumochi_shell_core::presence::tray::{TrayMenu, TrayPick};
use nsh_core::ImageSource;
use nsh_core::desktop::TrayAnchor;
use nsh_core::element::desktop::{MenuItem, popup_tray_menu, set_tray, tray};
use nsh_core::element::{Owner, spawn};
use nsh_core::image::ImageData;

use kumochi_shell_core::platform::host::HostId;

use crate::platform::shell::NativeEvent;
use crate::platform::shell::seat::Perched;
use crate::platform::shell::tray::{MenuShows, Reply, Ticket};
use crate::platform::tray_menu::{Labels, picked};

static TRAY_ICON: LazyLock<ImageSource> = LazyLock::new(|| {
    ImageSource::default().with_bytes(
        "image/png",
        ImageData::new(include_bytes!(
            "../../../../../assets/icon/tray-dark-32.png"
        )),
    )
});

/// What the next menu shows: `set` is written on the engine thread, the rest on the UI thread, and
/// the engine thread reads it all when a menu opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shown {
    /// The item is in the menu bar.
    set: bool,
    /// The placed position's index; `usize::MAX`, which checks nothing, before the first.
    position: usize,
    retry: Option<u64>,
}

static SHOWN: Mutex<Shown> = Mutex::new(Shown {
    set: false,
    position: usize::MAX,
    retry: None,
});

fn shown() -> MutexGuard<'static, Shown> {
    SHOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sets the item with `text` as its tooltip, on the engine thread. A click, primary or secondary
/// (the vendored backend reports a secondary one, since the item has no menu of its own), asks the
/// pump for the menu with the clicked item's binding and center.
pub(super) fn tooltip(text: String, natives: &Sender<NativeEvent>) {
    let natives = natives.clone();
    set_tray(
        tray()
            .template_icon(TRAY_ICON.clone())
            .tooltip(text)
            .on_click(move |event| {
                if let Some(anchor) = event.anchor {
                    natives.try_send(NativeEvent::TrayMenu(anchor)).ok();
                }
            }),
    );
    shown().set = true;
}

/// Enables Retry for the offer `id`, or omits it for `None`, and says whether a menu can offer it.
// shortcut: "shown" means the item was set, not that the menu bar shows it (a full bar hides it);
// read the status item's visibility once a Mac link can retry and so offer.
pub(super) fn offer(id: Option<u64>) -> bool {
    let mut shown = shown();
    shown.retry = id;
    shown.set
}

/// Checks the placed position's index in the next menu.
pub(super) fn placed(position: usize) {
    shown().position = position;
}

/// Opens the admitted menu for `ticket` under the item, on the engine thread, from a task `root`
/// owns, and tells `natives` what was picked once it closes; with no item, it closes unpicked.
pub(super) fn menu(
    ticket: Ticket,
    anchor: TrayAnchor,
    shows: MenuShows,
    root: Owner,
    natives: &Sender<NativeEvent>,
) {
    let now = *shown();
    let natives = natives.clone();
    if !now.set {
        natives
            .try_send(NativeEvent::Tray(Reply::MenuClosed(ticket, None)))
            .ok();
        return;
    }
    let chosen = Rc::new(Cell::new(None));
    let choose = |label: &str, pick| {
        let chosen = Rc::clone(&chosen);
        MenuItem::new(label).on_select(move || chosen.set(picked(pick, now.retry, shows.escape)))
    };
    let items = rows(&Labels::english().menu(now.position, now.retry, shows))
        .into_iter()
        .map(|row| item(row, choose))
        .collect();
    root.run(|| {
        let closed = popup_tray_menu(items, anchor);
        spawn(async move {
            closed.await;
            natives
                .try_send(NativeEvent::Tray(Reply::MenuClosed(ticket, chosen.get())))
                .ok();
        })
    });
}

/// One row of the menu.
#[derive(Debug, PartialEq, Eq)]
enum Row<'a> {
    Item {
        label: &'a str,
        pick: TrayPick,
        enabled: bool,
    },
    Positions {
        label: &'a str,
        items: Vec<(&'a str, TrayPick, bool)>,
    },
    Separator,
}

/// `menu`'s rows in Windows' order: the peek's Stop or Clear and an enabled Retry first, the opens,
/// the positions with the placed one checked, then a disabled Retry and Quit below a separator.
fn rows<'a>(menu: &TrayMenu<'a>) -> Vec<Row<'a>> {
    let item = |label, pick| Row::Item {
        label,
        pick,
        enabled: true,
    };
    let retry = menu.retry.map(|label| Row::Item {
        label,
        pick: TrayPick::Retry,
        enabled: menu.retry_enabled,
    });
    let (first, last) = if menu.retry_enabled {
        (retry, None)
    } else {
        (None, retry)
    };
    let mut rows: Vec<Row<'a>> = menu
        .escape
        .map(|label| item(label, TrayPick::Escape))
        .into_iter()
        .chain(first)
        .collect();
    rows.extend(menu.open.map(|label| item(label, TrayPick::Open)));
    rows.extend(
        menu.open_window
            .map(|label| item(label, TrayPick::OpenWindow)),
    );
    rows.extend(menu.settings.map(|label| item(label, TrayPick::Settings)));
    rows.push(Row::Positions {
        label: menu.position_menu,
        items: (0..)
            .zip(menu.positions.iter())
            .map(|(index, label)| {
                (
                    label.as_str(),
                    TrayPick::Position(index),
                    index == menu.position,
                )
            })
            .collect(),
    });
    rows.push(Row::Separator);
    rows.extend(last);
    rows.extend(menu.update.map(|label| item(label, TrayPick::Update)));
    rows.push(item(menu.quit, TrayPick::Quit));
    rows
}

fn item(row: Row<'_>, choose: impl Fn(&str, TrayPick) -> MenuItem) -> MenuItem {
    match row {
        Row::Item {
            label,
            pick,
            enabled,
        } => choose(label, pick).disabled(!enabled),
        Row::Positions { label, items } => MenuItem::submenu(
            label,
            items
                .into_iter()
                .map(|(label, pick, checked)| choose(label, pick).checked(checked)),
        ),
        Row::Separator => MenuItem::separator(),
    }
}

impl crate::platform::Dock for super::Mac {
    type CleanupFailure = ();
    type TrayAnchor = TrayAnchor;

    #[cfg(test)]
    fn test_tray_anchor(point: [i32; 2]) -> TrayAnchor {
        TrayAnchor {
            center: nsh_core::Point::new(point[0], point[1]),
            binding: 7,
        }
    }

    fn present(want: crate::platform::shell::Presentation) {
        super::dock::present(want);
    }

    fn place_again() {
        super::dock::fit();
    }

    fn settle(id: u64) {
        super::dock::settle(id);
    }

    fn grant_pull(stamp: u64) -> bool {
        super::pointer::grant_pull(stamp);
        true
    }

    fn cancel_pull() {
        super::pointer::cancel_pull();
    }

    fn place_kumo(frame: [i32; 4], scale: f32) -> bool {
        super::binding::place_kumo(frame, scale)
    }

    fn place_puffs(frame: [i32; 4], scale: f32) -> bool {
        super::binding::place_puffs(frame, scale)
    }

    fn stand_kumo(host: Option<HostId>) -> bool {
        super::binding::stand_kumo(host).is_some()
    }

    fn hide_kumo() {
        super::binding::hide_kumo();
    }

    fn grip_kumo(grip: Option<(HostId, Perched)>) -> bool {
        super::handle::grip(grip)
    }

    fn after_frame(serve: fn()) {
        super::handle::after_frame(serve);
    }

    fn tell(event: NativeEvent) {
        super::binding::tell(event);
    }

    fn natives() -> Option<Sender<NativeEvent>> {
        super::binding::natives()
    }

    fn offer(id: Option<u64>) -> Option<bool> {
        Some(offer(id))
    }

    fn tooltip(text: String, natives: &Sender<NativeEvent>) {
        tooltip(text, natives);
    }

    fn tray_menu(
        ticket: Ticket,
        at: TrayAnchor,
        shows: MenuShows,
        root: Owner,
        natives: &Sender<NativeEvent>,
    ) {
        menu(ticket, at, shows, root, natives);
    }

    /// Drops `reports`, so the root's cleanup writer ends at once: the Mac's dock frees nothing
    /// that can fail.
    fn watch_cleanup(_reports: Sender<()>) {}

    fn finish_cleanup() {}

    fn peek_action(offer: std::sync::Weak<kumochi_shell_core::presence::geometry::peek::Action>) {
        super::pointer::action(offer);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;

    use async_channel::Receiver;
    use kumochi_shell_core::escape::Escape;
    use nsh_core::desktop::{DesktopCommand, MenuItem};
    use nsh_core::element::{
        Component, Environment, IntoElement, NoEvent, Root, Scope, effect, view,
    };
    use nsh_core::platform::Os;
    use nsh_core::{
        Command, Core, EventKind, EventPayload, MountBatch, MountItem, PayloadValue, Point, Points,
        ROOT_ID, Size,
    };

    use super::*;
    use crate::platform::TextEngine;
    use crate::platform::shell::Pick;

    /// The nine positions with the fifth checked, spelled out rather than enumerated as `rows` does.
    fn fifth_checked() -> Row<'static> {
        Row::Positions {
            label: "Dock position",
            items: vec![
                ("P0", TrayPick::Position(0), false),
                ("P1", TrayPick::Position(1), false),
                ("P2", TrayPick::Position(2), false),
                ("P3", TrayPick::Position(3), false),
                ("P4", TrayPick::Position(4), true),
                ("P5", TrayPick::Position(5), false),
                ("P6", TrayPick::Position(6), false),
                ("P7", TrayPick::Position(7), false),
                ("P8", TrayPick::Position(8), false),
            ],
        }
    }

    fn menu<'a>(labels: &'a [String; 9], retry: Option<&'a str>) -> TrayMenu<'a> {
        TrayMenu {
            open: Some("Open"),
            open_window: Some("Open as window"),
            settings: Some("Settings"),
            position_menu: "Dock position",
            positions: labels,
            escape: None,
            retry,
            update: None,
            quit: "Quit",
            position: 4,
            retry_enabled: retry.is_some(),
        }
    }

    fn item(label: &str, pick: TrayPick) -> Row<'_> {
        Row::Item {
            label,
            pick,
            enabled: true,
        }
    }

    #[test]
    fn an_enabled_retry_leads_and_the_placed_position_is_checked() {
        let labels: [String; 9] = std::array::from_fn(|index| format!("P{index}"));
        assert_eq!(
            rows(&menu(&labels, Some("Retry"))),
            [
                item("Retry", TrayPick::Retry),
                item("Open", TrayPick::Open),
                item("Open as window", TrayPick::OpenWindow),
                item("Settings", TrayPick::Settings),
                fifth_checked(),
                Row::Separator,
                item("Quit", TrayPick::Quit),
            ]
        );
    }

    #[test]
    fn restart_to_update_sits_right_above_quit() {
        let labels: [String; 9] = std::array::from_fn(|index| format!("P{index}"));
        let rows = rows(&TrayMenu {
            update: Some("Restart to update"),
            ..menu(&labels, None)
        });
        assert_eq!(
            rows[rows.len() - 3..],
            [
                Row::Separator,
                item("Restart to update", TrayPick::Update),
                item("Quit", TrayPick::Quit),
            ]
        );
    }

    #[test]
    fn the_peeks_stop_leads_the_menu() {
        let labels: [String; 9] = std::array::from_fn(|index| format!("P{index}"));
        let rows = rows(&TrayMenu {
            escape: Some("Stop"),
            ..menu(&labels, Some("Retry"))
        });
        assert_eq!(
            rows[..3],
            [
                item("Stop", TrayPick::Escape),
                item("Retry", TrayPick::Retry),
                item("Open", TrayPick::Open),
            ]
        );
    }

    #[test]
    fn a_disabled_retry_sits_above_quit_and_none_is_omitted() {
        let labels: [String; 9] = std::array::from_fn(|index| format!("P{index}"));
        assert_eq!(
            rows(&TrayMenu {
                retry_enabled: false,
                ..menu(&labels, Some("Retry"))
            }),
            [
                item("Open", TrayPick::Open),
                item("Open as window", TrayPick::OpenWindow),
                item("Settings", TrayPick::Settings),
                fifth_checked(),
                Row::Separator,
                Row::Item {
                    label: "Retry",
                    pick: TrayPick::Retry,
                    enabled: false,
                },
                item("Quit", TrayPick::Quit),
            ]
        );
        let rows = rows(&menu(&labels, None));
        assert!(!rows.iter().any(|row| matches!(
            row,
            Row::Item {
                pick: TrayPick::Retry,
                ..
            }
        )));
        assert_eq!(rows.len(), 6);
    }

    /// A root that sets the item as the app's does, from an effect on the engine thread, and opens
    /// each admitted menu from a task it owns, as the app's serve task does.
    struct WithItem;

    impl Component for WithItem {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let natives = NATIVES.with_borrow(Clone::clone).expect("the test's route");
            let asks = ASKS.take().expect("the test's asks");
            let root = Owner::current();
            let told = natives.clone();
            spawn(async move {
                while let Ok((ticket, at, shows)) = asks.recv().await {
                    super::menu(ticket, at, shows, root, &told);
                }
            });
            effect(move || tooltip("Kumochi".to_owned(), &natives));
            view()
        }
    }

    type Request = (Ticket, TrayAnchor, MenuShows);

    thread_local! {
        static NATIVES: RefCell<Option<Sender<NativeEvent>>> = const { RefCell::new(None) };
        static ASKS: RefCell<Option<Receiver<Request>>> = const { RefCell::new(None) };
    }

    fn desktop(batch: Option<MountBatch>) -> Vec<DesktopCommand> {
        batch
            .expect("a batch")
            .items
            .into_iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    command: Command::Desktop(command),
                    ..
                } => Some(*command),
                _ => None,
            })
            .collect()
    }

    fn chosen(core: &mut Core<TextEngine>, fields: Vec<(&'static str, PayloadValue)>) {
        core.component_event(ROOT_ID, EventKind::Menu, &EventPayload::Map(fields));
    }

    fn click_item(
        core: &mut Core<TextEngine>,
        id: u32,
        heard: &Receiver<NativeEvent>,
    ) -> TrayAnchor {
        let click = ("id", PayloadValue::Number(f64::from(id)));
        let binding = ("trayBinding", PayloadValue::Number(42.0));
        let bounds = (
            "bounds",
            PayloadValue::Bounds(nsh_core::Bounds::new(
                Point::new(Points(-420.0), Points(-214.0)),
                Size::new(Points(30.0), Points(24.0)),
            )),
        );
        chosen(core, vec![click.clone(), binding.clone()]);
        assert!(heard.is_empty(), "a detached item can't open a menu");
        chosen(core, vec![click.clone(), bounds.clone()]);
        assert!(heard.is_empty(), "a location alone isn't a binding");
        chosen(core, vec![click, binding, bounds]);
        let NativeEvent::TrayMenu(anchor) = heard.try_recv().expect("the clicked item") else {
            panic!("not a menu request");
        };
        anchor
    }

    fn closed(
        core: &mut Core<TextEngine>,
        heard: &Receiver<NativeEvent>,
    ) -> (Ticket, Option<Pick>) {
        chosen(
            core,
            vec![
                ("id", PayloadValue::Number(0.0)),
                ("closed", PayloadValue::Bool(true)),
            ],
        );
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            core.run_component_tasks();
            if let Ok(NativeEvent::Tray(Reply::MenuClosed(ticket, pick))) = heard.try_recv() {
                return (ticket, pick);
            }
            assert!(
                std::time::Instant::now() < end,
                "the menu's close was never told"
            );
        }
    }

    fn popup(core: &mut Core<TextEngine>, anchor: TrayAnchor) -> Arc<[MenuItem]> {
        core.run_component_tasks();
        let (items, at) = desktop(core.commit())
            .into_iter()
            .find_map(|command| match command {
                DesktopCommand::PopupTrayMenu { items, anchor } => Some((items, anchor)),
                _ => None,
            })
            .expect("the menu");
        assert_eq!(at, anchor);
        items
    }

    #[test]
    fn the_item_asks_the_pump_and_its_menu_tells_the_pick_once_closed() {
        *shown() = Shown {
            set: false,
            position: usize::MAX,
            retry: None,
        };
        assert!(!offer(Some(3)), "no item yet");
        let (natives, heard) = async_channel::unbounded();
        NATIVES.set(Some(natives));
        let (ask, asks) = async_channel::unbounded();
        ASKS.set(Some(asks));
        let mut core = Core::new(
            TextEngine::default(),
            Size::new(Points(100.0), Points(100.0)),
        );
        core.set_environment(Environment {
            os: Os::MacOs,
            ..Environment::default()
        });
        core.mount_root(&Root::of::<WithItem>());
        let item = desktop(core.commit())
            .into_iter()
            .find_map(|command| match command {
                DesktopCommand::SetTray(Some(tray)) => Some(tray),
                _ => None,
            })
            .expect("the item");
        assert_eq!((item.tooltip.as_str(), item.menu.len()), ("Kumochi", 0));
        assert!(item.icon_template, "AppKit tints the tray artwork");
        let icon = item.icon.expect("Kumochi artwork instead of the app icon");
        let artwork = icon.data.expect("the menu bar icon travels with the app");
        assert_eq!(
            artwork.bytes(),
            include_bytes!("../../../../../assets/icon/tray-dark-32.png")
        );
        assert!(offer(Some(5)), "the item is set");
        placed(2);

        let anchor = click_item(&mut core, item.click, &heard);
        assert_eq!(
            anchor,
            TrayAnchor {
                center: Point::new(-405, -202),
                binding: 42
            }
        );

        ask.try_send((Ticket::new(1), anchor, MenuShows::default()))
            .expect("asked");
        let items = popup(&mut core, anchor);
        let MenuItem::Action(retry) = &items[0] else {
            panic!("Retry leads: {items:?}");
        };
        assert!(retry.enabled);
        let MenuItem::Submenu {
            items: positions, ..
        } = &items[4]
        else {
            panic!("the positions follow the opens: {items:?}");
        };
        let checked: Vec<_> = positions
            .iter()
            .map(|position| match position {
                MenuItem::Action(action) => action.checked,
                _ => None,
            })
            .collect();
        let mut third = [Some(false); 9];
        third[2] = Some(true);
        assert_eq!(checked, third);
        chosen(
            &mut core,
            vec![("id", PayloadValue::Number(f64::from(retry.id)))],
        );
        core.run_component_tasks();
        assert!(heard.try_recv().is_err(), "a pick waits for the close");
        assert!(matches!(
            closed(&mut core, &heard),
            (ticket, Some(Pick::Retry(5))) if ticket == Ticket::new(1)
        ));

        ask.try_send((Ticket::new(2), anchor, MenuShows::default()))
            .expect("asked");
        core.run_component_tasks();
        assert!(core.commit().is_some(), "the second menu opens");
        core.run_component_tasks();
        assert!(heard.try_recv().is_err(), "an open menu tells nothing");
        assert!(matches!(
            closed(&mut core, &heard),
            (ticket, None) if ticket == Ticket::new(2)
        ));

        let ticket = Ticket::new(3);
        let escape = Some((Escape::Stop, 1));
        let shows = MenuShows {
            escape,
            update: false,
        };
        ask.try_send((ticket, anchor, shows)).expect("asked");
        let items = popup(&mut core, anchor);
        stop_spares_a_hold_recognized_after_selection(&mut core, &heard, ticket, &items);
    }

    fn stop_spares_a_hold_recognized_after_selection(
        core: &mut Core<TextEngine>,
        heard: &Receiver<NativeEvent>,
        ticket: Ticket,
        items: &[MenuItem],
    ) {
        let MenuItem::Action(stop) = &items[0] else {
            panic!("Stop leads");
        };
        let link = crate::platform::tray_menu::stop_link();
        let gate = link.microphone_gate();
        let before = gate.arm_next().expect("before Stop").gesture();
        let click = ("id", PayloadValue::Number(f64::from(stop.id)));
        chosen(core, vec![click]);
        gate.release(before);
        let after = gate.arm_next().expect("after Stop, before close").gesture();
        link.track_input(after);
        let expected = Some(Pick::Escape(Escape::Stop, 1));
        assert_eq!(closed(core, heard), (ticket, expected));
        assert!(link.hold_stopped(before));
        assert!(link.input_is(after) && !link.hold_stopped(after));
        assert!(link.revoke_input_of(after));
    }
}

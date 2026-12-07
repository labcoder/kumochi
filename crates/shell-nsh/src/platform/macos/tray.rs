//! The menu bar item, through `NativeShell`'s tray. It's set as the root mounts with no menu of its
//! own: a click asks the pump, which admits the menu, and with it holds capture, before the menu
//! opens at the pointer, and hears the pick when it closes. Its rows match Windows' tray menu.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use async_channel::Sender;
use kumochi_shell_core::presence::tray::{TrayMenu, TrayPick};
use nsh_core::element::desktop::{MenuItem, popup_menu, set_tray, tray};
use nsh_core::element::{Owner, spawn};

use crate::platform::shell::NativeEvent;
use crate::platform::shell::tray::{Reply, Ticket};
use crate::platform::tray_menu::{Labels, picked};

/// What the next menu shows, written on the UI thread and read on the engine thread.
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

/// Sets the item with `text` as its tooltip, on the engine thread. A click asks the pump for the
/// menu; the point is unused, since the menu opens at the pointer.
pub(super) fn tooltip(text: String, natives: &Sender<NativeEvent>) {
    let natives = natives.clone();
    set_tray(tray().tooltip(text).on_click(move |_| {
        natives.try_send(NativeEvent::TrayMenu([0, 0])).ok();
    }));
    shown().set = true;
}

/// Enables Retry for the offer `id`, or omits it for `None`, and says whether a menu can offer it.
pub(super) fn offer(id: Option<u64>) -> bool {
    let mut shown = shown();
    shown.retry = id;
    shown.set
}

/// Checks the placed position's index in the next menu.
pub(super) fn placed(position: usize) {
    shown().position = position;
}

/// Opens the admitted menu for `ticket` at the pointer, on the engine thread, from a task `root`
/// owns, and tells `natives` what was picked once it closes; with no item, it closes unpicked.
pub(super) fn menu(ticket: Ticket, root: Owner, natives: &Sender<NativeEvent>) {
    let now = *shown();
    let natives = natives.clone();
    if !now.set {
        natives
            .try_send(NativeEvent::Tray(Reply::MenuClosed(ticket, None)))
            .ok();
        return;
    }
    let chosen = Rc::new(Cell::new(None));
    let items = rows(&Labels::english().menu(now.position, now.retry))
        .into_iter()
        .map(|row| item(row, &chosen))
        .collect();
    root.run(|| {
        let closed = popup_menu(items);
        spawn(async move {
            closed.await;
            let pick = chosen.get().and_then(|pick| picked(pick, now.retry));
            natives
                .try_send(NativeEvent::Tray(Reply::MenuClosed(ticket, pick)))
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

/// `menu`'s rows in Windows' order: an enabled Retry first, the opens, the positions with the
/// placed one checked, then a disabled Retry and Quit below a separator.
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
    let mut rows: Vec<Row<'a>> = first.into_iter().collect();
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
    rows.push(item(menu.quit, TrayPick::Quit));
    rows
}

fn item(row: Row<'_>, chosen: &Rc<Cell<Option<TrayPick>>>) -> MenuItem {
    let choose = |label: &str, pick| {
        let chosen = Rc::clone(chosen);
        MenuItem::new(label).on_select(move || chosen.set(Some(pick)))
    };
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

    fn present(_want: crate::platform::shell::Presentation) {}

    fn settle(_id: u64) {}

    fn offer(id: Option<u64>) -> Option<bool> {
        Some(offer(id))
    }

    fn tooltip(text: String, natives: &Sender<NativeEvent>) {
        tooltip(text, natives);
    }

    fn tray_menu(ticket: Ticket, _at: [i32; 2], root: Owner, natives: &Sender<NativeEvent>) {
        menu(ticket, root, natives);
    }

    /// Drops `reports`, so the root's cleanup writer ends at once: the Mac's dock frees nothing
    /// that can fail.
    fn watch_cleanup(_reports: Sender<()>) {}

    fn finish_cleanup() {}

    fn peek_retry(_offer: std::sync::Weak<u64>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn positions(labels: &[String; 9], checked: usize) -> Row<'_> {
        Row::Positions {
            label: "Dock position",
            items: (0..)
                .zip(labels.iter())
                .map(|(index, label)| (label.as_str(), TrayPick::Position(index), index == checked))
                .collect(),
        }
    }

    fn menu<'a>(labels: &'a [String; 9], retry: Option<&'a str>) -> TrayMenu<'a> {
        TrayMenu {
            open: Some("Open"),
            open_window: Some("Open as window"),
            settings: Some("Settings"),
            position_menu: "Dock position",
            positions: labels,
            retry,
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
                positions(&labels, 4),
                Row::Separator,
                item("Quit", TrayPick::Quit),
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
                positions(&labels, 4),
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

    #[test]
    fn an_offer_is_shown_only_once_the_item_is_set() {
        *shown() = Shown {
            set: false,
            position: usize::MAX,
            retry: None,
        };
        assert!(!offer(Some(3)));
        shown().set = true;
        placed(2);
        assert!(offer(Some(5)));
        assert_eq!(
            *shown(),
            Shown {
                set: true,
                position: 2,
                retry: Some(5)
            }
        );
        assert!(offer(None));
        assert_eq!(shown().retry, None);
    }
}

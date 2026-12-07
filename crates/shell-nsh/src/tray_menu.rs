//! The tray menu's words and what a pick from it means to the pump, for every system's tray.

use kumochi_protocol::message::DockPosition;
use kumochi_shell_core::presence::tray::{TrayMenu, TrayPick};
use kumochi_shell_core::presence::wanted::Tab;
use kumochi_shell_core::strings::{Strings, Text};

use crate::platform::shell::Pick;

pub(crate) struct Labels {
    open: String,
    open_window: String,
    settings: String,
    position_menu: String,
    positions: [String; 9],
    retry: String,
    quit: String,
}

impl Labels {
    pub(crate) fn english() -> Self {
        let strings = Strings::english();
        Self {
            open: strings.with_app(Text::OpenApp),
            open_window: strings.get(Text::OpenAsWindow),
            settings: strings.get(Text::Settings),
            position_menu: strings.get(Text::DockPosition),
            positions: Text::POSITIONS.map(|text| strings.get(text)),
            retry: strings.get(Text::Retry),
            quit: strings.with_app(Text::QuitApp),
        }
    }

    /// The menu with `position` checked (`usize::MAX` checks none) and Retry shown and enabled
    /// while `retry` offers one.
    pub(crate) fn menu(&self, position: usize, retry: Option<u64>) -> TrayMenu<'_> {
        TrayMenu {
            open: Some(&self.open),
            open_window: Some(&self.open_window),
            settings: Some(&self.settings),
            position_menu: &self.position_menu,
            positions: &self.positions,
            retry: retry.map(|_| self.retry.as_str()),
            quit: &self.quit,
            position,
            retry_enabled: retry.is_some(),
        }
    }
}

/// The pump's pick for the tray's `pick`, while Retry offers `offer`.
pub(crate) fn picked(pick: TrayPick, offer: Option<u64>) -> Option<Pick> {
    Some(match pick {
        TrayPick::Open => Pick::Open,
        TrayPick::OpenWindow => Pick::Window(Tab::Chat),
        TrayPick::Settings => Pick::Window(Tab::Settings),
        TrayPick::Position(index) => Pick::Position(*DockPosition::ALL.get(index)?),
        TrayPick::Retry => Pick::Retry(offer?),
        TrayPick::Quit => Pick::Quit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_shows_enabled_only_while_offered_and_the_position_is_kept() {
        let labels = Labels::english();
        let offered = labels.menu(2, Some(7));
        assert_eq!(
            (
                offered.retry.is_some(),
                offered.retry_enabled,
                offered.position
            ),
            (true, true, 2)
        );
        let withdrawn = labels.menu(usize::MAX, None);
        assert_eq!(
            (withdrawn.retry, withdrawn.retry_enabled, withdrawn.position),
            (None, false, usize::MAX)
        );
    }

    #[test]
    fn tray_picks_map_to_the_shells_picks() {
        let positions = [
            DockPosition::TopLeft,
            DockPosition::TopCenter,
            DockPosition::TopRight,
            DockPosition::MiddleLeft,
            DockPosition::Center,
            DockPosition::MiddleRight,
            DockPosition::BottomLeft,
            DockPosition::BottomCenter,
            DockPosition::BottomRight,
        ];
        for (index, position) in positions.into_iter().enumerate() {
            assert!(matches!(
                picked(TrayPick::Position(index), None),
                Some(Pick::Position(p)) if p == position
            ));
        }
        assert!(
            picked(TrayPick::Position(9), None).is_none(),
            "no tenth position"
        );
        assert!(matches!(
            picked(TrayPick::Retry, Some(7)),
            Some(Pick::Retry(7))
        ));
        assert!(picked(TrayPick::Retry, None).is_none());
        assert!(matches!(picked(TrayPick::Quit, None), Some(Pick::Quit)));
        assert!(matches!(picked(TrayPick::Open, None), Some(Pick::Open)));
        assert!(matches!(
            picked(TrayPick::Settings, None),
            Some(Pick::Window(Tab::Settings))
        ));
        assert!(matches!(
            picked(TrayPick::OpenWindow, None),
            Some(Pick::Window(Tab::Chat))
        ));
    }
}

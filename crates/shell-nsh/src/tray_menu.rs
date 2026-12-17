//! The tray menu's words and what a pick from it means to the pump, for every system's tray.

use kumochi_protocol::message::DockPosition;
use kumochi_shell_core::escape::Escape;
use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};
use kumochi_shell_core::presence::tray::{TrayMenu, TrayPick};
use kumochi_shell_core::presence::wanted::Tab;
use kumochi_shell_core::strings::Text;

use crate::platform::shell::Pick;
use crate::words::catalog;

pub(crate) struct Labels {
    open: String,
    open_window: String,
    settings: String,
    position_menu: String,
    positions: [String; 9],
    stop: String,
    clear: String,
    retry: String,
    quit: String,
}

impl Labels {
    pub(crate) fn english() -> Self {
        let strings = catalog();
        Self {
            open: strings.with_app(Text::OpenApp),
            open_window: strings.get(Text::OpenAsWindow),
            settings: strings.get(Text::Settings),
            position_menu: strings.get(Text::DockPosition),
            positions: Text::POSITIONS.map(|text| strings.get(text)),
            stop: strings.get(Text::Stop),
            clear: strings.get(Text::Clear),
            retry: strings.get(Text::Retry),
            quit: strings.with_app(Text::QuitApp),
        }
    }

    /// The menu with `position` checked (`usize::MAX` checks none), Retry shown and enabled
    /// while `retry` offers one, and the peek's Esc control mirrored while it shows `escape`.
    pub(crate) fn menu(
        &self,
        position: usize,
        retry: Option<u64>,
        escape: Option<Escape>,
    ) -> TrayMenu<'_> {
        TrayMenu {
            open: Some(&self.open),
            open_window: Some(&self.open_window),
            settings: Some(&self.settings),
            position_menu: &self.position_menu,
            positions: &self.positions,
            escape: escape.and_then(|escape| match escape {
                Escape::Stop => Some(self.stop.as_str()),
                Escape::Clear => Some(self.clear.as_str()),
                _ => None,
            }),
            retry: retry.map(|_| self.retry.as_str()),
            quit: &self.quit,
            position,
            retry_enabled: retry.is_some(),
        }
    }
}

/// The pump's pick for the tray's `pick`, while Retry offers `offer` and the menu showed
/// `escape`; the pump drops an Esc pick the peek no longer shows.
pub(crate) fn picked(pick: TrayPick, offer: Option<u64>, escape: Option<Escape>) -> Option<Pick> {
    Some(match pick {
        TrayPick::Open => Pick::Open,
        TrayPick::OpenWindow => Pick::Window(Tab::Chat),
        TrayPick::Settings => Pick::Settings(SettingsTarget::Row(Row::ShowScreen)),
        TrayPick::Position(index) => Pick::Position(*DockPosition::ALL.get(index)?),
        TrayPick::Escape => Pick::Escape(escape?),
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
        let offered = labels.menu(2, Some(7), None);
        assert_eq!(
            (
                offered.retry.is_some(),
                offered.retry_enabled,
                offered.position
            ),
            (true, true, 2)
        );
        let withdrawn = labels.menu(usize::MAX, None, None);
        assert_eq!(
            (withdrawn.retry, withdrawn.retry_enabled, withdrawn.position),
            (None, false, usize::MAX)
        );
    }

    #[test]
    fn the_peeks_esc_control_is_mirrored_with_its_word() {
        let labels = Labels::english();
        let words = [Escape::Stop, Escape::Clear, Escape::Dismiss]
            .map(|escape| labels.menu(0, None, Some(escape)).escape);
        assert_eq!(words, [Some("Stop"), Some("Clear"), None]);
        assert_eq!(labels.menu(0, None, None).escape, None);
        assert!(matches!(
            picked(TrayPick::Escape, None, Some(Escape::Clear)),
            Some(Pick::Escape(Escape::Clear))
        ));
        assert!(picked(TrayPick::Escape, Some(7), None).is_none());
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
                picked(TrayPick::Position(index), None, None),
                Some(Pick::Position(p)) if p == position
            ));
        }
        assert!(
            picked(TrayPick::Position(9), None, None).is_none(),
            "no tenth position"
        );
        assert!(matches!(
            picked(TrayPick::Retry, Some(7), None),
            Some(Pick::Retry(7))
        ));
        assert!(picked(TrayPick::Retry, None, None).is_none());
        assert!(matches!(
            picked(TrayPick::Quit, None, None),
            Some(Pick::Quit)
        ));
        assert!(matches!(
            picked(TrayPick::Open, None, None),
            Some(Pick::Open)
        ));
        assert!(matches!(
            picked(TrayPick::Settings, None, None),
            Some(Pick::Settings(SettingsTarget::Row(Row::ShowScreen)))
        ));
        assert!(matches!(
            picked(TrayPick::OpenWindow, None, None),
            Some(Pick::Window(Tab::Chat))
        ));
    }
}

//! When the user has switched apps under an overlay drawing. The rule is shared; each platform
//! only reports the process whose window came to the front, and only while an overlay drawing
//! shows. Kumochi's own windows never count, so the typing panel taking the front and handing it
//! back doesn't clear anything, and neither does another window of the same app.

use crate::presenter::Presenter;

/// What the caller does with the platform's foreground hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hook {
    /// The first overlay drawing shows: start reporting the window in front.
    Start,
    /// The last one went: stop.
    Stop,
}

/// The app the overlay drawings were shown over.
pub struct AppSwitch {
    /// This process: its windows, the typing panel among them, never count.
    ours: u32,
    /// The other app in front since the first overlay drawing showed, once one was reported.
    over: Option<u32>,
    hook: Hook,
}

impl std::fmt::Debug for AppSwitch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSwitch")
            .field("hook", &self.hook)
            .finish_non_exhaustive()
    }
}

impl AppSwitch {
    /// The rule for process `ours`, with no drawing shown.
    pub fn new(ours: u32) -> Self {
        Self {
            ours,
            over: None,
            hook: Hook::Stop,
        }
    }

    /// Ask once at the first shown overlay and once when the last one leaves.
    pub fn update(&mut self, presenter: &Presenter) -> Option<Hook> {
        let hook = if presenter.overlays() {
            Hook::Start
        } else {
            Hook::Stop
        };
        if hook == self.hook {
            return None;
        }
        self.hook = hook;
        if hook == Hook::Stop {
            self.over = None;
        }
        Some(hook)
    }

    /// Supply the panel's saved foreground on activation, or at hook start if it already owns focus.
    pub fn panel_took_front(&mut self, previous: u32) {
        if self.hook == Hook::Start && previous != 0 && previous != self.ours {
            self.over = Some(previous);
        }
    }

    /// The window of `process` is in front, as the hook reported it: at its start, then at
    /// each change. Whether that is another app than the one the drawings were shown over, so
    /// they go. Neither our windows nor an unknown owner (0) can establish or change the baseline.
    pub fn front(&mut self, process: u32) -> bool {
        if self.hook == Hook::Stop || process == 0 || process == self.ours {
            return false;
        }
        self.over
            .replace(process)
            .is_some_and(|over| over != process)
    }
}

#[cfg(test)]
mod tests {
    use super::{AppSwitch, Hook};
    use crate::presenter::fixture::{Charged, painter_fixture};

    const OURS: u32 = 40;
    const EDITOR: u32 = 7;
    const BROWSER: u32 = 9;

    fn shown_over(front: u32) -> AppSwitch {
        let mut switch = AppSwitch {
            hook: Hook::Start,
            ..AppSwitch::new(OURS)
        };
        assert!(!switch.front(front));
        switch
    }

    #[test]
    fn the_typing_panel_taking_the_front_and_handing_it_back_clears_nothing() {
        let mut switch = shown_over(EDITOR);
        assert!(!switch.front(OURS));
        assert!(!switch.front(EDITOR));
        assert!(switch.front(BROWSER));
    }

    #[test]
    fn another_app_from_the_typing_panel_clears() {
        let mut switch = shown_over(OURS);
        switch.panel_took_front(EDITOR);
        assert!(!switch.front(0));
        assert!(switch.front(BROWSER));
    }

    #[test]
    fn the_same_apps_second_window_clears_nothing() {
        let mut switch = shown_over(EDITOR);
        assert!(!switch.front(EDITOR));
        assert!(!switch.front(EDITOR));
    }

    #[test]
    fn a_drawing_shown_while_the_panel_is_in_front_is_over_the_app_the_panel_hands_back_to() {
        let mut switch = shown_over(OURS);
        switch.panel_took_front(EDITOR);
        assert!(!switch.front(EDITOR));
        assert!(!switch.front(0));
        assert!(switch.front(BROWSER));
    }

    #[test]
    fn an_unknown_owner_does_not_establish_or_replace_the_foreign_app() {
        let mut switch = shown_over(0);
        assert!(!switch.front(EDITOR));
        assert!(!switch.front(0));
        assert!(!switch.front(EDITOR));
        switch.panel_took_front(BROWSER);
        assert!(!switch.front(BROWSER));
        assert!(switch.front(EDITOR));
    }

    #[test]
    fn the_hook_starts_with_the_first_drawing_and_stops_with_the_last_once_each() {
        let (presenter, _) = painter_fixture(Box::new(Charged(0)));
        let mut switch = AppSwitch::new(OURS);
        assert_eq!(switch.update(&presenter), None);
        presenter.frames().borrow_mut().shown = true;
        assert_eq!(switch.update(&presenter), Some(Hook::Start));
        assert!(!switch.front(EDITOR));
        assert_eq!(switch.update(&presenter), None);
        presenter.frames().borrow_mut().hide();
        assert_eq!(switch.update(&presenter), Some(Hook::Stop));
        assert_eq!(switch.update(&presenter), None);
        assert!(!switch.front(EDITOR));
        presenter.frames().borrow_mut().shown = true;
        assert_eq!(switch.update(&presenter), Some(Hook::Start));
        assert!(!switch.front(BROWSER));
        assert!(switch.front(EDITOR));
    }
}

//! When the user has switched apps under an overlay drawing or screen marks. The rule is
//! shared; each platform only reports the process that came to the front. Kumochi's own windows
//! never count, so the typing panel taking the front and handing it back doesn't clear anything,
//! and neither does another window of the same app.

use crate::presenter::Presenter;

/// What the caller does with the platform's foreground hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hook {
    /// The first overlay drawing shows: start reporting the window in front.
    Start,
    /// The last one went: stop.
    Stop,
}

/// The other app something was shown over, as reports of the process in front set it.
#[derive(Clone, Copy, Default)]
pub struct Over {
    /// This process: its windows, the typing panel and its picker among them, never count.
    ours: u32,
    /// The other app in front since it was shown, once one was reported.
    app: Option<u32>,
}

impl std::fmt::Debug for Over {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Over")
            .field("known", &self.app.is_some())
            .finish_non_exhaustive()
    }
}

impl Over {
    /// Nothing known yet, for process `ours`.
    pub fn new(ours: u32) -> Self {
        Self { ours, app: None }
    }

    /// `previous` was in front before one of our windows took it, so that is the app shown over.
    pub fn took_front_from(&mut self, previous: u32) {
        if previous != 0 && previous != self.ours {
            self.app = Some(previous);
        }
    }

    /// The window of `process` is in front now. Whether that is another app than the one shown
    /// over, which it then becomes. Neither our windows nor an unknown owner (0) can establish
    /// or change it; the first other app establishes it without counting.
    pub fn front(&mut self, process: u32) -> bool {
        if process == 0 || process == self.ours {
            return false;
        }
        self.app
            .replace(process)
            .is_some_and(|over| over != process)
    }
}

/// The app the overlay drawings were shown over.
pub struct AppSwitch {
    over: Over,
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
            over: Over::new(ours),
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
            self.over = Over::new(self.over.ours);
        }
        Some(hook)
    }

    /// Supply the panel's saved foreground on activation, or at hook start if it already owns focus.
    pub fn panel_took_front(&mut self, previous: u32) {
        if self.hook == Hook::Start {
            self.over.took_front_from(previous);
        }
    }

    /// The window of `process` is in front, as the hook reported it: at its start, then at
    /// each change. Whether that is another app than the one the drawings were shown over
    /// ([`Over::front`]), so they go.
    pub fn front(&mut self, process: u32) -> bool {
        self.hook == Hook::Start && self.over.front(process)
    }
}

#[cfg(test)]
mod tests {
    use super::{AppSwitch, Hook, Over};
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
    fn only_another_app_than_the_one_shown_over_counts_never_ours_or_a_return() {
        let mut over = Over::new(OURS);
        for unknown_or_ours in [0, OURS] {
            assert!(!over.front(unknown_or_ours), "sets nothing");
        }
        assert!(
            !over.front(EDITOR),
            "the first other app is the one shown over"
        );
        // The panel or its picker takes the front and hands it back.
        assert!(!over.front(OURS));
        assert!(!over.front(0));
        assert!(!over.front(EDITOR));
        assert!(over.front(BROWSER));
        assert!(
            !over.front(BROWSER),
            "the new app is now the one shown over"
        );

        let mut over = Over::new(OURS);
        over.took_front_from(OURS);
        over.took_front_from(0);
        assert!(
            !over.front(EDITOR),
            "neither ours nor 0 was taken as the app"
        );
        let mut over = Over::new(OURS);
        over.took_front_from(EDITOR);
        assert!(over.front(BROWSER));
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
        let paint = || {
            let frames = presenter.frames();
            frames.borrow_mut().shown = true;
            assert!(!frames.borrow().paint(|_, _| Ok::<_, ()>(())));
        };
        let mut switch = AppSwitch::new(OURS);
        assert_eq!(switch.update(&presenter), None);
        paint();
        assert_eq!(switch.update(&presenter), Some(Hook::Start));
        assert!(!switch.front(EDITOR));
        assert_eq!(switch.update(&presenter), None);
        presenter.frames().borrow_mut().hide();
        assert_eq!(switch.update(&presenter), Some(Hook::Stop));
        assert_eq!(switch.update(&presenter), None);
        assert!(!switch.front(EDITOR));
        paint();
        assert_eq!(switch.update(&presenter), Some(Hook::Start));
        assert!(!switch.front(BROWSER));
        assert!(switch.front(EDITOR));
    }
}

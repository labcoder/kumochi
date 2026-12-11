//! When the user has switched apps under an overlay drawing. The rule is shared; each platform
//! only reports the process whose window came to the front, and only while an overlay drawing
//! shows. Kumochi's own windows never count, so the typing panel taking the front and handing it
//! back doesn't clear anything, and neither does another window of the same app.

/// What the caller does with the platform's foreground hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hook {
    /// The first overlay drawing shows: start reporting the window in front.
    Start,
    /// The last one went: stop.
    Stop,
}

/// The app the overlay drawings were shown over.
#[derive(Debug)]
pub struct AppSwitch {
    /// This process: its windows, the typing panel among them, never count.
    ours: u32,
    /// The other app in front since the first overlay drawing showed, once one was reported.
    over: Option<u32>,
    hook: Hook,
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

    /// The hook an overlay drawing showing now wants: `Start` while one does, `Stop` once none
    /// does. True only when that changes it, so the caller starts the hook with the first drawing
    /// and stops it with the last, once each.
    pub fn want(&mut self, hook: Hook) -> bool {
        if hook == self.hook {
            return false;
        }
        self.hook = hook;
        if hook == Hook::Stop {
            self.over = None;
        }
        true
    }

    /// The window of `process` is in front, as the hook reported it: at its start, then at
    /// each change. Whether that is another app than the one the drawings were shown over, so
    /// they go. A window no process could be named for reports 0 and counts as another app's.
    pub fn front(&mut self, process: u32) -> bool {
        if process == self.ours {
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

    const OURS: u32 = 40;
    const EDITOR: u32 = 7;
    const BROWSER: u32 = 9;

    fn shown_over(front: u32) -> AppSwitch {
        let mut switch = AppSwitch::new(OURS);
        assert!(switch.want(Hook::Start));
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
        let mut switch = shown_over(EDITOR);
        assert!(!switch.front(OURS));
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
        assert!(!switch.front(EDITOR));
        assert!(switch.front(BROWSER));
    }

    #[test]
    fn the_hook_starts_with_the_first_drawing_and_stops_with_the_last_once_each() {
        let mut switch = AppSwitch::new(OURS);
        let asked = [Hook::Stop, Hook::Start, Hook::Start, Hook::Stop, Hook::Stop]
            .map(|hook| switch.want(hook));
        assert_eq!(asked, [false, true, false, true, false]);
    }

    #[test]
    fn the_next_drawing_is_over_the_app_in_front_when_it_shows() {
        let mut switch = shown_over(EDITOR);
        assert!(switch.want(Hook::Stop));
        assert!(switch.want(Hook::Start));
        assert!(!switch.front(BROWSER));
        assert!(switch.front(EDITOR));
    }
}

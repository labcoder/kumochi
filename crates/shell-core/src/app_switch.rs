//! When the user has switched apps under an overlay drawing or screen marks. The rule is
//! shared; each platform only reports the process that came to the front. Kumochi's own windows
//! never count, so the typing panel taking the front and handing it back doesn't clear anything,
//! and neither does another window of the same app.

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

#[cfg(test)]
mod tests {
    use super::Over;

    const OURS: u32 = 40;
    const EDITOR: u32 = 7;
    const BROWSER: u32 = 9;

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
    }
}

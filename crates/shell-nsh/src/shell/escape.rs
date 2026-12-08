//! Esc's one decision, owned by the pump. The typing panel and the pop-out are its sources, and
//! shell-core's order says what a press does: stop what moves, then clear a drawing, then dismiss
//! the panel. The stop and the clear reach the presenter before the brain is told.

use std::time::Instant;

use kumochi_shell_core::escape::{self, Activity, AfterClear, Escape, Panel};
use kumochi_shell_core::presenter::owner::{self, Port};

use super::{Scenes, Shell};

impl Shell {
    /// One Esc press from the typing panel (`Panel::Open`) or the pop-out, which Esc never closes
    /// (`Panel::Closed`). An open question or a playing voice sample takes it first. True when
    /// the press dismisses the panel.
    pub(super) fn escape(&mut self, panel: Panel) -> bool {
        if self.close_question() || self.stop_sample() {
            return false;
        }
        match self.escape_decision(panel, Instant::now()) {
            Escape::Stop => {
                self.stop_moving();
            }
            Escape::Clear => self.clear_drawings(),
            Escape::Dismiss => return true,
            Escape::CancelPull | Escape::CancelEdit | Escape::Ignore => {}
        }
        false
    }

    pub(in crate::platform::shell) fn escape_decision(&self, panel: Panel, now: Instant) -> Escape {
        let runs = self.chat.runs();
        let Scenes::Drawn(drawings) = &self.scenes else {
            let activity = Activity {
                working: runs.working() && self.open_session().is_some(),
                ..Activity::default()
            };
            return escape::decide(activity, panel);
        };
        let presenter = drawings.presenter();
        let activity = Activity {
            working: runs.working() || presenter.live_work(now),
            drawing: (runs.drawing() && panel == Panel::Open) || presenter.drawn(),
            ..Activity::default()
        };
        escape::local_decision(activity, panel, presenter)
    }

    /// Esc's clear of an idle drawing: the presenter's own clear when it holds the scenes, which
    /// tells the brain, else the runs' `ClearDrawing`.
    fn clear_drawings(&mut self) {
        let Scenes::Drawn(drawings) = &self.scenes else {
            return;
        };
        let cleared = escape::clear(&mut self.chat.runs_mut(), drawings.presenter());
        self.drive(|driver| {
            driver.grant(cleared.credit);
            match cleared.then {
                AfterClear::Presenter => {
                    let effects = driver.presenter().clear(Instant::now());
                    owner::scene_effects(driver, effects);
                }
                AfterClear::Tell(Some(message)) => driver.tell(message),
                AfterClear::Tell(None) => {}
            }
        });
    }
}

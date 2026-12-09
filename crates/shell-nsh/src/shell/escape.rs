//! Esc's one decision, owned by the pump. The typing panel, the pop-out and Welcome are its
//! sources, and shell-core's order says what a press does: stop what moves, then clear a drawing,
//! then dismiss the panel. The stop and the clear reach the presenter before the brain is told.

use std::time::Instant;

use kumochi_shell_core::escape::{self, Activity, AfterClear, Escape, Panel, SpeechEscapeOwner};
use kumochi_shell_core::presenter::owner::{self, Port};
use kumochi_shell_core::settings::Field;

use super::{EscapeAsk, KeyEffect, Next, Owed, Scenes, Shell, TypingEvent};

const NAMES: [Field; 2] = [Field::Assistant, Field::User];

/// What a press of Esc goes to, in Esc's order: a pending hold, an open question, a playing voice
/// sample, then the panel's own decision.
enum EscapeTaker {
    Hold,
    Question,
    Sample,
    Panel(Panel),
}

impl Shell {
    /// One Esc press from the typing panel (`Panel::Open`) or the pop-out, which Esc never closes
    /// (`Panel::Closed`). A pending hold, an open question or a playing voice sample takes it
    /// first. True when the press dismisses the panel.
    pub(super) fn escape(&mut self, panel: Panel) -> bool {
        let panel = match self.escape_taker(panel) {
            EscapeTaker::Hold => {
                self.hold_cancel();
                return false;
            }
            EscapeTaker::Question => {
                self.close_question();
                return false;
            }
            EscapeTaker::Sample => {
                self.stop_sample();
                return false;
            }
            EscapeTaker::Panel(panel) => panel,
        };
        match self.escape_decision(panel, Instant::now()) {
            Escape::Stop => {
                self.stop_moving();
            }
            Escape::Clear => self.clear_drawings(),
            Escape::Dismiss => return true,
            Escape::CancelEdit => {
                for field in NAMES {
                    self.prefs.cancel(field);
                }
            }
            Escape::CancelPull | Escape::Ignore => {}
        }
        false
    }

    /// What a press of Esc from `panel` goes to.
    fn escape_taker(&self, panel: Panel) -> EscapeTaker {
        if self.hold.state.escape_owner().is_some() {
            EscapeTaker::Hold
        } else if self.asking() {
            EscapeTaker::Question
        } else if self.sample_view().active {
            EscapeTaker::Sample
        } else if NAMES
            .into_iter()
            .any(|field| self.prefs.editing(field) && !self.prefs.field(field).saving)
        {
            // An unsaved name in either Settings host is the host's edit, which Esc's order
            // cancels before it dismisses anything; one already saving can't be cancelled.
            EscapeTaker::Panel(Panel::SettingsEdit)
        } else {
            EscapeTaker::Panel(panel)
        }
    }

    /// The held plain Esc's press: the typing panel's own Esc when it was in front, else the
    /// pop-out's, which never dismisses.
    pub(super) fn key_escape(&mut self, owner: SpeechEscapeOwner, now: Instant) {
        match self.panel().filter(|_| owner == SpeechEscapeOwner::Panel) {
            Some(panel) => {
                let placed = self.typed(TypingEvent::Escape(panel.opening.id()), now);
                debug_assert!(placed.is_none(), "an Escape never places the dock");
            }
            None => {
                self.escape(Panel::Closed);
            }
        }
    }

    /// Plain Esc's press or the system's refusal of its hold, unless plain Esc failed.
    pub(super) fn plain_escaped(&mut self, effect: KeyEffect, now: Instant) {
        match effect {
            _ if self.plain_escape.failed => {}
            KeyEffect::Escape(owner) => self.key_escape(owner, now),
            KeyEffect::EscapeRefused(refused) => self.plain_escape.refused = refused,
            _ => {}
        }
    }

    /// Asks for plain Esc while a drawing is shown, as D1 holds it: what the presenter shows, or
    /// the runs' drawing while the typing panel is open.
    pub(super) fn escape_settle(&mut self) {
        let Some(wanted) = self.escape_wanted() else {
            return;
        };
        let ask = if wanted && !self.plain_escape.failed {
            EscapeAsk::Hold
        } else {
            EscapeAsk::Release
        };
        if ask != self.plain_escape.ask {
            self.plain_escape.ask = ask;
            self.owed.push(Owed::Next(Next::Escape(ask)));
        }
    }

    /// Whether a drawing wants plain Esc, held or not; none while drawings are refused.
    fn escape_wanted(&self) -> Option<bool> {
        let Scenes::Drawn(drawings) = &self.scenes else {
            return None;
        };
        Some(drawings.presenter().drawn() || (self.chat.runs().drawing() && self.panel().is_some()))
    }

    /// The peek's Esc control while the plain Esc a drawing wants isn't held, because plain Esc
    /// failed or the system refused it: what a press of it does, `Stop` or `Clear`, as
    /// [`Self::escape`] decides it for the key.
    /// None while the press would go to something else first.
    pub(super) fn escape_control(&self, now: Instant) -> Option<Escape> {
        if !(self.plain_escape.refused || self.plain_escape.failed)
            || self.escape_wanted() != Some(true)
        {
            return None;
        }
        let EscapeTaker::Panel(panel) = self.escape_taker(Panel::Closed) else {
            return None;
        };
        Some(self.escape_decision(panel, now))
            .filter(|decision| matches!(decision, Escape::Stop | Escape::Clear))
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

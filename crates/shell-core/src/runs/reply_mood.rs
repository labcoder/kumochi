use std::time::Instant;

use kumochi_protocol::message::{Phase, ReplyMood, RunId, ThreadId};

use super::Runs;
use crate::link::LinkState;
use crate::presence::kumo::{DONE, Facts, Run, Voice};

#[derive(Clone, Copy, Debug)]
pub(super) struct Expression {
    run: RunId,
    thread: ThreadId,
    revision: u64,
    mood: ReplyMood,
    phase: Display,
    data_ended: bool,
}

#[derive(Clone, Copy, Debug)]
enum Display {
    Waiting,
    Answering,
    Done(Instant),
}

impl Runs {
    pub(super) fn admit_expression(&mut self, run: RunId, thread: ThreadId) {
        self.expression = (self.connection.is_some()
            && self.thread() == Some(thread)
            && self.live.is_some_and(|live| live.run == run))
        .then_some(Expression {
            run,
            thread,
            revision: self.revision,
            mood: ReplyMood::Neutral,
            phase: Display::Waiting,
            data_ended: false,
        });
    }

    pub(super) fn expression_phase(
        &mut self,
        run: RunId,
        phase: Phase,
        now: impl FnOnce() -> Instant,
    ) {
        let Some(expression) = self.expression.as_mut().filter(|mood| mood.run == run) else {
            return;
        };
        match phase {
            Phase::Answering if matches!(expression.phase, Display::Waiting) => {
                expression.phase = Display::Answering;
            }
            Phase::Done if !matches!(expression.phase, Display::Done(_)) => {
                expression.phase = Display::Done(now() + DONE);
            }
            Phase::Interrupted | Phase::Failed => self.expression = None,
            _ => {}
        }
    }

    fn owns_expression(&self, expression: Expression) -> bool {
        self.connection.is_some()
            && expression.revision == self.revision
            && self.thread() == Some(expression.thread)
            && expression.run > self.fence
            && !self.holds(expression.thread)
            && !self.main_run_cleared(expression.run, expression.thread)
    }

    pub(super) fn apply_expression(&mut self, run: RunId, mood: ReplyMood) {
        if let Some(expression) = self.expression
            && expression.run == run
            && !expression.data_ended
            && self.owns_expression(expression)
        {
            self.expression = Some(Expression { mood, ..expression });
        }
    }

    pub(super) fn end_expression_data(&mut self, run: RunId) {
        if let Some(expression) = self.expression.as_mut().filter(|mood| mood.run == run) {
            expression.data_ended = true;
        }
    }

    pub(super) fn retire_expression(&mut self, run: RunId) {
        self.expression.take_if(|expression| expression.run == run);
    }

    /// Adds a semantic expression for this admitted reply without changing Kumo's status.
    /// `playing` names the actual run whose audio the host is playing, if known.
    #[must_use]
    pub fn kumo_reply_expression(
        &self,
        mut facts: Facts,
        playing: Option<RunId>,
        now: Instant,
    ) -> Facts {
        facts.reply_expression = self
            .expression
            .filter(|expression| {
                if facts.link != LinkState::Connected
                    || facts.listening
                    || facts.run != Run::None
                    || !self.owns_expression(*expression)
                    || expression.mood == ReplyMood::Neutral
                {
                    return false;
                }
                match (facts.voice, expression.phase) {
                    (_, Display::Waiting) => false,
                    (Voice::Speaking, Display::Answering) => playing == Some(expression.run),
                    (Voice::Speaking, Display::Done(until)) => {
                        now < until && playing == Some(expression.run)
                    }
                    (_, Display::Answering) => true,
                    (_, Display::Done(until)) => now < until,
                }
            })
            .map(|expression| expression.mood);
        facts
    }

    /// When the Done window of the expression `facts` show ends; no event marks that change.
    #[must_use]
    pub fn reply_expression_ends(&self, facts: &Facts) -> Option<Instant> {
        facts.reply_expression?;
        match self.expression?.phase {
            Display::Done(until) => Some(until),
            Display::Waiting | Display::Answering => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumochi_protocol::message::DataToShell;
    use std::time::Duration;

    const R: RunId = RunId(7);
    const T: ThreadId = ThreadId(1);

    fn live() -> Runs {
        let mut runs = Runs::default();
        runs.connected(1);
        runs.settings(T);
        runs
    }

    fn hint(run: RunId, mood: ReplyMood) -> DataToShell {
        DataToShell::ReplyMood { run, mood }
    }

    fn expression(runs: &Runs, now: Instant) -> Option<ReplyMood> {
        runs.kumo_reply_expression(Facts::READY, None, now)
            .reply_expression
    }

    #[test]
    fn a_successful_reply_uses_its_first_done_deadline_in_either_pipe_order() {
        let at = Instant::now();
        let deadline = at + DONE;
        let just_before = deadline.checked_sub(Duration::from_millis(1)).unwrap();
        for control_first in [false, true] {
            let mut runs = live();
            if control_first {
                let applied = runs.apply(R, T, Phase::Done, None, None, || at);
                assert_eq!(applied.credit, 0);
                assert_eq!(runs.apply_data(hint(R, ReplyMood::Sad), 17), 17);
                assert_eq!(runs.apply_data(DataToShell::RunEnd { run: R }, 8), 8);
            } else {
                runs.apply(R, T, Phase::Answering, None, None, || at);
                assert_eq!(runs.apply_data(hint(R, ReplyMood::Sad), 17), 17);
                assert_eq!(runs.apply_data(DataToShell::RunEnd { run: R }, 8), 8);
                assert_eq!(expression(&runs, at), Some(ReplyMood::Sad));
                runs.apply(R, T, Phase::Done, None, None, || at);
            }
            assert_eq!(expression(&runs, just_before), Some(ReplyMood::Sad));
            runs.apply(R, T, Phase::Done, None, None, || deadline);
            assert_eq!(runs.apply_data(hint(R, ReplyMood::Happy), 17), 17);
            assert_eq!(expression(&runs, just_before), Some(ReplyMood::Sad));
            assert_eq!(expression(&runs, deadline), None);
        }
        let mut late = live();
        late.apply(R, T, Phase::Done, None, None, || at);
        assert_eq!(expression(&late, deadline), None);
        assert_eq!(late.apply_data(hint(R, ReplyMood::Excited), 17), 17);
        assert_eq!(expression(&late, deadline), None);
        assert_eq!(late.apply_data(DataToShell::RunEnd { run: R }, 8), 8);
    }

    #[test]
    fn aside_from_its_own_reply_or_playback_operational_facts_win() {
        let at = Instant::now();
        let mut runs = live();
        runs.apply(R, T, Phase::Answering, None, None, || at);
        assert_eq!(runs.apply_data(hint(R, ReplyMood::Happy), 17), 17);
        let speaking = Facts {
            voice: Voice::Speaking,
            ..Facts::READY
        };
        assert_eq!(
            runs.kumo_reply_expression(speaking, Some(R), at)
                .reply_expression,
            Some(ReplyMood::Happy)
        );
        assert_eq!(
            runs.kumo_reply_expression(speaking, Some(RunId(8)), at)
                .reply_expression,
            None
        );
        for facts in [
            Facts {
                link: LinkState::Reconnecting,
                ..Facts::READY
            },
            Facts {
                listening: true,
                ..speaking
            },
            Facts {
                run: Run::NeedsYou(at),
                ..speaking
            },
            Facts {
                run: Run::Failed(at),
                ..speaking
            },
            Facts {
                run: Run::Done(at),
                ..Facts::READY
            },
        ] {
            let projected = runs.kumo_reply_expression(facts, Some(R), at);
            assert_eq!(projected, facts);
        }
        assert_eq!(runs.apply_data(hint(R, ReplyMood::Neutral), 17), 17);
        assert_eq!(expression(&runs, at), None);
        assert_eq!(runs.apply_data(hint(R, ReplyMood::Excited), 17), 17);
        assert_eq!(expression(&runs, at), Some(ReplyMood::Excited));
    }

    #[test]
    fn a_dropped_or_unselected_reply_never_recovers_an_expression_from_held_data() {
        let at = Instant::now();
        for phase in [Phase::Failed, Phase::Interrupted] {
            let mut runs = live();
            assert_eq!(runs.apply_data(hint(R, ReplyMood::Sad), 17), 0);
            assert_eq!(runs.apply(R, T, phase, None, None, || at).credit, 17);
            assert_eq!(expression(&runs, at), None);
            assert_eq!(runs.apply_data(hint(R, ReplyMood::Excited), 17), 17);
            assert_eq!(expression(&runs, at), None);
        }
        let mut runs = live();
        runs.apply(R, T, Phase::Answering, None, None, || at);
        runs.apply_data(hint(R, ReplyMood::Happy), 17);
        assert_eq!(expression(&runs, at), Some(ReplyMood::Happy));
        assert!(runs.select_thread(Some(ThreadId(2))));
        assert!(runs.select_thread(Some(T)));
        assert_eq!(expression(&runs, at), None);
        runs.disconnected();
        runs.connected(2);
        assert_eq!(runs.apply_data(hint(R, ReplyMood::Excited), 17), 17);
        assert_eq!(expression(&runs, at), None);
    }

    #[test]
    fn stop_fences_an_already_visible_expression_before_late_frames() {
        let at = Instant::now();
        let mut runs = live();
        runs.apply(R, T, Phase::Answering, None, None, || at);
        assert_eq!(runs.apply_data(hint(R, ReplyMood::Happy), 17), 17);
        assert_eq!(expression(&runs, at), Some(ReplyMood::Happy));
        runs.fence_run(R);
        assert_eq!(expression(&runs, at), None);
        assert_eq!(runs.apply_data(hint(R, ReplyMood::Excited), 17), 17);
        assert_eq!(expression(&runs, at), None);
        let next = RunId(R.0 + 1);
        runs.apply(next, T, Phase::Answering, None, None, || at);
        assert_eq!(runs.apply_data(hint(next, ReplyMood::Sad), 17), 17);
        assert_eq!(expression(&runs, at), Some(ReplyMood::Sad));
    }

    #[test]
    fn owned_stop_retires_the_expression_even_without_advancing_the_fence() {
        let at = Instant::now();
        let mut runs = live();
        runs.apply(R, T, Phase::Answering, None, None, || at);
        assert_eq!(runs.apply_data(hint(R, ReplyMood::Happy), 17), 17);
        assert_eq!(expression(&runs, at), Some(ReplyMood::Happy));
        assert_eq!(
            runs.stop_owned(super::super::RunTail {
                run: R,
                thread: T,
                control_closed: false,
                data_ended: false,
            }),
            Some(kumochi_protocol::message::ControlToBrain::Stop {
                run: R,
                revealed: Vec::new()
            }),
        );
        assert_eq!(expression(&runs, at), None);
        assert_eq!(runs.apply_data(hint(R, ReplyMood::Excited), 17), 17);
        runs.apply(R, T, Phase::Done, None, None, || at);
        assert_eq!(runs.apply_data(DataToShell::RunEnd { run: R }, 8), 8);
        assert_eq!(runs.apply_data(hint(R, ReplyMood::Sad), 17), 17);
        assert_eq!(expression(&runs, at), None);
    }
}

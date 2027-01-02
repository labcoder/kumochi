//! One custody request, possibly tried on more than one native stamp.

use nsh_core::element::{Composition, Input, cleanup};
use nsh_core::{InputSplice, InputStage, InputWrite, StampedEdit, StampedValue};

use super::{Answer, BoxEditor, Sent, Write};

pub(super) enum Request {
    Write(Write),
    Fill(Write),
    Clear(Write, String),
}

impl Request {
    pub(super) fn parts(&self) -> (&Write, Option<&str>) {
        match self {
            Self::Write(write) | Self::Fill(write) => (write, None),
            Self::Clear(write, sent) => (write, Some(sent)),
        }
    }
}

struct Attempt {
    request: Request,
    value: StampedValue,
    answer: Answer,
    changed: bool,
}

#[derive(Default)]
pub(super) struct Delivery {
    pub(super) bound: bool,
    composing: bool,
    last: Option<StampedEdit>,
    waiting: Option<Request>,
    attempt: Option<Attempt>,
}

impl Delivery {
    pub(super) fn value(&self) -> Option<StampedValue> {
        self.attempt.as_ref().map(|attempt| attempt.value.clone())
    }

    pub(super) fn busy(&self) -> bool {
        self.composing || self.attempt.is_some() || self.waiting.is_some()
    }

    fn invalidate(&mut self) {
        if let Some(attempt) = &mut self.attempt {
            attempt.changed = true;
            if let Some(stage) = &attempt.value.stage {
                stage.cancel();
            }
        }
    }
}

impl BoxEditor {
    pub(crate) fn bind(
        self,
        input: Input,
        changed: impl Fn() + Clone + 'static,
        cleared: impl Fn() + 'static,
    ) -> Input {
        self.delivery.with(|d| d.bound = true);
        cleanup(move || {
            self.finish_delivery();
            self.delivery.try_with(|d| *d = Delivery::default());
        });
        input
            .stamped_value(self.value())
            .on_stamped_change({
                let changed = changed.clone();
                move |edit: &StampedEdit| {
                    if self.native_edit(edit) {
                        changed();
                    }
                }
            })
            .on_composition_change(move |event: &Composition| {
                if event.composing {
                    self.begin_composition();
                } else if self.end_composition() {
                    changed();
                }
            })
            .on_input_write(move |result: &InputWrite| {
                if self.delivered(*result) {
                    cleared();
                }
            })
    }

    pub(super) fn receive(self, request: Request) {
        if self.delivery.with(|d| d.composing) {
            self.delivery.with(|d| d.waiting = Some(request));
        } else {
            self.decide(request);
        }
    }

    pub(super) fn stage(
        self,
        request: Request,
        text: String,
        join: Option<InputSplice>,
        answer: Answer,
    ) {
        let stamp = self.requested.get_untracked() + 1;
        let value = StampedValue {
            text,
            stamp,
            stage: Some(InputStage::new(join)),
        };
        self.delivery.with(|d| {
            d.attempt = Some(Attempt {
                request,
                value,
                answer,
                changed: false,
            });
        });
        self.requested.set(stamp);
    }

    pub(super) fn native_edit(self, edit: &StampedEdit) -> bool {
        self.delivery.with(Delivery::invalidate);
        if self.delivery.with(|d| d.composing) {
            // The draft sees a composition's edits as one: what they replaced between them.
            let Some(last) = self.delivery.with(|d| d.last.replace(edit.clone())) else {
                return false;
            };
            let (splice, changed) = match (last.splice, edit.splice) {
                (Some(a), Some(b)) => (a.then(b), false),
                (None, None) => (None, false),
                // One said nothing, so the two don't join: the draft takes what came before
                // as an edit of its own, and the rest is counted from there.
                (known, next) => (next, self.edited_by(&last.text, last.stamp, known)),
            };
            self.delivery.with(|d| {
                if let Some(last) = &mut d.last {
                    last.splice = splice;
                }
            });
            return changed;
        }
        self.edited_by(&edit.text, edit.stamp, edit.splice)
    }

    pub(super) fn begin_composition(self) {
        self.delivery.with(|d| {
            d.composing = true;
            d.invalidate();
        });
    }

    pub(super) fn end_composition(self) -> bool {
        let (last, waiting) = self.delivery.with(|d| {
            d.composing = false;
            (d.last.take(), d.waiting.take())
        });
        let changed = last.is_some_and(|edit| self.edited_by(&edit.text, edit.stamp, edit.splice));
        if let Some(request) = waiting {
            self.decide(request);
        }
        changed
    }

    pub(super) fn delivered(self, result: InputWrite) -> bool {
        let attempt = self.delivery.with(|d| {
            d.attempt
                .take_if(|attempt| attempt.value.stamp == result.stamp)
        });
        let Some(attempt) = attempt else { return false };
        if !result.shown {
            if attempt.changed {
                self.receive(attempt.request);
            } else {
                self.reject(&attempt.request);
            }
            if !self.delivery.with(|d| d.attempt.is_some()) {
                self.requested.update(|_| {});
            }
            return false;
        }
        self.accept(attempt)
    }

    fn accept(self, attempt: Attempt) -> bool {
        let cleared =
            matches!(attempt.request, Request::Clear(..)) && attempt.value.text.is_empty();
        self.draft.set(attempt.value.text);
        self.remember(attempt.value.stamp);
        self.answer(attempt.request.parts().0, attempt.answer, None);
        cleared
    }

    /// Settles a write the field hasn't answered. The words of a clear it never showed, and what its
    /// edits made of them, if the draft lost them.
    pub(super) fn finish_delivery(self) -> Option<(String, Sent)> {
        let (attempt, waiting) = (self.delivery)
            .try_with(|d| (d.attempt.take(), d.waiting.take()))
            .unwrap_or_default();
        let unanswered = match attempt {
            Some(attempt) if attempt.value.stage.as_ref().is_some_and(InputStage::cancel) => {
                self.accept(attempt);
                None
            }
            attempt => attempt.map(|attempt| attempt.request),
        };
        self.unshown(unanswered.or(waiting)?)
    }

    /// The field goes before it showed `request`. A clear's words went all the same, so it's decided
    /// on the draft the box keeps; any other write goes back to custody with its words.
    fn unshown(self, request: Request) -> Option<(String, Sent)> {
        let Request::Clear(write, sent) = &request else {
            self.reject(&request);
            return None;
        };
        let posted = self.posted.with(|posted| {
            let mut posted = posted.iter();
            posted.find_map(|(at, fate)| (Some(*at) == write.if_at).then_some(*fate))
        });
        let sent = (sent.clone(), posted.unwrap_or(Sent::Broken));
        self.decide(request);
        let decided = self.delivery.with(|d| d.attempt.take())?;
        // No new stamp: the field never showed this, and its keys are made on the old one.
        self.draft.set(decided.value.text);
        self.answer(decided.request.parts().0, decided.answer, None);
        Some(sent)
    }

    fn reject(self, request: &Request) {
        if let Some(at) = self.at.get() {
            let (write, _) = request.parts();
            let answer = if write.late.is_some() {
                Answer::Conflict(at)
            } else {
                Answer::Declined(at)
            };
            self.answer(write, answer, None);
        }
    }
}

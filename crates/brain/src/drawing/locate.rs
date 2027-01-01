//! A named screen mark waits once, in record order, before ordinary admission.

use std::{fmt, sync::Arc, time::Duration};

use kumochi_protocol::message::RunId;
use kumochi_scene::{Record, Text, limits::MAX_SCREEN_MARKS, screen::box_target};
use tokio::sync::{Notify, Semaphore, oneshot};

use super::{Drawing, Input, Output, Shared, Stale, Wait};
use crate::{context::MarkImage, engines::CallId, screen::ocr};

/// The model's targets. The runtime supplies the image from the same live run only.
#[derive(Clone, PartialEq)]
pub struct LocateJob {
    pub(crate) run: RunId,
    serial: u64,
    hints: Vec<ocr::Hint>,
    cancel: Shared<Notify>,
    budget: Duration,
}

impl fmt::Debug for LocateJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocateJob")
            .field("marks", &self.hints.len())
            .finish_non_exhaustive()
    }
}

impl Drawing {
    pub(super) fn locate(
        &mut self,
        run: RunId,
        call: &CallId,
        record: &mut Record,
        hints: Vec<(usize, Text)>,
    ) -> Option<LocateJob> {
        if hints.is_empty() || hints.len() > MAX_SCREEN_MARKS || self.tuning.mark_text.is_zero() {
            return None;
        }
        self.calls[self.open_call(run, call)?].picture?;
        let Record::Step(step) = record else {
            return None;
        };
        let hints: Vec<_> = hints
            .into_iter()
            .filter_map(|(index, text)| {
                if text.as_str().trim().is_empty() {
                    return None;
                }
                Some((index, *box_target(step, index)?, text))
            })
            .collect();
        if hints.is_empty() {
            return None;
        }
        self.serial += 1;
        Some(LocateJob {
            run,
            serial: self.serial,
            hints,
            cancel: Shared(Arc::new(Notify::new())),
            budget: self.tuning.mark_text,
        })
    }

    pub(super) fn located(
        &mut self,
        serial: u64,
        boxes: ocr::Located,
        out: &mut Output,
    ) -> Result<(), Stale> {
        let pending = self
            .pending
            .take_if(|p| p.serial == serial && matches!(p.wait, Wait::Locate { .. }))
            .ok_or(Stale)?;
        let Wait::Locate {
            run,
            call,
            mut record,
            step_position,
            ..
        } = pending.wait
        else {
            unreachable!()
        };
        if let Record::Step(step) = &mut *record {
            for (index, bounds) in boxes {
                if let Some(target) = box_target(step, index) {
                    *target = bounds;
                }
            }
        }
        self.record(run, &call, *record, step_position, out);
        Ok(())
    }
}

impl LocateJob {
    pub(super) fn cancel(&self) -> Arc<Notify> {
        Arc::clone(&self.cancel.0)
    }

    pub(crate) async fn resolve(self, image: Option<MarkImage>) -> Input {
        static SLOT: Semaphore = Semaphore::const_new(1);
        let (send, receive) = oneshot::channel();
        let deadline = tokio::time::Instant::now() + self.budget;
        if let (Some(image), Ok(slot)) = (image, SLOT.try_acquire()) {
            let started = std::thread::Builder::new()
                .name("mark-text".into())
                .spawn(move || {
                    let boxes = ocr::locate(&image, self.hints, || send.is_closed());
                    drop(slot);
                    drop(send.send(boxes));
                });
            if started.is_err() {
                tracing::warn!("the text recognition thread didn't start");
            }
        } else {
            drop(send);
        }
        let boxes = wait(receive, &self.cancel.0, deadline).await;
        Input::Located {
            serial: self.serial,
            boxes,
        }
    }
}

async fn wait(
    result: oneshot::Receiver<ocr::Located>,
    cancel: &Notify,
    deadline: tokio::time::Instant,
) -> ocr::Located {
    tokio::select! {
        biased;
        () = cancel.notified() => Vec::new(),
        () = tokio::time::sleep_until(deadline) => Vec::new(),
        boxes = result => boxes.unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::Instant;

    #[tokio::test(start_paused = true)]
    async fn a_silent_recognizer_cannot_hold_a_mark_or_revive_it_later() {
        let cancel = Notify::new();
        let (send, receive) = oneshot::channel();
        let deadline = Instant::now() + Duration::from_millis(300);
        assert_eq!(wait(receive, &cancel, deadline).await, []);
        assert!(Instant::now() >= deadline);
        assert!(send.send(Vec::new()).is_err());

        let deadline = Instant::now() + Duration::from_secs(1);
        let (send, receive) = oneshot::channel();
        cancel.notify_one();
        assert_eq!(wait(receive, &cancel, deadline).await, []);
        assert!(send.is_closed() && Instant::now() < deadline);

        let (send, receive) = oneshot::channel();
        drop(send);
        assert_eq!(wait(receive, &cancel, deadline).await, []);
        assert!(Instant::now() < deadline);
    }
}

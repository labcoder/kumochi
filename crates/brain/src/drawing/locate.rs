//! A named screen mark waits once, in record order, before ordinary admission.

use std::{fmt, sync::Arc, time::Duration};

use kumochi_protocol::message::RunId;
use kumochi_scene::{Record, Text, limits::MAX_SCREEN_MARKS, screen::box_target};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::time::Instant;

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
        boxes: Vec<ocr::Located>,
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
        let (send, receive) = mpsc::channel(MAX_SCREEN_MARKS);
        let deadline = Instant::now() + self.budget;
        if let (Some(image), Ok(slot)) = (image, SLOT.try_acquire()) {
            let started = std::thread::Builder::new()
                .name("mark-text".into())
                .spawn(move || {
                    let _slot = slot;
                    for hint in self.hints {
                        if send.is_closed() || Instant::now() >= deadline {
                            break;
                        }
                        if let Some(found) = ocr::locate(&image, hint)
                            && (Instant::now() >= deadline || send.try_send(found).is_err())
                        {
                            break;
                        }
                    }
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
    mut result: mpsc::Receiver<ocr::Located>,
    cancel: &Notify,
    deadline: Instant,
) -> Vec<ocr::Located> {
    let mut boxes = Vec::new();
    loop {
        tokio::select! {
            biased;
            () = cancel.notified() => return Vec::new(),
            found = result.recv() => match found {
                Some(found) => boxes.push(found),
                None => return boxes,
            },
            () = tokio::time::sleep_until(deadline) => return boxes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_silent_recognizer_cannot_hold_a_mark_or_revive_it_later() {
        let cancel = Notify::new();
        let (send, receive) = mpsc::channel(1);
        let deadline = Instant::now() + Duration::from_millis(300);
        let first = (1, [kumochi_scene::Finite::try_from(5.).unwrap(); 4]);
        send.try_send(first).unwrap();
        assert_eq!(wait(receive, &cancel, deadline).await, [first]);
        assert!(Instant::now() >= deadline);
        assert!(send.try_send(first).is_err());

        let deadline = Instant::now() + Duration::from_secs(1);
        let (send, receive) = mpsc::channel(1);
        send.try_send(first).unwrap();
        cancel.notify_one();
        assert_eq!(wait(receive, &cancel, deadline).await, []);
        assert!(send.is_closed() && Instant::now() < deadline);

        let (send, receive) = mpsc::channel(1);
        drop(send);
        assert_eq!(wait(receive, &cancel, deadline).await, []);
        assert!(Instant::now() < deadline);
    }
}

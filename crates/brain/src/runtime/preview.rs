//! Loaded link previews: the fetches one connection started, answered on that connection only.

use std::collections::HashMap;

use kumochi_protocol::message::ControlToShell;
use kumochi_protocol::preview::{PreviewFailure, PreviewText, PreviewUrl};
use tokio::task::{AbortHandle, Id, JoinError, JoinSet};

use super::{Ended, Full, Link};
use crate::link_preview::Fetcher;

/// The most previews one connection loads at once.
const MAX_PREVIEWS: usize = 2;

/// The previews one connection loads: at most [`MAX_PREVIEWS`] at once, every request answered
/// once, and every fetch aborted with the connection.
#[derive(Default)]
pub(super) struct PreviewWork {
    tasks: JoinSet<PreviewDone>,
    /// Each running task's request, with its id and how to abort it.
    running: HashMap<u32, (Id, AbortHandle)>,
}

impl PreviewWork {
    /// The next finished preview as its request and result, or nothing while none runs. A task
    /// that ended without an answer comes back as the request it fetched for, failed.
    pub(super) async fn next(&mut self) -> Option<(u32, Result<PreviewText, PreviewFailure>)> {
        loop {
            if self.tasks.is_empty() {
                return std::future::pending().await;
            }
            match self.tasks.join_next().await? {
                Ok(done) => {
                    if let Some(answer) = self.completed(done) {
                        return Some(answer);
                    }
                }
                // An aborted task's answer was given up by its cancel; another may still run.
                Err(error) => {
                    if let Some(request) = self.failed(&error) {
                        return Some((request, Err(PreviewFailure::Failed)));
                    }
                }
            }
        }
    }

    /// Aborts the fetch for `request` if it still runs. Its answer is the shell's to discard.
    pub(super) fn cancel(&mut self, request: u32) {
        if let Some((_, abort)) = self.running.remove(&request) {
            abort.abort();
        }
    }

    /// One finished task's answer, if its request still waits: a cancelled one is skipped, so
    /// one owner decides each request's single answer.
    fn completed(
        &mut self,
        done: PreviewDone,
    ) -> Option<(u32, Result<PreviewText, PreviewFailure>)> {
        self.running.remove(&done.request)?;
        Some((done.request, done.result))
    }

    /// The request of a task that ended without an answer, if one was running: an aborted task
    /// was already answered by its cancel.
    fn failed(&mut self, error: &JoinError) -> Option<u32> {
        let request = self
            .running
            .iter()
            .find_map(|(request, (id, _))| (*id == error.id()).then_some(*request))?;
        self.running.remove(&request);
        Some(request)
    }

    fn spawn(&mut self, request: u32, url: String) {
        let abort = self.tasks.spawn(async move {
            let result = Fetcher::new().load(&url).await;
            PreviewDone { request, result }
        });
        self.running.insert(request, (abort.id(), abort));
    }
}

/// One loaded preview on its way back to the connection that asked.
struct PreviewDone {
    request: u32,
    result: Result<PreviewText, PreviewFailure>,
}

impl Link<'_, '_> {
    /// Starts loading a preview of `url`, or answers that it didn't start because this
    /// connection already loads the most it does.
    pub(super) fn preview_started(
        &mut self,
        previews: &mut PreviewWork,
        request: u32,
        url: &PreviewUrl,
    ) -> Result<(), Ended> {
        while let Some(finished) = previews.tasks.try_join_next() {
            self.preview_answered(previews, finished)?;
        }
        if previews.running.len() >= MAX_PREVIEWS {
            return self.preview_refused(request, PreviewFailure::Failed);
        }
        previews.spawn(request, url.as_str().to_owned());
        Ok(())
    }

    /// Answers `request` with `failure`: the preview didn't start.
    pub(super) fn preview_refused(
        &mut self,
        request: u32,
        failure: PreviewFailure,
    ) -> Result<(), Ended> {
        self.control(&ControlToShell::LinkPreview {
            request,
            result: Err(failure),
        })
        .map_err(|Full| Ended::Lost)
    }

    /// Answers one finished task, or the request it fetched for if it ended without an answer.
    fn preview_answered(
        &mut self,
        previews: &mut PreviewWork,
        finished: Result<PreviewDone, JoinError>,
    ) -> Result<(), Ended> {
        match finished {
            Ok(done) => match previews.completed(done) {
                Some((request, result)) => self
                    .control(&ControlToShell::LinkPreview { request, result })
                    .map_err(|Full| Ended::Lost),
                None => Ok(()),
            },
            Err(error) => match previews.failed(&error) {
                Some(request) => self.preview_refused(request, PreviewFailure::Failed),
                None => Ok(()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn a_finished_request_is_answered_once() {
        let mut previews = PreviewWork::default();
        // An empty URL is refused at once, so the fetch finishes before it is read.
        previews.spawn(1, String::new());
        let (request, result) = previews.next().await.expect("one answer");
        assert_eq!(request, 1);
        assert_eq!(result, Err(PreviewFailure::Refused));
        assert!(tokio::time::timeout(WAIT, previews.next()).await.is_err());
    }

    #[tokio::test]
    async fn a_finished_request_cancelled_before_it_is_read_is_not_answered() {
        let mut previews = PreviewWork::default();
        previews.spawn(1, String::new());
        // The fetch finishes before the cancel arrives, so its answer is queued: the race the
        // owner decides, with the check removed answering it.
        tokio::time::sleep(Duration::from_millis(20)).await;
        previews.cancel(1);
        assert!(tokio::time::timeout(WAIT, previews.next()).await.is_err());
    }

    #[tokio::test]
    async fn a_running_request_is_aborted_and_another_still_answers() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let mut previews = PreviewWork::default();
        let running = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let (started, flag) = (Arc::clone(&running), Arc::clone(&finished));
        // A fetch still in flight: it would finish, and say so, in a moment.
        let abort = previews.tasks.spawn(async move {
            started.store(true, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(50)).await;
            flag.store(true, Ordering::Relaxed);
            PreviewDone {
                request: 1,
                result: Err(PreviewFailure::Failed),
            }
        });
        previews.running.insert(1, (abort.id(), abort));
        previews.spawn(2, String::new());
        while !running.load(Ordering::Relaxed) {
            tokio::task::yield_now().await;
        }
        previews.cancel(1);
        // The cancelled fetch never finishes, and the other request still answers.
        let (request, result) = previews.next().await.expect("one answer");
        assert_eq!((request, result), (2, Err(PreviewFailure::Refused)));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !finished.load(Ordering::Relaxed),
            "the cancelled fetch was aborted"
        );
    }
}

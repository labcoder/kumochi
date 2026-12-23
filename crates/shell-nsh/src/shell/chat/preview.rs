//! Link previews the user asked to load: one request per link, answered by the brain on the
//! connection that asked, and shown under the answer the link is in.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{ControlToBrain, ThreadId};
use kumochi_protocol::preview::{PreviewFailure, PreviewText, PreviewUrl};
use kumochi_shell_core::threads::chat::RowKey;

use super::{Model, Visit};
use crate::platform::shell::{Next, Owed, Shell};

/// What a link's preview shows in its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PreviewShown {
    Loading,
    Loaded(PreviewText),
    Failed,
}

/// The conversation a preview belongs to: the history epoch and the thread read in it.
pub(super) type Reading = (u64, ThreadId);

/// The preview cancels waiting for the link, and the one wake that will retry them: a full
/// control queue must not multiply its wakes.
#[derive(Default)]
pub(super) struct Retirement {
    pub(super) waiting: Vec<u32>,
    retry_at: Option<Instant>,
}

impl Retirement {
    /// Queues the refused cancels and names the deadline to retry them at, when none waits.
    fn retry(&mut self, refused: Vec<u32>, now: Instant) -> Option<Instant> {
        self.waiting.extend(refused);
        if self.retry_at.is_some() {
            return None;
        }
        let at = now + Duration::from_millis(16);
        self.retry_at = Some(at);
        Some(at)
    }

    /// Forgets a deadline that has fired, so the pass it woke can set the next one.
    fn due(&mut self, now: Instant) {
        if self.retry_at.is_some_and(|at| at <= now) {
            self.retry_at = None;
        }
    }
}

/// The previews of the open conversation. They belong to its reading, so a replaced history
/// starts empty, and to the visit that asked, so leaving retires its fetches.
#[derive(Default)]
pub(super) struct Previews {
    next: u32,
    /// The reading these belong to, and what it shows.
    reading: Option<(Reading, Shown)>,
    /// Requests the brain is answering, by number.
    pending: HashMap<u32, Asked>,
}

/// One clicked link waiting for its answer.
struct Asked {
    visit: usize,
    url: String,
}

/// What one reading shows: the links each answer row asked about, and each link's state.
#[derive(Default)]
struct Shown {
    asked: HashMap<RowKey, Vec<String>>,
    shown: HashMap<String, PreviewShown>,
}

impl Previews {
    /// Enters `reading`, retiring every other one, none included: its cards go, and the
    /// requests still in flight for it are returned to be cancelled.
    pub(super) fn sync(&mut self, reading: Option<Reading>) -> Vec<u32> {
        if self.reading.as_ref().map(|(current, _)| *current) == reading {
            return Vec::new();
        }
        let cancels = self.pending.drain().map(|(request, _)| request).collect();
        self.reading = reading.map(|reading| (reading, Shown::default()));
        cancels
    }

    /// Leaves the view `visit`: its requests in flight are returned to be cancelled.
    pub(super) fn leave(&mut self, visit: usize) -> Vec<u32> {
        let leaving: Vec<u32> = self
            .pending
            .iter()
            .filter_map(|(request, asked)| (asked.visit == visit).then_some(*request))
            .collect();
        leaving
            .into_iter()
            .filter_map(|request| self.stop(request))
            .collect()
    }

    /// Forgets everything the open conversation shows, returning its requests to cancel.
    pub(super) fn clear(&mut self) -> Vec<u32> {
        if let Some((_, shown)) = &mut self.reading {
            *shown = Shown::default();
        }
        self.pending.drain().map(|(request, _)| request).collect()
    }

    /// The request number for loading `url` under `key`, or none while that link is loading or
    /// already loaded. A click always records which row asked, even when the fetch is shared.
    pub(super) fn request(&mut self, visit: usize, key: RowKey, url: &str) -> Option<u32> {
        let (_, shown) = self.reading.as_mut()?;
        let asked = shown.asked.entry(key).or_default();
        if !asked.iter().any(|asked| asked == url) {
            asked.push(url.to_owned());
        }
        if shown
            .shown
            .get(url)
            .is_some_and(|shown| *shown != PreviewShown::Failed)
        {
            return None;
        }
        self.next = self.next.wrapping_add(1).max(1);
        let request = self.next;
        shown.shown.insert(url.to_owned(), PreviewShown::Loading);
        self.pending.insert(
            request,
            Asked {
                visit,
                url: url.to_owned(),
            },
        );
        Some(request)
    }

    /// The brain answered `request`, if it still waits: a cancelled or retired one is
    /// discarded.
    pub(super) fn settle(
        &mut self,
        reading: Option<Reading>,
        request: u32,
        result: Result<PreviewText, PreviewFailure>,
    ) {
        let Some(asked) = self.pending.remove(&request) else {
            return;
        };
        let Some((current, shown)) = &mut self.reading else {
            return;
        };
        if Some(*current) != reading {
            return;
        }
        let state = match result {
            Ok(text) => PreviewShown::Loaded(text),
            Err(_) => PreviewShown::Failed,
        };
        shown.shown.insert(asked.url, state);
    }

    /// The request never left: its link may be tried again.
    pub(super) fn unsent(&mut self, request: u32) {
        let Some(asked) = self.pending.remove(&request) else {
            return;
        };
        if let Some((_, shown)) = &mut self.reading {
            shown.shown.insert(asked.url, PreviewShown::Failed);
        }
    }

    /// Forgets every request in flight: a new connection answers only its own, and a later
    /// answer with the same number must not settle this one.
    pub(super) fn disconnected(&mut self) {
        for (_, asked) in self.pending.drain() {
            if let Some((_, shown)) = &mut self.reading {
                shown.shown.remove(&asked.url);
            }
        }
    }

    /// What `key`'s answer shows, by URL.
    pub(super) fn of(&self, reading: Option<Reading>, key: RowKey) -> Vec<(String, PreviewShown)> {
        let Some((current, shown)) = &self.reading else {
            return Vec::new();
        };
        if Some(*current) != reading {
            return Vec::new();
        }
        let Some(asked) = shown.asked.get(&key) else {
            return Vec::new();
        };
        asked
            .iter()
            .filter_map(|url| Some((url.clone(), shown.shown.get(url)?.clone())))
            .collect()
    }

    /// Test fixture: files `url` under `key` showing `shown`, as a clicked and answered link.
    #[cfg(test)]
    pub(super) fn fixture(
        &mut self,
        reading: Option<Reading>,
        key: RowKey,
        url: &str,
        shown: PreviewShown,
    ) {
        self.sync(reading);
        let Some((_, state)) = &mut self.reading else {
            return;
        };
        let asked = state.asked.entry(key).or_default();
        if !asked.iter().any(|asked| asked == url) {
            asked.push(url.to_owned());
        }
        state.shown.insert(url.to_owned(), shown);
    }

    /// Stops waiting for `request`: its link shows nothing until clicked again.
    fn stop(&mut self, request: u32) -> Option<u32> {
        let asked = self.pending.remove(&request)?;
        if let Some((_, shown)) = &mut self.reading {
            shown.shown.remove(&asked.url);
        }
        Some(request)
    }
}

impl Model {
    /// The conversation previews belong to: its history epoch and thread, while online.
    pub(super) fn reading(&self) -> Option<Reading> {
        let (threads, _) = self.member();
        threads
            .open
            .filter(|_| threads.online())
            .map(|thread| (self.retired_at, thread))
    }

    /// The previews `key`'s answer shows, by URL. Every row of one run shares its cards, so a
    /// stored answer's row takes over from the live one under a new key.
    pub(super) fn preview_of(&self, key: RowKey) -> Vec<(String, PreviewShown)> {
        self.previews.of(self.reading(), self.owner_key(key))
    }

    /// The row previews are filed under, read and written through this one mapping: a run's
    /// rows share its cards, and an event row of the conversation's member takes its run's.
    pub(super) fn owner_key(&self, key: RowKey) -> RowKey {
        match key {
            RowKey::Answer(run) | RowKey::AnswerAfter(run, _) => RowKey::Answer(run),
            RowKey::Event(event) => self
                .member()
                .0
                .events
                .iter()
                .find(|stored| stored.id == event)
                .and_then(|stored| stored.run)
                .map_or(key, RowKey::Answer),
            _ => key,
        }
    }
}

impl Shell {
    /// Queues that retirement without sending: a Stop's own controls go first, so a retryable
    /// cancel never takes the last control slot. Whoever queued them sends them after its stops.
    pub(crate) fn queue_preview_retirement(&mut self) {
        let mut m = self.chat.0.borrow_mut();
        let visit = m.visit.as_ref().map(Visit::id);
        if let Some(visit) = visit {
            let cancels = m.previews.leave(visit);
            if !cancels.is_empty() {
                m.retiring.waiting.extend(cancels);
                // The rows showing the cards read the version: a retired Loading must go.
                m.refresh();
            }
        }
    }

    /// Asks the brain for a preview of `url`, clicked in `key`'s answer.
    pub(super) fn load_preview(&mut self, visit: &Visit, key: RowKey, url: String) {
        if self.chat.0.borrow().visit.as_ref() != Some(visit) {
            return;
        }
        // Admit the click only under the reading shown now, after retiring a replaced one.
        self.chat.0.borrow_mut().refresh();
        self.send_preview_cancels();
        let Some(session) = self.session.as_ref().filter(|session| session.open()) else {
            return;
        };
        let Ok(url) = PreviewUrl::new(url) else {
            return;
        };
        if !previewable(url.as_str()) {
            return;
        }
        let request = {
            let mut m = self.chat.0.borrow_mut();
            let key = m.owner_key(key);
            let Some(request) = m.previews.request(visit.id(), key, url.as_str()) else {
                return;
            };
            // Show the request waiting before its answer arrives.
            m.refresh();
            request
        };
        if !self
            .link
            .send_control(session, ControlToBrain::LinkPreview { request, url })
        {
            self.chat.0.borrow_mut().previews.unsent(request);
        }
    }

    /// Sends the preview cancels the model retired, keeping a refused one for the next pass.
    /// Every retirement goes through the model's queue, so none depends on which event moved
    /// the conversation.
    pub(crate) fn send_preview_cancels(&mut self) {
        self.send_preview_cancels_at(Instant::now());
    }

    /// As [`Shell::send_preview_cancels`], with the time passed in so a test holds it still.
    fn send_preview_cancels_at(&mut self, now: Instant) {
        let cancels: Vec<u32> = {
            let mut m = self.chat.0.borrow_mut();
            m.retiring.due(now);
            std::mem::take(&mut m.retiring.waiting)
        };
        if cancels.is_empty() {
            return;
        }
        let Some(session) = self.session.as_ref().filter(|session| session.open()) else {
            // The connection that asked is gone, and its work with it: nothing to cancel.
            return;
        };
        let refused: Vec<u32> = cancels
            .into_iter()
            .filter(|request| {
                !self.link.send_control(
                    session,
                    ControlToBrain::CancelLinkPreview { request: *request },
                )
            })
            .collect();
        if refused.is_empty() {
            return;
        }
        // Try again once the link has had a moment to drain, with one deadline waiting at most.
        let at = self.chat.0.borrow_mut().retiring.retry(refused, now);
        if let Some(at) = at {
            self.owed.push(Owed::Next(Next::Wake(at)));
        }
    }
}

/// Whether a preview may be asked for `url`: the web schemes the brain also checks. Everything
/// else, such as `mailto:` or an in-document anchor, has no page to preview.
pub(crate) fn previewable(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::shell::chat::{Chat, Input};
    use kumochi_protocol::message::RunId;

    fn reading(epoch: u64) -> Reading {
        (epoch, ThreadId(1))
    }

    fn key() -> RowKey {
        RowKey::Answer(RunId(1))
    }

    const URL: &str = "https://example.com/page";

    #[test]
    fn a_preview_is_requested_once_and_its_answer_settles_it() {
        let mut previews = Previews::default();
        assert_eq!(previews.sync(Some(reading(1))), Vec::<u32>::new());
        let request = previews.request(1, key(), URL).expect("a first request");
        assert_eq!(previews.request(1, key(), URL), None);
        assert_eq!(
            previews.of(Some(reading(1)), key()),
            vec![(URL.to_owned(), PreviewShown::Loading)]
        );
        let text = PreviewText {
            title: Some("Title".into()),
            description: None,
            ..PreviewText::default()
        };
        previews.settle(Some(reading(1)), request, Ok(text.clone()));
        assert_eq!(
            previews.of(Some(reading(1)), key()),
            vec![(URL.to_owned(), PreviewShown::Loaded(text))]
        );
        // A second answer for the same number changes nothing.
        previews.settle(Some(reading(1)), request, Err(PreviewFailure::Failed));
        assert!(matches!(
            previews.of(Some(reading(1)), key())[0].1,
            PreviewShown::Loaded(_)
        ));
    }

    #[test]
    fn a_shared_link_shows_under_every_row_that_asked() {
        let mut previews = Previews::default();
        previews.sync(Some(reading(1)));
        let second = RowKey::Answer(RunId(2));
        let request = previews.request(1, key(), URL).expect("a first request");
        // The second row shares the fetch, and still records that it asked.
        assert_eq!(previews.request(1, second, URL), None);
        previews.settle(Some(reading(1)), request, Ok(PreviewText::default()));
        assert_eq!(previews.of(Some(reading(1)), second).len(), 1);
    }

    #[test]
    fn a_failed_preview_can_be_tried_again() {
        let mut previews = Previews::default();
        previews.sync(Some(reading(1)));
        let request = previews.request(1, key(), URL).expect("a first request");
        previews.settle(Some(reading(1)), request, Err(PreviewFailure::Failed));
        assert_eq!(
            previews.of(Some(reading(1)), key()),
            vec![(URL.to_owned(), PreviewShown::Failed)]
        );
        assert!(previews.request(1, key(), URL).is_some());
    }

    #[test]
    fn a_disconnect_forgets_requests_in_flight() {
        let mut previews = Previews::default();
        previews.sync(Some(reading(1)));
        let request = previews.request(1, key(), URL).expect("a request");
        previews.disconnected();
        // A late answer from the old connection must not settle it.
        previews.settle(Some(reading(1)), request, Ok(PreviewText::default()));
        assert_eq!(previews.of(Some(reading(1)), key()), Vec::new());
        assert!(previews.request(1, key(), URL).is_some());
    }

    #[test]
    fn a_new_reading_retires_the_old_ones_cards_and_requests() {
        let mut previews = Previews::default();
        previews.sync(Some(reading(1)));
        let request = previews.request(1, key(), URL).expect("a request");
        assert_eq!(previews.sync(Some(reading(2))), vec![request]);
        assert_eq!(previews.of(Some(reading(2)), key()), Vec::new());
        // The old history's answer arrives late: it must not resurface under a reused key.
        previews.settle(Some(reading(2)), request, Ok(PreviewText::default()));
        assert_eq!(previews.of(Some(reading(2)), key()), Vec::new());
        // No open reading retires the cards too.
        previews.sync(None);
        assert_eq!(previews.of(None, key()), Vec::new());
    }

    #[test]
    fn leaving_a_visit_cancels_its_requests() {
        let mut previews = Previews::default();
        previews.sync(Some(reading(1)));
        let request = previews.request(7, key(), URL).expect("a request");
        assert_eq!(previews.leave(8), Vec::<u32>::new());
        assert_eq!(previews.leave(7), vec![request]);
        assert_eq!(previews.of(Some(reading(1)), key()), Vec::new());
    }

    #[test]
    fn clearing_the_chat_forgets_its_cards_and_requests() {
        let mut previews = Previews::default();
        previews.sync(Some(reading(1)));
        let request = previews.request(1, key(), URL).expect("a request");
        assert_eq!(previews.clear(), vec![request]);
        assert_eq!(previews.of(Some(reading(1)), key()), Vec::new());
        // The reading stays, so a new click starts a new request.
        assert!(previews.request(1, key(), URL).is_some());
        // A request with no reading yet is not started.
        assert_eq!(Previews::default().request(1, key(), URL), None);
    }

    /// One stored page in the open thread, so a row has a run as a real answer does.
    fn stored_answer(chat: &Chat, run: RunId) {
        use kumochi_protocol::message::{
            DataToBrain, DataToShell, EventId, PageEvent, PageEventKind, PageOf, ThreadKind,
            ThreadRow,
        };

        chat.fixture_update(|threads, runs| {
            runs.settings(ThreadId(1));
            threads.connected();
            threads.show_for(Some(ThreadId(1)));
            for message in threads.requests() {
                let DataToBrain::PageRequest { request, page } = message else {
                    panic!("unexpected request");
                };
                if let PageOf::Threads { .. } = page {
                    threads.receive(
                        DataToShell::ThreadList {
                            request,
                            threads: vec![ThreadRow {
                                id: ThreadId(1),
                                title: String::new(),
                                updated_ms: 0,
                                kind: ThreadKind::Main,
                                choice: None,
                                task: None,
                                last_line: String::new(),
                                app: None,
                            }],
                            next: None,
                        },
                        1,
                    );
                } else {
                    assert_eq!(
                        page,
                        PageOf::Events {
                            thread: ThreadId(1),
                            before: None
                        }
                    );
                    threads.receive(
                        DataToShell::Page {
                            request,
                            thread: ThreadId(1),
                            events: vec![PageEvent {
                                id: EventId(9),
                                created_ms: 0,
                                run: Some(run),
                                kind: PageEventKind::AssistantText,
                                text: "A stored answer.".into(),
                                cut: false,
                                written: false,
                            }],
                            next: None,
                        },
                        1,
                    );
                }
            }
        });
    }

    #[test]
    fn a_full_control_queue_keeps_one_retry_deadline() {
        use kumochi_protocol::message::Incarnation;
        use kumochi_shell_core::link::{LinkEvent, LinkHandle, Session};

        let now = Instant::now();
        let (link, _reads) = LinkHandle::recording();
        let mut shell = Shell::new(link);
        let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        let wakes = |shell: &Shell| {
            shell
                .owed
                .iter()
                .filter(|owed| matches!(owed, Owed::Next(Next::Wake(_))))
                .count()
        };
        let before = wakes(&shell);
        for request in 1..=5 {
            // Each pass retries a cancel the full queue refuses again, at the same instant, so
            // no deadline can fire between passes however slow the runner is.
            shell.chat.0.borrow_mut().retiring.waiting.push(request);
            shell.send_preview_cancels_at(now);
        }
        assert_eq!(wakes(&shell) - before, 1, "one deadline waits at a time");
    }

    #[test]
    fn a_stored_answers_click_shows_its_card_under_the_key_its_row_reads() {
        use kumochi_protocol::message::{EventId, Incarnation};
        use kumochi_shell_core::link::{LinkEvent, LinkHandle, Session};

        let run = RunId(7);
        let (link, _reads) = LinkHandle::recording();
        let mut shell = Shell::new(link);
        let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        stored_answer(&shell.chat, run);
        shell.chat.fixture_input(&Input::Enter);
        let visit = shell.chat.0.borrow().visit.clone().expect("a visit");
        let key = RowKey::Event(EventId(9));
        shell.chat_input(
            visit,
            Input::LoadPreview {
                key,
                url: URL.to_owned(),
            },
        );
        // The click is filed under the run its stored row reads, so the row finds it. A
        // detached pair cannot send, so the request shows as failed; the loaded path is the
        // settle tests'.
        assert_eq!(
            shell.chat.previews(key),
            vec![(URL.to_owned(), PreviewShown::Failed)]
        );
    }

    #[test]
    fn only_web_links_are_previewed() {
        assert!(previewable("https://example.com"));
        assert!(previewable("HTTP://example.com"));
        assert!(!previewable("mailto:someone@example.com"));
        assert!(!previewable("#anchor"));
        assert!(!previewable("file:///etc/passwd"));
    }
}

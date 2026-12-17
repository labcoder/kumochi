//! Link previews the user asked to load: one request per link, answered by the brain on the
//! connection that asked, and shown under the answer the link is in.

use std::collections::HashMap;

use kumochi_protocol::message::{ControlToBrain, ThreadId};
use kumochi_protocol::preview::{PreviewFailure, PreviewText, PreviewUrl};
use kumochi_shell_core::threads::chat::RowKey;

use super::{Model, Visit};
use crate::platform::shell::Shell;

/// What a link's preview shows in its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PreviewShown {
    Loading,
    Loaded(PreviewText),
    Failed,
}

/// The conversation a preview belongs to: the history epoch and the thread read in it.
pub(super) type Reading = (u64, ThreadId);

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
    /// Enters `reading`, retiring every other one: its cards go, and the requests still in
    /// flight for it are returned to be cancelled. No open reading retires nothing.
    pub(super) fn enter(&mut self, reading: Option<Reading>) -> Vec<u32> {
        let Some(reading) = reading else {
            return Vec::new();
        };
        if self
            .reading
            .as_ref()
            .is_some_and(|(current, _)| *current == reading)
        {
            return Vec::new();
        }
        let cancels = self.pending.drain().map(|(request, _)| request).collect();
        self.reading = Some((reading, Shown::default()));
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
    pub(super) fn settle(&mut self, request: u32, result: Result<PreviewText, PreviewFailure>) {
        let Some(asked) = self.pending.remove(&request) else {
            return;
        };
        let Some((_, shown)) = &mut self.reading else {
            return;
        };
        let state = match result {
            Ok(text) => PreviewShown::Loaded(text),
            Err(_) => PreviewShown::Failed,
        };
        shown.shown.insert(asked.url, state);
    }

    /// The request never left: its link may be tried again.
    pub(super) fn unsent(&mut self, request: u32) {
        self.settle(request, Err(PreviewFailure::Failed));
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
    pub(super) fn of(&self, key: RowKey) -> Vec<(String, PreviewShown)> {
        let Some((_, shown)) = &self.reading else {
            return Vec::new();
        };
        let Some(asked) = shown.asked.get(&key) else {
            return Vec::new();
        };
        asked
            .iter()
            .filter_map(|url| Some((url.clone(), shown.shown.get(url)?.clone())))
            .collect()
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
        self.previews.of(self.owner_key(key))
    }

    /// The row previews are filed under: a run's rows share its cards, and an event row takes
    /// its run's.
    fn owner_key(&self, key: RowKey) -> RowKey {
        match key {
            RowKey::Answer(run) | RowKey::AnswerAfter(run, _) => RowKey::Answer(run),
            RowKey::Event(event) => self
                .threads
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
    /// Asks the brain for a preview of `url`, clicked in `key`'s answer.
    pub(super) fn load_preview(&mut self, visit: &Visit, key: RowKey, url: String) {
        if self.chat.0.borrow().visit.as_ref() != Some(visit) {
            return;
        }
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

    /// Stops a preview fetch the brain still runs: the cards it belonged to are gone.
    pub(crate) fn cancel_preview(&self, request: u32) {
        let Some(session) = self.session.as_ref().filter(|session| session.open()) else {
            return;
        };
        self.link
            .send_control(session, ControlToBrain::CancelLinkPreview { request });
    }
}

/// Whether a preview may be asked for `url`: the web schemes the brain also checks. Everything
/// else, such as `mailto:` or an in-document anchor, has no page to preview.
pub(crate) fn previewable(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}

/// A link's host, shown on its card so page text never reads as Kumo's own.
pub(crate) fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(previews.enter(Some(reading(1))), Vec::<u32>::new());
        let request = previews.request(1, key(), URL).expect("a first request");
        assert_eq!(previews.request(1, key(), URL), None);
        assert_eq!(
            previews.of(key()),
            vec![(URL.to_owned(), PreviewShown::Loading)]
        );
        let text = PreviewText {
            title: Some("Title".into()),
            description: None,
        };
        previews.settle(request, Ok(text.clone()));
        assert_eq!(
            previews.of(key()),
            vec![(URL.to_owned(), PreviewShown::Loaded(text))]
        );
        // A second answer for the same number changes nothing.
        previews.settle(request, Err(PreviewFailure::Failed));
        assert!(matches!(previews.of(key())[0].1, PreviewShown::Loaded(_)));
    }

    #[test]
    fn a_shared_link_shows_under_every_row_that_asked() {
        let mut previews = Previews::default();
        previews.enter(Some(reading(1)));
        let second = RowKey::Answer(RunId(2));
        let request = previews.request(1, key(), URL).expect("a first request");
        // The second row shares the fetch, and still records that it asked.
        assert_eq!(previews.request(1, second, URL), None);
        previews.settle(request, Ok(PreviewText::default()));
        assert_eq!(previews.of(second).len(), 1);
    }

    #[test]
    fn a_failed_preview_can_be_tried_again() {
        let mut previews = Previews::default();
        previews.enter(Some(reading(1)));
        let request = previews.request(1, key(), URL).expect("a first request");
        previews.settle(request, Err(PreviewFailure::Failed));
        assert_eq!(
            previews.of(key()),
            vec![(URL.to_owned(), PreviewShown::Failed)]
        );
        assert!(previews.request(1, key(), URL).is_some());
    }

    #[test]
    fn a_disconnect_forgets_requests_in_flight() {
        let mut previews = Previews::default();
        previews.enter(Some(reading(1)));
        let request = previews.request(1, key(), URL).expect("a request");
        previews.disconnected();
        // A late answer from the old connection must not settle it.
        previews.settle(request, Ok(PreviewText::default()));
        assert_eq!(previews.of(key()), Vec::new());
        assert!(previews.request(1, key(), URL).is_some());
    }

    #[test]
    fn a_new_reading_retires_the_old_ones_cards_and_requests() {
        let mut previews = Previews::default();
        previews.enter(Some(reading(1)));
        let request = previews.request(1, key(), URL).expect("a request");
        assert_eq!(previews.enter(Some(reading(2))), vec![request]);
        assert_eq!(previews.of(key()), Vec::new());
        // The old history's answer arrives late: it must not resurface under a reused key.
        previews.settle(request, Ok(PreviewText::default()));
        assert_eq!(previews.of(key()), Vec::new());
        // Nothing open retires nothing.
        assert_eq!(previews.enter(None), Vec::<u32>::new());
    }

    #[test]
    fn leaving_a_visit_cancels_its_requests() {
        let mut previews = Previews::default();
        previews.enter(Some(reading(1)));
        let request = previews.request(7, key(), URL).expect("a request");
        assert_eq!(previews.leave(8), Vec::<u32>::new());
        assert_eq!(previews.leave(7), vec![request]);
        assert_eq!(previews.of(key()), Vec::new());
    }

    #[test]
    fn clearing_the_chat_forgets_its_cards_and_requests() {
        let mut previews = Previews::default();
        previews.enter(Some(reading(1)));
        let request = previews.request(1, key(), URL).expect("a request");
        assert_eq!(previews.clear(), vec![request]);
        assert_eq!(previews.of(key()), Vec::new());
        // The reading stays, so a new click starts a new request.
        assert!(previews.request(1, key(), URL).is_some());
        // A request with no reading yet is not started.
        assert_eq!(Previews::default().request(1, key(), URL), None);
    }

    #[test]
    fn only_web_links_are_previewed() {
        assert!(previewable("https://example.com"));
        assert!(previewable("HTTP://example.com"));
        assert!(!previewable("mailto:someone@example.com"));
        assert!(!previewable("#anchor"));
        assert!(!previewable("file:///etc/passwd"));
    }

    #[test]
    fn a_links_host_is_shown() {
        assert_eq!(host("https://example.com/a/b?q#f"), "example.com");
        assert_eq!(host("http://example.com:8080"), "example.com:8080");
        assert_eq!(host("https://example.com"), "example.com");
    }
}

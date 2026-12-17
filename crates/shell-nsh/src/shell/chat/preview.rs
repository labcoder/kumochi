//! Link previews the user asked to load: one request per link, answered by the brain on the
//! connection that asked, and shown under the answer the link is in.

use std::collections::HashMap;

use kumochi_protocol::message::ControlToBrain;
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

/// The previews of this app session: what each link shows, and the requests waiting for an
/// answer, by the answer that asked.
#[derive(Default)]
pub(super) struct Previews {
    next: u32,
    pending: HashMap<u32, (RowKey, String)>,
    asked: HashMap<RowKey, Vec<String>>,
    shown: HashMap<String, PreviewShown>,
}

impl Previews {
    /// The request number for loading `url` under `key`, or none while that link is loading or
    /// already loaded.
    pub(super) fn request(&mut self, key: RowKey, url: &str) -> Option<u32> {
        if self
            .shown
            .get(url)
            .is_some_and(|shown| *shown != PreviewShown::Failed)
        {
            return None;
        }
        self.next = self.next.wrapping_add(1).max(1);
        let request = self.next;
        let asked = self.asked.entry(key).or_default();
        if !asked.iter().any(|asked| asked == url) {
            asked.push(url.to_owned());
        }
        self.pending.insert(request, (key, url.to_owned()));
        self.shown.insert(url.to_owned(), PreviewShown::Loading);
        Some(request)
    }

    /// The brain answered `request`.
    pub(super) fn settle(&mut self, request: u32, result: Result<PreviewText, PreviewFailure>) {
        let Some((_, url)) = self.pending.remove(&request) else {
            return;
        };
        let shown = match result {
            Ok(text) => PreviewShown::Loaded(text),
            Err(_) => PreviewShown::Failed,
        };
        self.shown.insert(url, shown);
    }

    /// The request never left: its link may be tried again.
    pub(super) fn unsent(&mut self, request: u32) {
        let Some((_, url)) = self.pending.remove(&request) else {
            return;
        };
        self.shown.insert(url, PreviewShown::Failed);
    }

    /// Forgets every request in flight: a new connection answers only its own, and a later
    /// answer with the same number must not settle this one.
    pub(super) fn disconnected(&mut self) {
        for (_, (_, url)) in self.pending.drain() {
            self.shown.remove(&url);
        }
    }

    /// What `key`'s answer shows, by URL.
    pub(super) fn of(&self, key: RowKey) -> Vec<(String, PreviewShown)> {
        let Some(asked) = self.asked.get(&key) else {
            return Vec::new();
        };
        asked
            .iter()
            .filter_map(|url| {
                let shown = self.shown.get(url)?;
                Some((url.clone(), shown.clone()))
            })
            .collect()
    }
}

impl Model {
    /// The previews `key`'s answer shows, by URL. A stored answer's row takes over from the
    /// live one under a new key, so its run's requests follow it.
    pub(super) fn preview_of(&self, key: RowKey) -> Vec<(String, PreviewShown)> {
        if let RowKey::Event(event) = key
            && let Some(run) = self
                .threads
                .events
                .iter()
                .find(|stored| stored.id == event)
                .and_then(|stored| stored.run)
        {
            let live = self.previews.of(RowKey::Answer(run));
            if !live.is_empty() {
                return live;
            }
        }
        self.previews.of(key)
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
            let Some(request) = m.previews.request(key, url.as_str()) else {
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
    use kumochi_protocol::message::RunId;

    fn key() -> RowKey {
        RowKey::Answer(RunId(1))
    }

    #[test]
    fn a_preview_is_requested_once_and_its_answer_settles_it() {
        let mut previews = Previews::default();
        let url = "https://example.com/page";
        let request = previews.request(key(), url).expect("a first request");
        assert_eq!(previews.request(key(), url), None);
        assert_eq!(
            previews.of(key()),
            vec![(url.to_owned(), PreviewShown::Loading)]
        );
        let text = PreviewText {
            title: Some("Title".into()),
            description: None,
        };
        previews.settle(request, Ok(text.clone()));
        assert_eq!(
            previews.of(key()),
            vec![(url.to_owned(), PreviewShown::Loaded(text))]
        );
        // A second answer for the same number changes nothing.
        previews.settle(request, Err(PreviewFailure::Failed));
        assert!(matches!(previews.of(key())[0].1, PreviewShown::Loaded(_)));
    }

    #[test]
    fn a_failed_preview_can_be_tried_again() {
        let mut previews = Previews::default();
        let url = "https://example.com/page";
        let request = previews.request(key(), url).expect("a first request");
        previews.settle(request, Err(PreviewFailure::TooLarge));
        assert_eq!(
            previews.of(key()),
            vec![(url.to_owned(), PreviewShown::Failed)]
        );
        assert!(previews.request(key(), url).is_some());
    }

    #[test]
    fn a_disconnect_forgets_requests_in_flight() {
        let mut previews = Previews::default();
        let url = "https://example.com/page";
        let request = previews.request(key(), url).expect("a request");
        previews.disconnected();
        // A late answer from the old connection must not settle it.
        previews.settle(request, Ok(PreviewText::default()));
        assert_eq!(previews.of(key()), Vec::new());
        assert!(previews.request(key(), url).is_some());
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

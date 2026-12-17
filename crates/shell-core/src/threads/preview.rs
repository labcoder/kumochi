//! A stored drawing asked for again from history: the one ask outstanding across both history
//! views, its parts assembled into the scene's log, and what its row shows meanwhile. Its right
//! to be shown ends with the view that asked, its thread, or the connection.

use std::fmt;

use kumochi_protocol::message::{SceneId, ScenePreviewPart, ThreadId};
use kumochi_scene::deferred::Deferred;

use super::View;
use crate::presenter::snapshot::{Source, Stored};

/// A drawing a history row names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawingKey {
    pub thread: ThreadId,
    pub scene: SceneId,
}

/// What a row's drawing shows while it is the one asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preview {
    /// Its parts are still arriving.
    Asking,
    /// Its whole log arrived, for the drawing owner to show.
    Ready,
    /// The brain refused it, its stream broke a rule, or it couldn't be shown here.
    Unavailable,
}

/// A whole stored log, handed to the drawing owner once.
pub struct StoredDrawing {
    pub key: DrawingKey,
    pub request: u32,
    pub(crate) source: Deferred<Source>,
}

impl fmt::Debug for StoredDrawing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredDrawing")
            .field("key", &self.key)
            .field("request", &self.request)
            .field("entries", &self.source.log.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
enum State {
    Asking(Stored),
    /// The log until the drawing owner takes it.
    Ready(Option<Deferred<Source>>),
    Unavailable,
}

#[derive(Debug)]
struct Ask {
    /// None until the history's pump sends it.
    request: Option<u32>,
    key: DrawingKey,
    view: View,
    state: State,
}

/// The newest ask. An older one keeps only its read slot until its terminal part lands.
#[derive(Debug, Default)]
pub(super) struct Previews {
    ask: Option<Ask>,
}

impl Previews {
    /// Asks for `key` from `view`'s history; its pump sends the request.
    pub(super) fn ask(&mut self, key: DrawingKey, view: View) {
        self.ask = Some(Ask {
            request: None,
            key,
            view,
            state: State::Asking(Stored::new(key.scene)),
        });
    }

    /// The ask `view`'s pump owes the brain.
    pub(super) fn unsent(&self, view: View) -> Option<DrawingKey> {
        self.ask
            .as_ref()
            .filter(|ask| ask.view == view && ask.request.is_none())
            .map(|ask| ask.key)
    }

    pub(super) fn sent(&mut self, request: u32) {
        if let Some(ask) = self.ask.as_mut() {
            ask.request = Some(request);
        }
    }

    /// The thread `view`'s ask is for.
    pub(super) fn asked_in(&self, view: View) -> Option<ThreadId> {
        self.ask
            .as_ref()
            .filter(|ask| ask.view == view)
            .map(|ask| ask.key.thread)
    }

    /// Whether `key` is asked for now: a second press doesn't ask again.
    pub(super) fn asks(&self, key: DrawingKey) -> bool {
        self.ask
            .as_ref()
            .is_some_and(|ask| ask.key == key && !matches!(ask.state, State::Unavailable))
    }

    /// One part of `request`, of `bytes` with its header. Whether it ends the request, which
    /// frees its read slot whichever ask it belongs to.
    pub(super) fn part(
        &mut self,
        request: u32,
        thread: ThreadId,
        part: &ScenePreviewPart,
        bytes: u32,
    ) -> bool {
        let terminal = match part {
            ScenePreviewPart::Chunk(chunk) => chunk.chunk.last,
            ScenePreviewPart::Refused => true,
        };
        let Some(ask) = self.ask.as_mut().filter(|ask| ask.request == Some(request)) else {
            return terminal;
        };
        let State::Asking(stored) = &mut ask.state else {
            return terminal;
        };
        ask.state = match part {
            ScenePreviewPart::Chunk(chunk) if thread == ask.key.thread => {
                match stored.chunk(chunk, bytes) {
                    Ok(None) => return terminal,
                    Ok(Some(source)) => State::Ready(Some(source)),
                    Err(_) => State::Unavailable,
                }
            }
            ScenePreviewPart::Chunk(_) | ScenePreviewPart::Refused => State::Unavailable,
        };
        terminal
    }

    pub(super) fn take(&mut self) -> Option<StoredDrawing> {
        let ask = self.ask.as_mut()?;
        let State::Ready(source) = &mut ask.state else {
            return None;
        };
        Some(StoredDrawing {
            key: ask.key,
            request: ask.request?,
            source: source.take()?,
        })
    }

    /// The request whose drawing may be shown now.
    pub(super) fn wanted(&self) -> Option<u32> {
        self.ask
            .as_ref()
            .filter(|ask| matches!(ask.state, State::Ready(_)))
            .and_then(|ask| ask.request)
    }

    pub(super) fn shown(&self, key: DrawingKey) -> Option<Preview> {
        let ask = self.ask.as_ref().filter(|ask| ask.key == key)?;
        Some(match ask.state {
            State::Asking(_) => Preview::Asking,
            State::Ready(_) => Preview::Ready,
            State::Unavailable => Preview::Unavailable,
        })
    }

    /// The drawing owner couldn't show `request`.
    pub(super) fn failed(&mut self, request: u32) {
        if let Some(ask) = self.ask.as_mut().filter(|ask| ask.request == Some(request)) {
            ask.state = State::Unavailable;
        }
    }

    pub(super) fn revoke(&mut self) {
        self.ask = None;
    }

    pub(super) fn revoke_view(&mut self, view: View) {
        if self.ask.as_ref().is_some_and(|ask| ask.view == view) {
            self.ask = None;
        }
    }

    pub(super) fn revoke_thread(&mut self, thread: ThreadId) {
        if self
            .ask
            .as_ref()
            .is_some_and(|ask| ask.key.thread == thread)
        {
            self.ask = None;
        }
    }
}

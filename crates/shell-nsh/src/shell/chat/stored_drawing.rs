//! A stored drawing shown again from history, owned by the conversation visit that asked. The
//! press, the request, its parts and the still all answer to that one owner, and the first of its
//! ends takes the drawing down: leaving the visit, another history or thread, a Clear, delete or
//! erase once asked for, the connection's end, Hide or Esc.

use kumochi_protocol::message::{SceneId, ThreadId};

use kumochi_shell_core::link::Session;

use super::super::{Scenes, Shell};
use super::{Model, Visit};

impl Model {
    /// The asked drawing's thread, while `visit` still shows the history that asked and no Clear
    /// or delete of that thread is under way.
    fn drawing_owner(&self, visit: &Visit) -> Option<ThreadId> {
        let thread = self.member().0.asked_drawing()?;
        (self.visit.as_ref() == Some(visit) && !self.drawing_fenced(thread)).then_some(thread)
    }

    fn drawing_fenced(&self, thread: ThreadId) -> bool {
        self.runs.deleting().contains(&thread)
            || self.runs.unconfirmed_main_chat_clear() == Some(thread)
    }

    fn drawing_moved(&mut self) {
        self.version = self.version.wrapping_add(1);
        self.project = true;
        self.changed = true;
    }
}

impl Shell {
    /// A drawing may be asked for or shown at `visit`: its pair is open, its host admits it,
    /// which no erase under way does, and a drawing owner is in place. The pair closes before
    /// its end reaches the pump, so a replay answered between is never shown.
    fn drawing_admitted(&self, visit: &Visit) -> bool {
        self.session.as_ref().is_some_and(Session::open)
            && self.admits_chat(visit.host())
            && matches!(self.scenes, Scenes::Drawn(_))
    }

    /// A work row's Show drawing: the conversation's history asks for the stored drawing, which
    /// its pump sends.
    pub(super) fn show_drawing(&mut self, visit: &Visit, scene: SceneId) {
        if !self.drawing_admitted(visit) {
            return;
        }
        let mut m = self.chat.0.borrow_mut();
        let open = m.member().0.open;
        if m.visit.as_ref() != Some(visit) || open.is_none_or(|thread| m.drawing_fenced(thread)) {
            return;
        }
        if m.conversation().ask_drawing(scene) {
            m.drawing = Some(visit.clone());
            m.requests = true;
            m.drawing_moved();
        }
    }

    /// A row's Cancel or Hide for its ask at `visit`, or Esc naming none: the asked drawing
    /// goes, and the host with it. A row's press for an ask since replaced takes nothing.
    pub(in crate::platform::shell) fn hide_drawing(&mut self, row: Option<(&Visit, u32)>) {
        {
            let mut m = self.chat.0.borrow_mut();
            if let Some((visit, ask)) = row
                && (m.drawing.as_ref() != Some(visit) || m.threads.drawing_ask() != Some(ask))
            {
                return;
            }
            m.drawing = None;
            m.threads.dismiss_drawing();
            m.drawing_moved();
        }
        self.follow_preview();
    }

    /// A stored drawing is still coming or shown, so Esc takes it and nothing else. One left
    /// unavailable only offers a retry and takes no press.
    pub(in crate::platform::shell) fn preview_up(&self) -> bool {
        let shown = match &self.scenes {
            Scenes::Drawn(drawings) => drawings.presenter().preview().is_some(),
            Scenes::Refused(_) => false,
        };
        let m = self.chat.0.borrow();
        shown || (m.drawing.is_some() && m.threads.drawing_ask().is_some())
    }

    /// Keeps the drawing owner to the drawing its owner still may show: revokes the ask once its
    /// visit can't, hands the whole log over once, takes down a shown drawing no longer wanted,
    /// and marks the ask unavailable when it was refused or stopped showing. Whether what the
    /// presenter holds changed.
    pub(in crate::platform::shell) fn follow_preview(&mut self) -> bool {
        let asker = self.chat.0.borrow().drawing.clone();
        let admitted = asker
            .as_ref()
            .is_some_and(|visit| self.drawing_admitted(visit));
        let (stored, wanted) = {
            let mut m = self.chat.0.borrow_mut();
            let allowed = admitted
                && asker
                    .as_ref()
                    .and_then(|visit| m.drawing_owner(visit))
                    .is_some();
            if !allowed && m.drawing.take().is_some() {
                m.threads.dismiss_drawing();
                m.drawing_moved();
            }
            (m.threads.take_drawing(), m.threads.wanted_drawing())
        };
        let Some(changed) = self.drive(|driver| {
            let before = (driver.preview(), driver.preview_shown());
            let refused = stored.is_some_and(|stored| driver.show_preview(stored).is_err());
            if driver.preview().is_some() && driver.preview() != wanted {
                driver.end_preview();
            }
            let failed = refused || (wanted.is_some() && driver.preview() != wanted);
            (failed, before != (driver.preview(), driver.preview_shown()))
        }) else {
            return false;
        };
        let (failed, changed) = changed;
        if failed && let Some(request) = wanted {
            let mut m = self.chat.0.borrow_mut();
            m.threads.drawing_failed(request);
            m.drawing_moved();
        }
        changed
    }
}

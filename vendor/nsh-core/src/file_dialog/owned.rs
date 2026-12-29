use std::{
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use super::{OpenDialog, OpenDialogKind};
use crate::{EventPayload, NodeId};

/// One engine's opt-in route back to its root, never the surface's current engine.
pub type PickBackend = Arc<dyn Fn(EventPayload) + Send + Sync>;

type Reply = Result<Option<Vec<PathBuf>>, String>;
type Close = Box<dyn FnOnce() + Send>;

enum Phase {
    Queued,
    Running(Option<Close>),
    Lost,
    Retired,
}

struct State {
    phase: Phase,
    revoked: bool,
    wake: Option<(PickBackend, u32)>,
    reply: Option<Result<Option<Vec<PathBuf>>, &'static str>>,
}

/// Revokes the choice, independently of whether the presentation has retired.
#[derive(Clone)]
pub struct PickControl(Arc<Mutex<State>>);

impl fmt::Debug for PickControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PickControl")
    }
}

impl PartialEq for PickControl {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PickControl {}

impl PickControl {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(State {
            phase: Phase::Queued,
            revoked: false,
            wake: None,
            reply: None,
        })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether use of this choice has been revoked.
    pub fn revoked(&self) -> bool {
        self.state().revoked
    }

    /// No native work can start or remains. A result may still await consumption.
    pub fn retired(&self) -> bool {
        matches!(self.state().phase, Phase::Retired)
    }

    /// Forbid a later start or request closure, and discard any unclaimed selection.
    pub fn cancel(&self) {
        self.revoke().run();
    }

    /// Revoke at once; the returned step requests closure and wakes outside every lock.
    pub(crate) fn revoke(&self) -> Revoked {
        let mut state = self.state();
        if state.revoked {
            return Revoked(None, None);
        }
        state.revoked = true;
        match &mut state.phase {
            Phase::Queued => {
                state.phase = Phase::Retired;
                state.reply = Some(Ok(None));
                Revoked(None, state.wake.take())
            }
            Phase::Running(close) => Revoked(close.take(), None),
            Phase::Retired | Phase::Lost => {
                if matches!(state.reply, Some(Ok(Some(_)))) {
                    state.reply = Some(Ok(None));
                }
                Revoked(None, None)
            }
        }
    }

    pub(crate) fn refuse(&self, message: &'static str) {
        let mut state = self.state();
        if !matches!(state.phase, Phase::Queued) {
            return;
        }
        state.phase = Phase::Retired;
        state.reply = Some(Err(message));
        let wake = state.wake.take();
        drop(state);
        notify(wake);
    }

    pub(crate) fn ready(&self) -> bool {
        self.state().reply.is_some()
    }

    pub(crate) fn take(&self) -> Reply {
        let reply = self
            .state()
            .reply
            .take()
            .expect("one terminal wake per choice");
        reply.map_err(str::to_owned)
    }
}

/// The callbacks a revocation still owes. Dropped unrun, as when an earlier close panics,
/// it still wakes its waiter but requests no closure.
#[must_use]
pub(crate) struct Revoked(Option<Close>, Option<(PickBackend, u32)>);

impl Revoked {
    pub(crate) fn run(mut self) {
        if let Some(close) = self.0.take() {
            close();
        }
    }
}

impl Drop for Revoked {
    fn drop(&mut self) {
        notify(self.1.take());
    }
}

fn notify(wake: Option<(PickBackend, u32)>) {
    if let Some((post, id)) = wake {
        post(EventPayload::file_answer(id, Vec::new()));
    }
}

struct Queued {
    owner: NodeId,
    dialog: OpenDialog,
    control: PickControl,
}

impl Drop for Queued {
    fn drop(&mut self) {
        self.control.refuse("file request was not started");
    }
}

/// All copies of a command share one start right.
#[derive(Clone)]
pub struct PickTicket(Arc<Queued>);

impl fmt::Debug for PickTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PickTicket")
    }
}

impl PartialEq for PickTicket {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PickTicket {}

impl PickTicket {
    /// Whatever `dialog` asks for, files alone.
    pub(crate) fn new(owner: NodeId, dialog: OpenDialog, control: PickControl) -> Self {
        let dialog = OpenDialog {
            kind: OpenDialogKind::Files,
            ..dialog
        };
        Self(Arc::new(Queued {
            owner,
            dialog,
            control,
        }))
    }

    /// The root of the originating window, not the focused window.
    pub fn owner(&self) -> NodeId {
        self.0.owner
    }

    /// The dialog to show: its title, its file types and whether it takes several.
    pub fn dialog(&self) -> &OpenDialog {
        &self.0.dialog
    }

    /// The identity to retain for delayed cancellation and cleanup.
    pub fn control(&self) -> PickControl {
        self.0.control.clone()
    }

    pub(crate) fn bind(&self, backend: PickBackend, id: u32) -> bool {
        let mut state = self.0.control.state();
        if !matches!(state.phase, Phase::Queued) || state.wake.is_some() {
            return false;
        }
        state.wake = Some((backend, id));
        true
    }

    /// Register a targeted close before starting work. Neither callback may block.
    pub fn start(
        &self,
        backend: &PickBackend,
        close: impl FnOnce() + Send + 'static,
    ) -> Option<RunningPick> {
        let mut state = self.0.control.state();
        if !matches!(state.phase, Phase::Queued) || !Arc::ptr_eq(&state.wake.as_ref()?.0, backend) {
            return None;
        }
        state.phase = Phase::Running(Some(Box::new(close)));
        Some(RunningPick(Some(self.control())))
    }
}

/// The unique cleanup acknowledgement. Losing it never certifies retirement.
pub struct RunningPick(Option<PickControl>);

impl RunningPick {
    /// Call only after native cleanup. Dismissal is `Ok(None)`, not a failed conversion.
    pub fn finish(mut self, result: Reply) {
        let result = match result {
            Ok(Some(paths)) if paths.is_empty() || !paths.iter().all(|p| p.is_absolute()) => {
                Err("invalid file selection")
            }
            other => other.map_err(|_| "file selection failed"),
        };
        let control = self.0.take().expect("one completion right");
        let mut state = control.state();
        state.reply = Some(if state.revoked {
            drop(result);
            Ok(None)
        } else {
            result
        });
        let wake = state.wake.take();
        let running = std::mem::replace(&mut state.phase, Phase::Retired);
        drop(state);
        drop(running);
        notify(wake);
    }
}

impl Drop for RunningPick {
    fn drop(&mut self) {
        let Some(control) = self.0.take() else { return };
        let mut state = control.state();
        state.revoked = true;
        state.reply = Some(Err("file request lost its completion"));
        let wake = state.wake.take();
        let running = std::mem::replace(&mut state.phase, Phase::Lost);
        drop(state);
        if let Phase::Running(Some(close)) = running {
            close();
        }
        notify(wake);
    }
}

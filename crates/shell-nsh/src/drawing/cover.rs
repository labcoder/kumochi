//! The host's drawing slot under the capture lease: the port the host machine drives the painter
//! through, which queues what the slot must hear, and the covers the painter has out.

use std::time::Instant;

use kumochi_protocol::geometry::WindowRef;
use kumochi_protocol::message::LeaseGeneration;
use kumochi_render::{HostId, Open, Painter, RequestId};
use kumochi_shell_core::presence::drawing_host::machine::{HostPort, Lease};

use super::Drawings;
use crate::platform::capture::{Ask, Op, Reply};

/// The one exclude and the one restore the renderer may have out, with the ask each answers, so a
/// stale receipt never answers its replacement.
#[derive(Default)]
pub(super) struct Covers {
    pub(super) exclude: Option<(RequestId, Ask)>,
    pub(super) restore: Option<(RequestId, Ask)>,
}

/// What the host did that its drawing slot under the capture lease must hear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bound {
    /// The host was opened under the lease, which its open covered it under.
    Bind(HostId, LeaseGeneration),
    /// The host's open under the lease failed.
    Revoke(LeaseGeneration),
    /// The host is proved gone.
    Gone(HostId),
    /// A cover's receipt.
    Answered(Ask, Reply<HostId>),
}

impl Drawings {
    /// What the drawing slot owes the capture owner since it last took it.
    pub(crate) fn take_bound(&mut self) -> std::vec::Drain<'_, Bound> {
        self.bound.drain(..)
    }

    /// The capture lease changed: whether the host's paints count is decided again.
    pub(crate) fn set_lease(&mut self, lease: Option<Lease>, now: Instant) {
        if std::mem::replace(&mut self.lease, lease) == lease {
            return;
        }
        let terms = self.terms(now);
        let frames = self.presenter.frames();
        let port = &mut HostDriver(&mut self.painter, &mut self.bound);
        self.host.lease(port, &frames, terms);
    }

    /// The host a snapshot of the drawing slot answers for: the one not yet proved gone.
    pub(crate) fn unproved(&self) -> Option<HostId> {
        self.painter.unproved()
    }

    /// Sends `ask`'s exclude or restore of `host` under `lease`; false when the renderer refuses
    /// it, with one of its kind still out or for a host not unproved.
    // shortcut: an earlier lease's exclude still out fails this one's at once, closed but transient;
    // queue the ask behind it if holds start failing on it.
    pub(crate) fn cover(&mut self, ask: Ask, host: HostId, lease: LeaseGeneration) -> bool {
        let (sent, out) = match ask.op {
            Op::Exclude => (self.painter.exclude(host, lease), &mut self.covers.exclude),
            Op::Restore => (self.painter.restore(host, lease), &mut self.covers.restore),
            Op::Snapshot => return false,
        };
        sent.map(|request| *out = Some((request, ask))).is_some()
    }

    /// Puts back the cover `host`'s open took under `lease`, when no lease is left to ask for it.
    // shortcut: its receipt isn't awaited, so a restore that can't go or doesn't read back leaves
    // the cover until the host retires; hold it as the lease's debt if holds lose pictures to it.
    pub(crate) fn uncover(&mut self, host: HostId, lease: LeaseGeneration) {
        if self.painter.restore(host, lease).is_none() {
            tracing::warn!("a drawing's cover under an ended lease wasn't put back");
        }
    }
}

/// The cover `out` is answered by `request`'s receipt, and only by it.
pub(super) fn answer(
    out: &mut Option<(RequestId, Ask)>,
    request: RequestId,
    reply: Reply<HostId>,
    bound: &mut Vec<Bound>,
) {
    if let Some((_, ask)) = out.take_if(|(sent, _)| *sent == request) {
        bound.push(Bound::Answered(ask, reply));
    }
}

/// The host machine's port onto the renderer's painter.
pub(super) struct HostDriver<'a>(pub(super) &'a mut Painter, pub(super) &'a mut Vec<Bound>);

impl HostPort for HostDriver<'_> {
    type Host = HostId;

    fn open(
        &mut self,
        now: Instant,
        behind: Option<WindowRef>,
        lease: Option<LeaseGeneration>,
    ) -> Option<HostId> {
        self.0
            .open_with(now, Open { behind, lease })
            .map(|(host, _)| host)
    }

    fn retire(&mut self, now: Instant, host: HostId) -> bool {
        self.0.retire(host, now).is_some()
    }

    fn shown(&mut self, host: HostId) {
        self.0.shown(host);
    }

    fn hidden(&mut self, host: HostId) {
        self.0.hidden(host);
    }

    fn bind(&mut self, host: HostId, lease: LeaseGeneration) {
        self.1.push(Bound::Bind(host, lease));
    }

    fn revoke(&mut self, lease: LeaseGeneration) {
        self.1.push(Bound::Revoke(lease));
    }

    fn gone(&mut self, _now: Instant, host: HostId) {
        self.1.push(Bound::Gone(host));
    }
}

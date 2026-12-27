use super::*;
use crate::connections::{Action, ActionKind, Surface};
use crate::link::LinkEvent;
use crate::strings::Text;
use kumochi_protocol::message::{
    ClaudeCodeView, ConnectionsView, ControlToShell, Incarnation, KeyRecoveryRead,
    KeyRemovalFailure, KeyView,
};

const DUMMY: &[u8] = b"sk-ant-api123456";

impl Lent {
    pub(crate) fn prepared() -> Self {
        let mut row = Row::new();
        row.begin();
        let Phase::Preparing(frame) = row.model.entry.check.unwrap().phase else {
            panic!("one prepared frame")
        };
        frame
    }
}

struct Row {
    model: Connections,
    link: LinkHandle,
    session: Session,
    controls: async_channel::Receiver<ControlToBrain>,
    host: Arc<()>,
    now: Instant,
}

impl Row {
    fn new() -> Self {
        let mut link = LinkHandle::detached();
        let controls = link.record_controls();
        let mut row = Self {
            model: Connections::default(),
            session: Session::detached(1, Incarnation(7)),
            link,
            controls,
            host: Arc::new(()),
            now: Instant::now(),
        };
        row.model.set_session(Some(1));
        row.model.open(Surface::Settings, |_| false);
        row.model.entry.enabled = true;
        row.model.entry.admitted = Some(1);
        row.snapshot(Some(4));
        row
    }

    fn event(&mut self, event: &LinkEvent) {
        let send = |m| self.link.send_control(&self.session, m);
        assert!(self.model.receive(event, self.now, send).is_none());
    }

    fn snapshot(&mut self, revision: Option<u64>) {
        let view = if revision.is_some() {
            KeyView::Ready
        } else {
            KeyView::Missing
        };
        self.key_view(view, revision);
    }

    fn key_view(&mut self, anthropic: KeyView, revision: Option<u64>) {
        self.event(&LinkEvent::Connections {
            generation: self.session.generation(),
            view: ConnectionsView {
                anthropic,
                anthropic_revision: revision,
                claude_code: ClaudeCodeView::NotFound,
            },
        });
    }

    fn reply(&mut self, reply: ControlToShell) {
        self.event(&LinkEvent::KeyStage {
            generation: self.session.generation(),
            reply,
        });
    }

    fn outcome(&mut self, outcome: Outcome) {
        self.reply(ControlToShell::AnthropicKeyCheck {
            request: 1,
            outcome,
        });
    }

    fn lend(&mut self) -> Option<(Ticket, Lent)> {
        self.model.lend_key(
            &self.link,
            &self.session,
            Arc::downgrade(&self.host),
            self.now,
        )
    }

    fn take(&mut self) -> (Ticket, Taken) {
        let (ticket, mut frame) = self.lend().unwrap();
        assert_eq!(frame.as_mut().len(), 2048);
        frame.as_mut()[..DUMMY.len()].copy_from_slice(DUMMY);
        assert!(ticket.live() && self.lend().is_none());
        (ticket, Taken::Draft(frame, DUMMY.len()))
    }

    fn sent(&self) -> Op {
        let ControlToBrain::Connection(op) = self.controls.try_recv().unwrap() else {
            panic!("not a connection")
        };
        op
    }

    fn begin(&mut self) -> Ticket {
        let (ticket, draft) = self.take();
        self.model.key_returned(&ticket, draft, self.now);
        assert_eq!(
            self.sent(),
            Op::BeginAnthropicKeyCheck {
                request: 1,
                target: Some(4)
            }
        );
        ticket
    }

    fn checking(&mut self) -> Ticket {
        let ticket = self.begin();
        self.outcome(Outcome::ReadyToSubmit);
        assert_eq!(self.sent(), Op::SubmitAnthropicKey { request: 1 });
        ticket
    }

    fn commit(&mut self) -> Ticket {
        let ticket = self.checking();
        self.outcome(Outcome::Checked);
        assert_eq!(self.sent(), Op::CommitAnthropicKey { request: 1 });
        ticket
    }

    fn action(&self, kind: ActionKind) -> Action {
        self.model
            .rows(self.now)
            .into_iter()
            .find(|r| r.provider == Provider::ClaudeKey)
            .unwrap()
            .actions
            .into_iter()
            .find(|a| a.kind() == kind)
            .unwrap()
    }

    fn remove(&mut self) -> u64 {
        let action = self.action(ActionKind::Disconnect);
        assert!(
            self.model
                .disconnect_confirmed(&action, |m| self.link.send_control(&self.session, m))
        );
        let Op::RemoveAnthropicKey {
            request,
            revision: 4,
        } = self.sent()
        else {
            panic!("wrong revision")
        };
        request
    }
}

#[test]
fn neither_switch_nor_pair_admission_alone_authorizes_a_take() {
    let mut row = Row::new();
    row.model.entry.enabled = false;
    assert!(row.lend().is_none());
    row.model.entry.enabled = true;
    row.model.entry.admitted = None;
    assert!(row.lend().is_none());
    assert!(row.controls.is_empty());
}

#[test]
fn take_loss_and_local_refusals_retire_without_a_begin() {
    for (result, reason) in [
        (Taken::Lost, Outcome::Unverified),
        (
            Taken::TooLong(Lent::prepared()),
            Outcome::Rejected(KeyRejection::Format),
        ),
        (Taken::Refused(Lent::prepared()), Outcome::Unverified),
    ] {
        let mut row = Row::new();
        let (ticket, _discard) = row.take();
        row.model.key_returned(&ticket, result, row.now);
        assert_eq!(row.model.key_entry().outcome, Some((1, reason)));
        assert!(!ticket.live() && row.controls.is_empty());
    }
    let mut row = Row::new();
    let (ticket, frame) = row.lend().unwrap();
    row.model
        .key_returned(&ticket, Taken::Draft(frame, 12), row.now);
    assert_eq!(
        row.model.key_entry().outcome,
        Some((1, Outcome::Rejected(KeyRejection::Format)))
    );
    assert!(!ticket.live() && row.controls.is_empty());
}

#[test]
fn a_take_returning_at_expiry_and_a_lost_pair_before_commit_report_once() {
    let mut row = Row::new();
    let (ticket, draft) = row.take();
    row.model.key_returned(&ticket, draft, row.now + TIMEOUT);
    assert_eq!(
        row.model.key_entry().outcome,
        Some((1, Outcome::Unverified))
    );
    assert!(!ticket.live() && row.controls.is_empty());
    assert!(!row.model.expire_key(row.now + TIMEOUT));

    let mut row = Row::new();
    let ticket = row.checking();
    row.model.set_session(None);
    assert!(!ticket.live() && row.controls.is_empty());
    assert_eq!(
        row.model.key_entry().outcome,
        Some((1, Outcome::Unverified))
    );
}

#[test]
fn leaving_while_the_native_take_is_out_revokes_the_loan() {
    for leave in ["escape", "close", "session", "visit", "target"] {
        let mut row = Row::new();
        let (ticket, draft) = row.take();
        match leave {
            "escape" => row.model.cancel_key(&ticket),
            "close" => row.model.close(),
            "session" => row.model.set_session(None),
            "target" => row.snapshot(Some(6)),
            _ => row.host = Arc::new(()),
        }
        assert!(!ticket.live(), "{leave}");
        row.model.key_returned(&ticket, draft, row.now);
        assert!(row.controls.is_empty());
        assert_eq!(row.model.key_entry().deadline, None);
    }
}

#[test]
fn retirement_cancels_a_sent_begin_and_never_commits_a_late_check() {
    for leave in [
        "escape",
        "close",
        "visit",
        "quit",
        "disconnect",
        "target",
        "time",
        "erase",
    ] {
        let mut row = Row::new();
        let ticket = row.checking();
        match leave {
            "escape" => row.model.cancel_key(&ticket),
            "close" => row.model.close(),
            "visit" => row.host = Arc::new(()),
            "target" => row.snapshot(Some(7)),
            "quit" => assert!(row.link.begin_quit()),
            "erase" => row.link.owe_test_erase(&row.session),
            "disconnect" => {
                let action = row.action(ActionKind::Disconnect);
                assert!(row.model.disconnect_confirmed(&action, |_| true));
            }
            _ => row.now += TIMEOUT,
        }
        row.outcome(Outcome::Checked);
        if leave != "erase" {
            assert_eq!(
                row.sent(),
                Op::CancelAnthropicKeyCheck { request: 1 },
                "{leave}"
            );
        }
        assert!(!ticket.live() && row.controls.is_empty(), "{leave}");
    }
    let mut row = Row::new();
    let ticket = row.begin();
    row.model.cancel_key(&ticket);
    row.outcome(Outcome::ReadyToSubmit);
    assert_eq!(row.sent(), Op::CancelAnthropicKeyCheck { request: 1 });
    assert!(row.controls.is_empty());
}

#[test]
fn only_the_matching_ready_and_checked_advance_and_blur_does_not_retire_the_visit() {
    let mut row = Row::new();
    let ticket = row.begin();
    row.outcome(Outcome::Checked);
    row.outcome(Outcome::Committed(5));
    row.reply(ControlToShell::AnthropicKeyCheck {
        request: 2,
        outcome: Outcome::ReadyToSubmit,
    });
    row.snapshot(Some(4));
    assert!(row.controls.is_empty() && ticket.live());
    row.outcome(Outcome::ReadyToSubmit);
    row.outcome(Outcome::ReadyToSubmit);
    row.outcome(Outcome::Checked);
    row.outcome(Outcome::Checked);
    row.model.cancel_key(&ticket);
    row.model.close();
    assert_eq!(row.sent(), Op::SubmitAnthropicKey { request: 1 });
    assert_eq!(row.sent(), Op::CommitAnthropicKey { request: 1 });
    assert!(row.controls.is_empty());
    row.outcome(Outcome::Committed(5));
    row.snapshot(Some(5));
    assert!(!ticket.live());
}

#[test]
fn a_busy_worker_is_temporary_but_an_unsupported_pair_cannot_retry() {
    for outcome in [
        Outcome::PairUnsupported,
        Outcome::Failed(KeyCheckFailure::Unavailable),
    ] {
        let mut row = Row::new();
        row.begin();
        row.outcome(outcome);
        assert_eq!(row.lend().is_none(), outcome == Outcome::PairUnsupported);
        assert_eq!(row.model.saved_key(), SavedKey::At(4));
    }
}

#[test]
fn losing_the_commit_answer_requires_reconciliation_not_another_commit() {
    for lost in [true, false] {
        let mut row = Row::new();
        row.commit();
        if lost {
            row.model.set_session(None);
            row.session = Session::detached(2, Incarnation(9));
            row.model.set_session(Some(2));
            row.snapshot(Some(5));
        } else {
            assert!(row.model.expire_key(row.now + TIMEOUT));
        }
        assert!(matches!(row.sent(), Op::ReconcileAnthropicKey { .. }));
        row.outcome(Outcome::Checked);
        assert!(row.controls.is_empty() && row.lend().is_none());
    }
}

#[test]
fn an_old_frame_cannot_travel_under_a_fresh_ticket() {
    let mut row = Row::new();
    let (ticket, draft) = row.take();
    let printed = format!("{draft:?}");
    assert!(!printed.contains(std::str::from_utf8(DUMMY).unwrap()));
    assert!(!printed.contains(&format!("{DUMMY:?}")));
    row.model.cancel_key(&ticket);
    assert!(!ticket.live());
    let (new, _new_draft) = row.take();
    row.model.key_returned(&new, draft, row.now);
    assert!(row.controls.is_empty());
}

#[test]
fn no_late_commit_can_cover_a_subsequent_replacement_or_removal() {
    for next in [Some(6), None] {
        for first in [true, false] {
            let mut row = Row::new();
            row.commit();
            if first {
                row.outcome(Outcome::Committed(5));
            }
            row.snapshot(Some(5));
            row.snapshot(next);
            if !first {
                row.outcome(Outcome::Committed(5));
            }
            assert_eq!(row.model.key_entry().outcome, None);
            assert_eq!(
                row.model.saved_key(),
                next.map_or(SavedKey::Missing, SavedKey::At)
            );
            assert!(row.lend().is_some());
        }
    }
}

#[test]
fn a_confirmed_removal_beats_a_receipt_in_either_order_but_never_retargets_consent() {
    for first in [true, false] {
        let mut row = Row::new();
        row.commit();
        let request = row.remove();
        if first {
            row.outcome(Outcome::Committed(5));
        }
        row.reply(ControlToShell::AnthropicKeyRemoved {
            request,
            result: Ok(()),
        });
        if !first {
            row.outcome(Outcome::Committed(5));
        }
        assert_eq!(row.model.saved_key(), SavedKey::Missing);
        assert_eq!(row.model.key_entry().outcome, None);
        assert!(row.lend().is_some());
    }
    let mut row = Row::new();
    row.commit();
    let request = row.remove();
    row.reply(ControlToShell::AnthropicKeyRemoved {
        request,
        result: Err(KeyRemovalFailure::Changed),
    });
    row.snapshot(Some(5));
    row.outcome(Outcome::Committed(5));
    assert_eq!(
        row.model.key_paste().notice(),
        Some(Text::AnthropicRemoveChanged)
    );
    assert!(row.controls.is_empty());
    assert_eq!(row.model.key_entry().deadline, None);
    let action = row.action(ActionKind::Disconnect);
    assert!(
        row.model
            .disconnect_confirmed(&action, |m| row.link.send_control(&row.session, m))
    );
    assert!(matches!(
        row.sent(),
        Op::RemoveAnthropicKey { revision: 5, .. }
    ));
}

#[test]
fn unknown_at_begin_retires_the_draft_and_requests_one_local_read() {
    let mut row = Row::new();
    let ticket = row.begin();
    row.outcome(Outcome::Failed(KeyCheckFailure::Unknown));
    assert_eq!(row.sent(), Op::ReconcileAnthropicKey { request: 2 });
    assert!(!ticket.live() && row.lend().is_none());
    row.outcome(Outcome::ReadyToSubmit);
    assert!(row.controls.is_empty());
    row.reply(ControlToShell::AnthropicKeyReconciled {
        request: 2,
        read: Some(KeyRecoveryRead::Missing),
    });
    assert_eq!(row.model.saved_key(), SavedKey::Missing);
    assert!(row.lend().is_some() && row.controls.is_empty());
}

#[test]
fn present_recovery_uses_the_read_revision_without_a_false_notice_in_either_order() {
    for read_first in [true, false] {
        let mut row = Row::new();
        row.commit();
        row.outcome(Outcome::Failed(KeyCheckFailure::Unknown));
        let Op::ReconcileAnthropicKey { request } = row.sent() else {
            panic!("local read");
        };
        row.key_view(KeyView::Unconfirmed, None);
        let read = || ControlToShell::AnthropicKeyReconciled {
            request,
            read: Some(KeyRecoveryRead::Present {
                revision: 5,
                rejection: None,
            }),
        };
        if read_first {
            row.reply(read());
            assert_eq!(row.model.saved_key(), SavedKey::At(5));
        } else {
            row.key_view(KeyView::Checking, Some(5));
        }
        let key = &row.model.rows(row.now)[Provider::ClaudeKey.index()];
        assert_eq!((key.notice, key.saved), (None, None));
        if read_first {
            row.key_view(KeyView::Unconfirmed, Some(5));
        } else {
            row.reply(read());
        }
        assert_eq!(row.model.saved_key(), SavedKey::At(5));
        assert_eq!(
            row.model.rows(row.now)[Provider::ClaudeKey.index()].notice,
            read_first.then_some(Text::AnthropicUnconfirmed)
        );
        assert!(row.lend().is_some() && row.controls.is_empty());
    }
}

#[test]
fn begin_and_recovery_share_one_rising_request_sequence_on_the_same_connection() {
    let mut row = Row::new();
    row.commit();
    row.outcome(Outcome::Failed(KeyCheckFailure::Unknown));
    let Op::ReconcileAnthropicKey { request: read } = row.sent() else {
        panic!("local read");
    };
    row.reply(ControlToShell::AnthropicKeyReconciled {
        request: read,
        read: Some(KeyRecoveryRead::Missing),
    });
    let (ticket, draft) = row.take();
    row.model.key_returned(&ticket, draft, row.now);
    let Op::BeginAnthropicKeyCheck {
        request: next,
        target: None,
    } = row.sent()
    else {
        panic!("second attempt");
    };
    assert!(
        1 < read && read < next,
        "Begin 1, Reconcile {read}, Begin {next}"
    );
}

#[test]
fn unknown_reads_once_then_only_on_press_or_reconnect_and_never_resubmits() {
    for reconnect in [true, false] {
        let mut row = Row::new();
        row.commit();
        row.outcome(Outcome::Failed(KeyCheckFailure::Unknown));
        let Op::ReconcileAnthropicKey { request } = row.sent() else {
            panic!("local read")
        };
        row.reply(ControlToShell::AnthropicKeyReconciled {
            request,
            read: None,
        });
        assert_eq!(
            row.model.key_paste().status_text(),
            Text::AnthropicSaveUnconfirmed
        );
        assert!(row.lend().is_none());
        row.model.expire_key(row.now + Duration::from_secs(200));
        row.snapshot(Some(4));
        assert!(row.controls.is_empty());
        if reconnect {
            row.model.set_session(None);
            row.session = Session::detached(2, Incarnation(8));
            row.model.set_session(Some(2));
            row.model.entry.admitted = Some(2);
            row.snapshot(Some(4));
        } else {
            let action = row.action(ActionKind::Check);
            assert_eq!(action.label(), Text::AnthropicCheck);
            assert!(
                row.model
                    .check(&action, |m| row.link.send_control(&row.session, m))
            );
        }
        let Op::ReconcileAnthropicKey { request } = row.sent() else {
            panic!("local retry")
        };
        row.reply(ControlToShell::AnthropicKeyReconciled {
            request,
            read: Some(KeyRecoveryRead::Missing),
        });
        assert_eq!(row.model.saved_key(), SavedKey::Missing);
        assert!(row.lend().is_some());
        assert!(row.controls.is_empty());
    }
}

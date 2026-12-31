use super::*;
use crate::connections::{Action, ActionKind, Surface};
use crate::link::LinkEvent;
use crate::platform::key_sealer::SealError;
use crate::strings::Text;
use kumochi_protocol::message::{
    ClaudeCodeView, ConnectionsView, ControlToShell, Incarnation, KeyRecoveryRead, KeyView,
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
        row.model.admit_key_entry_for_test();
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

    fn disconnect(&mut self, action: &Action) -> bool {
        self.model
            .disconnect_confirmed(action, |m| self.link.send_control(&self.session, m))
    }

    fn reconnect(&mut self) {
        self.model.set_session(None);
        self.session = Session::detached(2, Incarnation(9));
        self.model.set_session(Some(2));
        self.model.admit_key_entry_for_test();
        self.key_view(KeyView::Unconfirmed, None);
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

#[cfg(windows)]
#[test]
fn the_checked_control_server_protects_only_the_body_before_begin() {
    use crate::platform::test_pair;
    use kumochi_protocol::frame::HEADER_LEN;
    use kumochi_protocol::key_submission::BODY_LEN;

    let (_server, client) = test_pair(&format!(
        r"\\.\pipe\{}-key-sealer-{}",
        kumochi_protocol::constants::OBJECT_PREFIX,
        std::process::id()
    ))
    .unwrap();
    let mut client = std::sync::Arc::new(client);
    assert!(KeySealer::admitted(&client).is_none());
    assert_eq!(
        std::sync::Arc::get_mut(&mut client)
            .unwrap()
            .key_server_image()
            .unwrap(),
        std::env::current_exe().unwrap()
    );
    let mut row = Row::new();
    row.session = Session::detached_with_sealer(1, Incarnation(7), KeySealer::admitted(&client));
    row.begin();
    let Phase::Preparing(mut frame) = row.model.entry.check.unwrap().phase else {
        panic!("expected a protected draft");
    };
    let (header, body) = frame.0.split_at_mut(HEADER_LEN);
    assert_eq!(header, u32::try_from(BODY_LEN).unwrap().to_le_bytes());
    let binding = Binding::new(row.session.issue_session(), 1, Some(4)).unwrap();
    assert!(binding.check(body).is_err());
    let Some(KeySealer::Windows(proof)) = row.session.key_sealer() else {
        panic!("expected same-logon protection");
    };
    proof.open(body).unwrap();
    assert!(binding.check(body).unwrap().expose().as_bytes() == DUMMY);
}

#[test]
fn a_pair_without_protection_never_takes_a_draft() {
    let mut row = Row::new();
    row.model.entry.admitted = None;
    let unprotected = Session::detached_with_sealer(1, Incarnation(7), None);
    row.event(&LinkEvent::Connected(unprotected.clone()));
    assert!(!row.model.key_entry().available);
    assert!(row.lend().is_none());
    row.event(&LinkEvent::Connected(row.session.clone()));
    assert!(row.model.key_entry().available);
    row.session = unprotected;
    assert!(row.lend().is_none());
    assert!(row.controls.is_empty());
}

#[test]
fn a_failed_seal_ends_the_pair_without_sending_begin() {
    let mut row = Row::new();
    let refusal = KeySealer::Detached(Err(SealError));
    row.session = Session::detached_with_sealer(1, Incarnation(7), Some(refusal));
    let (ticket, frame) = row.take();
    row.model.key_returned(&ticket, frame, row.now);
    assert!(!row.session.open());
    assert!(!ticket.live());
    assert_eq!(
        row.model.key_entry().outcome,
        Some((1, Outcome::Unverified))
    );
    row.reconnect();
    assert_eq!(
        row.model.key_entry().outcome,
        Some((1, Outcome::Unverified))
    );
    assert!(row.controls.is_empty());
}

#[test]
fn a_failed_begin_or_a_link_lost_before_ready_reports_once_for_this_visit() {
    for refused in [true, false] {
        let mut row = Row::new();
        let ticket = if refused {
            let (ticket, draft) = row.take();
            row.controls.close();
            row.model.key_returned(&ticket, draft, row.now);
            ticket
        } else {
            row.begin()
        };
        row.reconnect();
        assert!(!ticket.live() && row.controls.is_empty());
        assert_eq!(
            row.model.key_entry().outcome,
            Some((1, Outcome::Unverified))
        );
        row.model.close();
        assert_eq!(row.model.key_entry().outcome, None);
    }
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
        row.reconnect();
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
fn disconnect_or_delete_everything_supersedes_the_interrupted_panel_notice() {
    for disconnect in [true, false] {
        let mut row = Row::new();
        let ticket = row.checking();
        row.model.interrupt_key(&ticket);
        if disconnect {
            assert!(row.disconnect(&row.action(ActionKind::Disconnect)));
        } else {
            row.model.retire_key();
        }
        row.model.open(Surface::Settings, |_| false);
        assert_eq!(row.model.key_entry().outcome, None);
    }
}

#[test]
fn closing_or_escaping_after_commit_keeps_the_save_receipt() {
    for close in [true, false] {
        let mut row = Row::new();
        let ticket = row.commit();
        if close {
            row.model.close();
        } else {
            row.model.cancel_key(&ticket);
        }
        row.outcome(Outcome::Failed(KeyCheckFailure::Unknown));
        assert!(matches!(row.sent(), Op::ReconcileAnthropicKey { .. }));
        assert!(row.controls.is_empty());
    }
}

#[test]
fn a_restart_mid_commit_retries_the_local_read_once_when_checking_settles() {
    let mut row = Row::new();
    row.commit();
    row.model.set_session(None);
    row.session = Session::detached(2, Incarnation(9));
    row.model.set_session(Some(2));
    row.model.admit_key_entry_for_test();
    row.key_view(KeyView::Checking, None);
    let Op::ReconcileAnthropicKey { request } = row.sent() else {
        panic!("initial read")
    };
    row.reply(ControlToShell::AnthropicKeyReconciled {
        request,
        read: None,
    });
    row.key_view(KeyView::Checking, Some(5));
    assert!(row.controls.is_empty());
    row.snapshot(Some(5));
    let Op::ReconcileAnthropicKey { request } = row.sent() else {
        panic!("local retry")
    };
    row.reply(ControlToShell::AnthropicKeyReconciled {
        request,
        read: None,
    });
    row.snapshot(Some(5));
    assert!(row.controls.is_empty());
}

#[test]
fn losing_the_commit_answer_requires_reconciliation_not_another_commit() {
    for cause in ["deadline", "lost link", "unknown"] {
        for revision in [None, Some(4), Some(5)] {
            let mut row = Row::new();
            row.commit();
            row.key_view(KeyView::Checking, None);
            match cause {
                "lost link" => row.reconnect(),
                "deadline" => assert!(row.model.expire_key(row.now + TIMEOUT)),
                _ => row.outcome(Outcome::Failed(KeyCheckFailure::Unknown)),
            }
            let Op::ReconcileAnthropicKey { request } = row.sent() else {
                panic!("local read")
            };
            row.outcome(Outcome::Checked);
            assert!(row.controls.is_empty() && row.lend().is_none());
            let read = revision.map_or(KeyRecoveryRead::Missing, |revision| {
                KeyRecoveryRead::Present {
                    revision,
                    rejection: None,
                }
            });
            row.reply(ControlToShell::AnthropicKeyReconciled {
                request: request + 1,
                read: Some(read),
            });
            assert_eq!(
                row.model.key_entry().outcome,
                Some((1, Outcome::Failed(KeyCheckFailure::Unknown))),
                "{cause}"
            );
            row.reply(ControlToShell::AnthropicKeyReconciled {
                request,
                read: Some(read),
            });
            assert_eq!(
                row.model.key_entry().outcome,
                (revision != Some(5)).then_some((1, Outcome::Unverified)),
                "{cause} {revision:?}"
            );
        }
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
fn a_disconnect_during_commit_cannot_discard_recovery_or_retarget_consent() {
    for lost in [true, false] {
        let mut row = Row::new();
        let action = row.action(ActionKind::Disconnect);
        row.commit();
        assert!(!row.disconnect(&action));
        if lost {
            row.reconnect();
        } else {
            row.key_view(KeyView::Checking, None);
            row.outcome(Outcome::Failed(KeyCheckFailure::Unknown));
            row.key_view(KeyView::Unconfirmed, None);
        }
        let Op::ReconcileAnthropicKey { request } = row.sent() else {
            panic!("local read");
        };
        row.reply(ControlToShell::AnthropicKeyReconciled {
            request,
            read: Some(KeyRecoveryRead::Present {
                revision: 5,
                rejection: None,
            }),
        });
        row.key_view(KeyView::Unconfirmed, Some(5));
        assert!(!row.disconnect(&action));
        assert!(row.disconnect(&row.action(ActionKind::Disconnect)));
        assert!(matches!(
            row.sent(),
            Op::RemoveAnthropicKey { revision: 5, .. }
        ));
        assert!(row.controls.is_empty());
    }
}

#[test]
fn check_and_disconnect_wait_for_the_save_without_consuming_unchanged_consent() {
    for committed in [false, true] {
        let mut row = Row::new();
        row.model.admit_key_paste();
        let paste = row.action(ActionKind::PasteKey);
        let action = row.action(ActionKind::Disconnect);
        let check = row.action(ActionKind::Check);
        row.commit();
        if committed {
            row.outcome(Outcome::Committed(5));
        }
        assert!(!row.model.check(&check, |_| true));
        assert!(!row.disconnect(&action));
        assert_eq!(
            row.model.rows(row.now)[Provider::ClaudeKey.index()].actions,
            []
        );
        assert!(row.model.paste(&paste, row.now).is_none());
        if committed {
            row.snapshot(Some(5));
            assert!(!row.disconnect(&action));
        } else {
            row.outcome(Outcome::Unverified);
            assert!(row.disconnect(&action));
            assert!(matches!(
                row.sent(),
                Op::RemoveAnthropicKey { revision: 4, .. }
            ));
        }
        assert!(row.controls.is_empty());
    }
}

#[test]
fn unknown_at_begin_reports_the_discarded_draft_even_if_the_old_key_is_ready() {
    let mut row = Row::new();
    row.begin();
    row.outcome(Outcome::Failed(KeyCheckFailure::Unknown));
    assert_eq!(
        row.model.key_entry().outcome,
        Some((1, Outcome::Unverified))
    );
    let Op::ReconcileAnthropicKey { request } = row.sent() else {
        panic!("local read")
    };
    row.reply(ControlToShell::AnthropicKeyReconciled {
        request,
        read: Some(KeyRecoveryRead::Present {
            revision: 4,
            rejection: None,
        }),
    });
    row.snapshot(Some(4));
    assert_eq!(
        row.model.key_entry().outcome,
        Some((1, Outcome::Unverified))
    );
    assert_eq!(row.model.saved_key(), SavedKey::At(4));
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
fn a_new_entry_clears_a_disconnect_that_could_not_be_sent() {
    let mut row = Row::new();
    let remove = row.action(ActionKind::Disconnect);
    assert!(!row.model.disconnect_confirmed(&remove, |_| false));
    assert_eq!(row.model.key_entry().failure, Some(PasteFailure::Offline));
    assert!(row.lend().is_some());
    assert_eq!(row.model.key_entry().failure, None);
}

#[test]
fn checking_clears_a_disconnect_that_could_not_be_sent() {
    let mut row = Row::new();
    let remove = row.action(ActionKind::Disconnect);
    assert!(!row.model.disconnect_confirmed(&remove, |_| false));
    assert_eq!(row.model.key_entry().failure, Some(PasteFailure::Offline));
    let check = row.action(ActionKind::Check);
    assert!(
        row.model
            .check(&check, |m| row.link.send_control(&row.session, m))
    );
    assert_eq!(row.sent(), Op::CheckAnthropicKey);
    assert_eq!(row.model.key_entry().failure, None);
    row.snapshot(Some(4));
    assert_eq!(row.model.key_entry().failure, None);
}

#[test]
fn checking_a_saved_key_asks_for_the_catalog_not_a_local_save_receipt() {
    for view in [
        KeyView::Unconfirmed,
        KeyView::Rejected(KeyRejection::Refused),
    ] {
        let mut row = Row::new();
        row.key_view(view, Some(4));
        let failed = row.action(ActionKind::Check);
        assert!(!row.model.check(&failed, |_| false));
        assert_eq!(
            row.model.key_entry().failure,
            Some(crate::key_paste::PasteFailure::Offline)
        );
        let action = row.action(ActionKind::Check);
        assert!(
            row.model
                .check(&action, |m| row.link.send_control(&row.session, m))
        );
        assert_eq!(row.sent(), Op::CheckAnthropicKey);
        assert_eq!(row.model.key_entry().failure, None);
        assert!(row.lend().is_none());
        row.snapshot(Some(4));
        assert!(row.lend().is_some());
    }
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
        assert_eq!(row.model.key_entry().outcome, None);
        assert!(row.lend().is_none());
        row.model.expire_key(row.now + Duration::from_secs(200));
        row.snapshot(Some(4));
        assert!(row.controls.is_empty());
        if reconnect {
            row.reconnect();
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
        assert_eq!(
            row.model.key_entry().outcome,
            Some((1, Outcome::Failed(KeyCheckFailure::Unknown)))
        );
        row.reply(ControlToShell::AnthropicKeyReconciled {
            request,
            read: Some(KeyRecoveryRead::Missing),
        });
        assert_eq!(row.model.saved_key(), SavedKey::Missing);
        assert_eq!(
            row.model.key_entry().outcome,
            Some((1, Outcome::Unverified))
        );
        assert!(row.lend().is_some());
        assert!(row.controls.is_empty());
    }
}

#[test]
fn a_typed_draft_never_prints_and_holds_nothing_once_taken() {
    let mut row = Row::new();
    let mut draft = Draft::default();
    draft.set("sk-ant-planted");
    draft.set(std::str::from_utf8(DUMMY).unwrap());
    assert_eq!(format!("{draft:?}"), "Draft(***)");
    let (_, frame) = row.lend().unwrap();
    let Taken::Draft(mut frame, len) = draft.take_into(frame) else {
        panic!("a key that fits is lent whole")
    };
    assert_eq!(&frame.as_mut()[..len], DUMMY);
    assert!(draft.is_empty());
    assert!(!format!("{:?}", Taken::Draft(frame, len)).contains("sk-ant"));
}

#[test]
fn a_draft_longer_than_the_loan_is_refused_whole_and_still_cleared() {
    let mut draft = Draft::default();
    draft.set(&"k".repeat(crate::platform::clipboard::MAX_KEY_CLIPBOARD_BYTES + 1));
    let (_, frame) = Row::new().lend().unwrap();
    let Taken::TooLong(mut frame) = draft.take_into(frame) else {
        panic!("an overlong key must not be cut to fit")
    };
    assert!(draft.is_empty());
    assert!(frame.as_mut().iter().all(|&byte| byte != b'k'));
}

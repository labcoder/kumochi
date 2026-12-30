//! Bounded history reads share the outbox's erase fence without waiting on its owner.

use std::sync::TryLockError;

use kumochi_protocol::message::DataToBrain;

use super::{DataOut, LinkHandle, Session};
use crate::threads::Threads;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageSend {
    Queued,
    /// No request slots were claimed; retry the current history, not a saved batch.
    Busy,
    /// The pair or its queue can no longer service these reads.
    Refused,
}

impl LinkHandle {
    pub fn try_send_pages(&self, session: &Session, threads: &mut Threads) -> PageSend {
        if !session.open() {
            return PageSend::Refused;
        }
        let outbox = match self.shared.outbox.try_lock() {
            Ok(outbox) => outbox,
            Err(TryLockError::WouldBlock) => return PageSend::Busy,
            Err(TryLockError::Poisoned(_)) => return PageSend::Refused,
        };
        if !session.open() || self.shared.erase_fenced(session.generation) {
            return PageSend::Refused;
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(recording) = &self.recording {
            return queue(threads, |message| recording.try_send(message).is_ok());
        }
        let Some(outbox) = outbox
            .as_ref()
            .filter(|outbox| outbox.generation == session.generation && !outbox.pipe.is_aborted())
        else {
            return PageSend::Refused;
        };
        queue(threads, |message| {
            outbox.data.try_send(DataOut::Submit(message)).is_ok()
        })
    }
}

fn queue(threads: &mut Threads, send: impl FnMut(DataToBrain) -> bool) -> PageSend {
    if threads.cards_broken() {
        return PageSend::Refused;
    }
    let requests = threads.requests();
    if threads.exhausted() || !requests.into_iter().all(send) {
        PageSend::Refused
    } else {
        PageSend::Queued
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{
        ActionState, DataToShell, DraftId, EventId, Incarnation, IssueCardsStatus, PageEvent,
        PageEventKind, PageOf, StateVersion, ThreadId,
    };

    use super::*;

    fn recorded(sent: &async_channel::Receiver<DataToBrain>) -> Vec<DataToBrain> {
        std::iter::from_fn(|| sent.try_recv().ok()).collect()
    }

    fn report_unknown_drafts(chat: &mut Threads) {
        for (draft, state) in [
            (DraftId(90), ActionState::Draft),
            (DraftId(91), ActionState::Sending),
        ] {
            chat.action_state(draft, StateVersion(1), state, None, None);
        }
    }

    fn newest_page(request: u32, thread: ThreadId) -> DataToBrain {
        DataToBrain::PageRequest {
            request,
            page: PageOf::Events {
                thread,
                before: None,
            },
        }
    }

    fn answer_empty_page(view: &mut Threads, request: u32, thread: ThreadId) {
        view.apply_for_tests(DataToShell::Page {
            request,
            thread,
            events: vec![],
            next: None,
        });
    }

    #[test]
    fn unknown_drafts_share_one_reread_per_visible_history() {
        let (link, sent) = LinkHandle::recording();
        let pair = Session::detached(1, Incarnation(1));
        let (mut browse, mut chat) = Threads::bounded_pair();
        let chat_thread = ThreadId(3);
        let browse_thread = ThreadId(4);
        for (view, thread) in [(&mut chat, chat_thread), (&mut browse, browse_thread)] {
            view.connected();
            view.show_for(Some(thread));
        }
        let pump = |pair: &Session, chat: &mut Threads, browse: &mut Threads| {
            for view in [chat, browse] {
                assert_eq!(link.try_send_pages(pair, view), PageSend::Queued);
            }
            recorded(&sent)
        };
        let list = |request| DataToBrain::PageRequest {
            request,
            page: PageOf::Threads {
                search: None,
                after: None,
            },
        };
        let landed = |chat: &mut Threads, browse: &mut Threads, first| {
            answer_empty_page(chat, first, chat_thread);
            browse.apply_for_tests(DataToShell::ThreadList {
                request: first + 1,
                threads: vec![],
                next: None,
            });
            answer_empty_page(browse, first + 2, browse_thread);
        };

        assert_eq!(
            pump(&pair, &mut chat, &mut browse),
            [
                newest_page(1, chat_thread),
                list(2),
                newest_page(3, browse_thread)
            ]
        );
        landed(&mut chat, &mut browse, 1);
        assert_eq!(pump(&pair, &mut chat, &mut browse), []);
        report_unknown_drafts(&mut chat);
        assert_eq!(
            pump(&pair, &mut chat, &mut browse),
            [newest_page(4, chat_thread), newest_page(5, browse_thread)]
        );
        answer_empty_page(&mut chat, 4, chat_thread);
        answer_empty_page(&mut browse, 5, browse_thread);
        assert_eq!(pump(&pair, &mut chat, &mut browse), [], "no second reread");
        browse.pause();
        report_unknown_drafts(&mut chat);
        assert_eq!(
            pump(&pair, &mut chat, &mut browse),
            [newest_page(6, chat_thread)],
            "only the shown history reads"
        );
    }

    #[test]
    fn unknown_drafts_do_not_duplicate_reconnect_or_retarget_reads() {
        let (link, sent) = LinkHandle::recording();
        let pair = Session::detached(1, Incarnation(1));
        let (_, mut chat) = Threads::bounded_pair();
        let thread = ThreadId(3);
        chat.connected();
        chat.show_for(Some(thread));
        let pump = |pair: &Session, chat: &mut Threads| {
            assert_eq!(link.try_send_pages(pair, chat), PageSend::Queued);
            recorded(&sent)
        };
        assert_eq!(pump(&pair, &mut chat), [newest_page(1, thread)]);
        answer_empty_page(&mut chat, 1, thread);
        report_unknown_drafts(&mut chat);
        chat.disconnected();
        chat.connected();
        let next_pair = Session::detached(2, Incarnation(2));
        assert_eq!(pump(&next_pair, &mut chat), [newest_page(2, thread)]);
        answer_empty_page(&mut chat, 2, thread);
        assert_eq!(
            pump(&next_pair, &mut chat),
            [],
            "no old debt after reconnect"
        );
        report_unknown_drafts(&mut chat);
        assert_eq!(pump(&next_pair, &mut chat), [newest_page(3, thread)]);
        answer_empty_page(&mut chat, 3, thread);
        report_unknown_drafts(&mut chat);
        let next_thread = ThreadId(4);
        chat.select(Some(next_thread));
        assert_eq!(pump(&next_pair, &mut chat), [newest_page(4, next_thread)]);
        answer_empty_page(&mut chat, 4, next_thread);
        assert_eq!(
            pump(&next_pair, &mut chat),
            [],
            "the new first page covers the notice"
        );
    }

    #[test]
    fn unknown_drafts_wait_for_room_then_read_the_newest_page_not_older_history() {
        let (link, sent) = LinkHandle::recording();
        let pair = Session::detached(1, Incarnation(1));
        let (mut browse, mut chat) = Threads::bounded_pair();
        let thread = ThreadId(3);
        let chat_thread = ThreadId(4);
        let pump = |view: &mut Threads| {
            assert_eq!(link.try_send_pages(&pair, view), PageSend::Queued);
            recorded(&sent)
        };
        chat.connected();
        chat.show_for(Some(chat_thread));
        assert_eq!(pump(&mut chat), [newest_page(1, chat_thread)]);
        answer_empty_page(&mut chat, 1, chat_thread);
        browse.connected();
        browse.show_for(Some(thread));
        assert_eq!(pump(&mut browse).len(), 2, "Browse's list and event page");
        browse.apply_for_tests(DataToShell::Page {
            request: 3,
            thread,
            events: (1..=33)
                .rev()
                .map(|id| PageEvent {
                    id: EventId(id + 1),
                    created_ms: 0,
                    run: None,
                    kind: PageEventKind::Issue { draft: DraftId(id) },
                    text: "title".into(),
                    cut: false,
                    written: false,
                })
                .collect(),
            next: Some(EventId(2)),
        });
        assert_eq!(pump(&mut browse).len(), 3, "three card reads plus the list");
        browse.older_events();
        report_unknown_drafts(&mut chat);
        assert_eq!(pump(&mut chat), [], "all four slots are still owned");
        assert_eq!(pump(&mut browse), []);
        browse.apply_for_tests(DataToShell::IssueCardsDone {
            request: 4,
            status: IssueCardsStatus::Complete,
        });
        assert_eq!(pump(&mut chat), [newest_page(7, chat_thread)]);
        assert_eq!(pump(&mut browse), [], "only one slot opened");
        answer_empty_page(&mut chat, 7, chat_thread);
        assert_eq!(pump(&mut browse), [newest_page(8, thread)]);
    }

    #[test]
    fn broken_cards_end_the_pair() {
        let (link, sent) = LinkHandle::recording();
        let pair = Session::detached(1, Incarnation(1));
        let (_, mut chat) = Threads::bounded_pair();
        chat.connected();
        chat.show_for(Some(ThreadId(3)));
        assert_eq!(link.try_send_pages(&pair, &mut chat), PageSend::Queued);
        chat.apply_for_tests(DataToShell::Page {
            request: 1,
            thread: ThreadId(3),
            events: vec![PageEvent {
                id: EventId(4),
                created_ms: 0,
                run: None,
                kind: PageEventKind::Issue { draft: DraftId(9) },
                text: "title".into(),
                cut: false,
                written: false,
            }],
            next: None,
        });
        assert_eq!(link.try_send_pages(&pair, &mut chat), PageSend::Queued);
        assert_eq!(std::iter::from_fn(|| sent.try_recv().ok()).count(), 2);
        for state in [ActionState::Draft, ActionState::Sending] {
            chat.action_state(DraftId(9), StateVersion(4), state, None, None);
        }
        assert!(chat.cards_broken(), "two states at one version conflict");
        chat.events_changed(ThreadId(3));
        assert_eq!(link.try_send_pages(&pair, &mut chat), PageSend::Refused);
        assert!(!chat.owns_request(3), "a broken history claims no read");
        assert!(sent.try_recv().is_err(), "and sends none");
    }
}

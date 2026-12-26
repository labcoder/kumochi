//! The pump's model read: it goes on every settle whatever is shown, only the open pair's answer
//! applies, a refused send is owed again, and a failed read's retry or a read's deadline wakes the
//! pump once.

use std::time::{Duration, Instant};

use async_channel::Receiver;
use kumochi_protocol::message::{
    ChoiceRead, ChoiceRev, ControlToBrain, ControlToShell, DataToShell, DockPosition, Incarnation,
    RunId, SavedChoice, ThreadId, ThreadOp,
};
use kumochi_shell_core::link::{LinkHandle, Session};
use kumochi_shell_core::runs::{Choice, MODEL_READ_RETRY, MODEL_READ_TIME};

use super::super::super::tests::{controls, recording, settings_at};
use super::*;

const KUMO: ThreadId = ThreadId(1);
const TASK: ThreadId = ThreadId(9);

/// A shell on pair 1 that knows Kumo's id, with nothing shown and nothing read.
fn kumo(link: LinkHandle) -> Shell {
    let mut shell = Shell::new(link);
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    shell.owed.clear();
    shell
}

fn read(request: u32, thread: ThreadId) -> ControlToBrain {
    ControlToBrain::ReadModel { request, thread }
}

fn reads(heard: &Receiver<ControlToBrain>) -> Vec<ControlToBrain> {
    controls(heard)
        .into_iter()
        .filter(|sent| matches!(sent, ControlToBrain::ReadModel { .. }))
        .collect()
}

fn answered(generation: u64, request: u32, thread: ThreadId, result: ChoiceRead) -> LinkEvent {
    LinkEvent::ModelChoice {
        generation,
        reply: ControlToShell::ThreadModelRead {
            request,
            thread,
            result,
        },
    }
}

fn inherit(revision: u64) -> ChoiceRead {
    ChoiceRead::Found {
        choice: SavedChoice::Inherit,
        revision: ChoiceRev(revision),
    }
}

fn found(revision: u64) -> Choice {
    Choice::Found {
        choice: SavedChoice::Inherit,
        revision: ChoiceRev(revision),
    }
}

fn wakes(shell: &mut Shell) -> Vec<Instant> {
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::Wake(at)) => Some(at),
            _ => None,
        })
        .collect()
}

fn choice(shell: &Shell) -> Choice {
    shell.chat.runs().model_choice()
}

/// R1. Mutation: run `model_settle` only while a visit shows the chat.
#[test]
fn kumos_id_arriving_reads_its_choice_once_with_nothing_shown() {
    let now = Instant::now();
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [], "Kumo's id hasn't arrived");
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    shell.chat_settle(now);
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [read(1, KUMO)]);
    assert_eq!(choice(&shell), Choice::Unknown);
    let _ = shell.apply(answered(1, 1, KUMO, inherit(0)));
    assert_eq!(choice(&shell), found(0));
}

/// R2. Mutation: let an answer asked under an older key apply (`choice.rs`'s
/// `if Some(asked) != self.key`).
#[test]
fn an_answer_for_the_chat_left_behind_changes_nothing_and_the_new_chat_reads_once() {
    let now = Instant::now();
    let (link, heard) = recording();
    let mut shell = kumo(link);
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [read(1, KUMO)]);
    assert!(shell.chat.runs_mut().select_thread(Some(TASK)));
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [], "one read in flight");
    let _ = shell.apply(answered(1, 1, KUMO, inherit(3)));
    assert_eq!(choice(&shell), Choice::Unknown);
    shell.chat_settle(now);
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [read(2, TASK)]);
    let _ = shell.apply(answered(1, 2, TASK, inherit(4)));
    assert_eq!(choice(&shell), found(4));
}

/// News of the chat's stored events reads its choice again, since a turn may have set it to the
/// local default. Mutation: leave `Runs::events_changed` out of the message's handling.
#[test]
fn news_of_the_chats_events_reads_its_choice_again() {
    let now = Instant::now();
    let (link, heard) = recording();
    let mut shell = kumo(link);
    assert!(shell.chat.runs_mut().select_thread(Some(TASK)));
    shell.chat_settle(now);
    let _ = shell.apply(answered(1, 1, TASK, inherit(1)));
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [read(1, TASK)]);
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::EventsChanged { thread: TASK },
        bytes: 1,
    });
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [read(2, TASK)]);
}

/// R3. Mutation: apply `ModelChoice` from any generation in `model_heard`.
#[test]
fn an_earlier_pairs_answer_with_the_same_request_is_not_applied() {
    let now = Instant::now();
    let (link, heard) = recording();
    let mut shell = kumo(link);
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [read(1, KUMO)]);
    let _ = shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
    let _ = shell.apply(settings_at(2, DockPosition::Center));
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [read(1, KUMO)], "numbers start again");
    let _ = shell.apply(answered(1, 1, KUMO, inherit(5)));
    assert_eq!(choice(&shell), Choice::Unknown);
    let _ = shell.apply(answered(2, 1, KUMO, inherit(6)));
    assert_eq!(choice(&shell), found(6));
}

/// R4. Mutations: don't post `Next::Wake` at `model_due`; post it on every settle.
#[test]
fn a_failed_read_wakes_the_pump_once_at_its_retry_and_asks_again() {
    let now = Instant::now();
    let (link, heard) = recording();
    let mut shell = kumo(link);
    shell.chat_settle(now);
    assert_eq!(reads(&heard), [read(1, KUMO)]);
    assert_eq!(
        wakes(&mut shell),
        [now + MODEL_READ_TIME],
        "the read's deadline"
    );
    let before = Instant::now();
    let _ = shell.apply(answered(1, 1, KUMO, ChoiceRead::Failed));
    let after = Instant::now();
    let due = shell.chat.runs().model_due().expect("a retry");
    assert!(before + MODEL_READ_RETRY <= due && due <= after + MODEL_READ_RETRY);
    let early = due
        .checked_sub(Duration::from_millis(1))
        .expect("after the epoch");
    shell.chat_settle(early);
    assert_eq!(reads(&heard), []);
    assert_eq!(wakes(&mut shell), [due]);
    shell.chat_settle(early);
    assert_eq!(wakes(&mut shell), Vec::<Instant>::new(), "armed once");
    shell.chat_settle(due);
    assert_eq!(reads(&heard), [read(2, KUMO)]);
    assert_eq!(wakes(&mut shell), [due + MODEL_READ_TIME]);
    let _ = shell.apply(answered(1, 2, KUMO, inherit(1)));
    assert_eq!(choice(&shell), found(1));
}

/// R5. Mutation: drop the `model_unsent` call.
#[test]
fn a_read_refused_by_a_full_queue_goes_again_on_the_same_open_pair() {
    let now = Instant::now();
    let (mut link, _sent) = LinkHandle::recording();
    let heard = link.record_controls_bounded();
    let mut shell = kumo(link);
    let pair = shell.session.clone().expect("connected");
    let filler = || {
        ControlToBrain::ThreadOp(ThreadOp::AcknowledgeDone {
            thread: TASK,
            run: RunId(1),
        })
    };
    while shell.link.send_control(&pair, filler()) {}
    shell.chat_settle(now);
    assert!(pair.open());
    assert_eq!(reads(&heard), [], "the queue was full");
    let retry = shell.chat.runs().model_due().expect("a retry deadline");
    // The queue is drained now, but the retry waits for its deadline.
    shell.chat_settle(now);
    assert_eq!(reads(&heard), []);
    shell.chat_settle(retry);
    assert_eq!(reads(&heard), [read(2, KUMO)]);
}

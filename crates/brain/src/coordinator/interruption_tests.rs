//! What becomes of a message at every interruption: each moment of a turn's life crossed with each
//! event that can end it, for typed words, a hold's words and a hold's words with a picture. The
//! real store keeps the turn; what the shell is told is read from the effects.

use kumochi_protocol::message::{
    ControlToShell, Deleted, DeliveryProof, ErrorKey, PageEvent, PageEventKind, Phase,
};
use tokio::sync::mpsc;

use super::*;
use crate::config::DefaultIntent;
use crate::connections::model::error::{Failure as Responses, ProviderError, RejectionOrigin};
use crate::coordinator::LeaseId;
use crate::engines::{EngineFailure, Finish};
use crate::runtime::{Schedule, StoreThread};
use crate::store::Store;
use crate::test_support::{Scratch, custody};

const WORDS: &str = "the words";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Typed,
    Spoken,
    Pictured,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Moment {
    Unsaved,
    Saved,
    Sent,
    Answering,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Stop,
    StopLateRefusal,
    StoreFails,
    RefusedByStore(ErrorKey),
    Admission,
    Unreachable,
    Rejected,
    UsageUnproven,
    Provider,
    SignedOut,
    Crash,
    LinkLost,
    LinkLostStoreFails,
    Stalled,
    Replaced,
    ReplacedStoreFails,
    DeletedOk,
    DeleteNotHidden,
    LateStop,
    LateShellLost,
}

struct Sweep {
    core: Coordinator,
    thread: Option<StoreThread>,
    replies: mpsc::UnboundedReceiver<Input>,
    scratch: Scratch,
    queued: Vec<StoreOp>,
    held: bool,
    told: Vec<ControlToShell>,
    stored_receipt: bool,
    leases: Vec<LeaseId>,
}

impl Sweep {
    fn new(kind: Kind) -> Self {
        let scratch = Scratch::new("interruptions");
        let mut store = Store::open(&scratch.db()).expect("store");
        store.recover().expect("recovered");
        store.main_thread().expect("main");
        store
            .begin_turn(T, Some("task"), RunId(9), "before")
            .expect("turn");
        store
            .end_run(T, RunId(9), &[], crate::store::RunEnd::Done)
            .expect("done");
        let (acks, replies) = mpsc::unbounded_channel();
        let lock = custody(&store);
        let thread = StoreThread::spawn(store, lock, acks, Schedule::default()).expect("thread");
        let mut sweep = Self {
            core: ready_for("captured"),
            thread: Some(thread),
            replies,
            scratch,
            queued: Vec::new(),
            held: true,
            told: Vec::new(),
            stored_receipt: false,
            leases: Vec::new(),
        };
        let effects = match kind {
            Kind::Typed => sweep
                .core
                .handle(Input::Turn {
                    turn: 1,
                    thread: Some(T),
                    text: WORDS.into(),
                })
                .unwrap(),
            Kind::Spoken => sweep
                .core
                .submit_hold(prepared(&sweep.core, Some(T)), WORDS.into(), None)
                .unwrap(),
            Kind::Pictured => sweep
                .core
                .submit_hold(prepared(&sweep.core, Some(T)), WORDS.into(), Some(image()))
                .unwrap(),
        };
        sweep.run(effects);
        sweep
    }

    fn run(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Store(StoreOp::BuildContext(build)) => {
                    let mut context = screened(build.key, &[build.thread]);
                    if let Input::ContextBuilt(done) = &mut context
                        && build.snapshot.is_none()
                    {
                        done.snapshot = Some(RunSnapshot {
                            connection: ConnectionTag(0),
                            ..defaults()
                        });
                    }
                    let effects = self.core.handle(context).unwrap();
                    self.run(effects);
                }
                Effect::Store(mut op) => {
                    if let StoreOp::BeginTurn { local_default, .. } = &mut op {
                        *local_default = DefaultIntent::Other(None);
                    }
                    self.queued.push(op);
                }
                Effect::Control(told) => self.told.push(told),
                Effect::Grant(lease) => self.leases.push(lease),
                Effect::HoldStored(_) => self.stored_receipt = true,
                _ => {}
            }
        }
        if !self.held {
            self.flush();
        }
    }

    fn flush(&mut self) {
        self.held = false;
        while !self.queued.is_empty() {
            let op = self.queued.remove(0);
            let answered = matches!(
                op,
                StoreOp::BeginTurn { .. }
                    | StoreOp::EndRun { .. }
                    | StoreOp::GrantScreen { .. }
                    | StoreOp::Delete { .. }
            );
            assert!(self.thread.as_ref().unwrap().send(op));
            if answered {
                let reply = self.replies.blocking_recv().expect("a reply");
                self.input(reply);
            }
        }
    }

    fn input(&mut self, input: Input) {
        if let Ok(effects) = self.core.handle(input) {
            self.run(effects);
        }
    }

    fn engine(&mut self, event: TurnEvent) {
        let key = engine_key(&self.core, R);
        self.input(engine(key, event));
    }

    fn reach(&mut self, moment: Moment) {
        if moment >= Moment::Saved {
            self.flush();
        }
        if moment >= Moment::Sent {
            let key = SendKey::Build(engine_key(&self.core, R));
            self.input(Input::SendReady { key, hold: None });
        }
        if moment >= Moment::Answering {
            self.engine(TurnEvent::TextDelta("half an".into()));
        }
        if moment >= Moment::Finished {
            self.engine(TurnEvent::Finished(Finish::Completed));
        }
    }

    fn fail(&mut self, failure: EngineFailure) {
        self.engine(TurnEvent::Finished(Finish::Failed(failure)));
    }

    /// The first queued turn write fails, or is refused.
    fn turn_fails(&mut self, input: Input) {
        let at = self
            .queued
            .iter()
            .position(|op| matches!(op, StoreOp::BeginTurn { run: R, .. }))
            .expect("the turn's write");
        self.queued.remove(at);
        self.input(input);
        self.flush();
    }

    fn stop(&mut self) {
        self.input(Input::Stop {
            run: R,
            revealed: Vec::new(),
        });
    }

    fn next(&mut self) {
        self.input(Input::Turn {
            turn: 2,
            thread: Some(T),
            text: "newer".into(),
        });
    }

    /// Whether the event can happen at the moment.
    fn event(&mut self, event: Event, moment: Moment) -> bool {
        let unsaved = moment == Moment::Unsaved;
        let live = moment < Moment::Finished;
        let started = moment >= Moment::Saved && live;
        let granted = moment >= Moment::Sent && live;
        match event {
            Event::Stop if live => self.stop(),
            Event::StopLateRefusal if unsaved => {
                self.stop();
                self.turn_fails(Input::TurnRefused {
                    run: R,
                    reason: ErrorKey::LocalMoved.into(),
                });
            }
            Event::StoreFails if unsaved => self.turn_fails(Input::StoreFailed { run: R }),
            Event::RefusedByStore(key) if unsaved => {
                self.turn_fails(Input::TurnRefused {
                    run: R,
                    reason: key.into(),
                });
            }
            Event::Admission if moment == Moment::Saved => {
                self.fail(EngineFailure::Access(None));
            }
            Event::Unreachable if granted => {
                self.fail(EngineFailure::Stream(Responses::Unreachable));
            }
            Event::Rejected if granted => {
                self.fail(EngineFailure::Stream(Responses::Provider(ProviderError {
                    origin: RejectionOrigin::Whole,
                    ..ProviderError::answered(400, b"{}")
                })));
            }
            Event::UsageUnproven if granted => {
                self.fail(EngineFailure::Stream(Responses::Provider(
                    ProviderError::answered(429, b"{}"),
                )));
            }
            Event::Provider if granted => self.fail(EngineFailure::Provider),
            Event::SignedOut if started => self.input(Input::Engines(
                kumochi_protocol::message::ConnectionKind::ChatGpt,
                Availability::Unavailable(ErrorKey::SessionEnded.into()),
            )),
            Event::Crash => {
                self.queued.clear();
                self.held = false;
                return true;
            }
            Event::LinkLost if live => self.input(Input::ShellLost),
            Event::LinkLostStoreFails if unsaved => {
                self.input(Input::ShellLost);
                self.turn_fails(Input::StoreFailed { run: R });
            }
            Event::Stalled if live => self.input(Input::Stalled { run: R }),
            Event::Replaced if live => self.next(),
            Event::ReplacedStoreFails if unsaved => {
                self.next();
                self.turn_fails(Input::StoreFailed { run: R });
            }
            Event::DeletedOk => {
                self.input(Input::Delete {
                    thread: T,
                    after_turns: 1,
                    resend: false,
                });
            }
            Event::DeleteNotHidden => {
                self.input(Input::Delete {
                    thread: T,
                    after_turns: 1,
                    resend: false,
                });
                self.queued
                    .retain(|op| !matches!(op, StoreOp::Delete { .. }));
                self.input(Input::Deleted {
                    thread: T,
                    outcome: Deleted::NotHidden,
                    last_run: None,
                });
            }
            Event::LateStop if !live => self.stop(),
            Event::LateShellLost if !live => self.input(Input::ShellLost),
            _ => return false,
        }
        true
    }

    fn rows(mut self) -> Vec<PageEvent> {
        self.flush();
        self.thread
            .take()
            .unwrap()
            .close()
            .blocking_recv()
            .expect("closed");
        let mut store = Store::open(&self.scratch.db()).expect("reopened");
        store.recover().expect("recovered");
        store
            .pages()
            .events_page(T, None, 50)
            .map_or(Vec::new(), |(rows, _)| rows)
    }
}

/// Whether the turn's write reached the store.
fn stored(moment: Moment, event: Event) -> bool {
    use Event as E;
    event != E::DeletedOk
        && (moment > Moment::Unsaved
            || !matches!(
                event,
                E::StopLateRefusal
                    | E::StoreFails
                    | E::RefusedByStore(_)
                    | E::Crash
                    | E::LinkLostStoreFails
                    | E::ReplacedStoreFails
            ))
}

/// What the brain can prove about the message's delivery when the event ends it.
fn proven(moment: Moment, event: Event) -> Option<DeliveryProof> {
    use Event as E;
    match event {
        E::Stop | E::Admission | E::SignedOut if moment < Moment::Sent => {
            Some(DeliveryProof::NotSent)
        }
        E::Unreachable if moment < Moment::Answering => Some(DeliveryProof::NotSent),
        E::Rejected if moment == Moment::Sent => Some(DeliveryProof::NotAccepted),
        E::SignedOut if moment == Moment::Answering => Some(DeliveryProof::PartialAnswer),
        _ => None,
    }
}

/// Every interruption leaves a message in the store once or, where its write failed or its thread
/// was deleted, not at all; says of its delivery what is known; and tells a listening shell it ended.
#[test]
fn every_interruption_stores_a_message_once_with_a_true_label() {
    use Event as E;
    let events = [
        E::Stop,
        E::StopLateRefusal,
        E::StoreFails,
        E::RefusedByStore(ErrorKey::LocalMoved),
        E::Admission,
        E::Unreachable,
        E::Rejected,
        E::UsageUnproven,
        E::Provider,
        E::SignedOut,
        E::Crash,
        E::LinkLost,
        E::LinkLostStoreFails,
        E::Stalled,
        E::Replaced,
        E::ReplacedStoreFails,
        E::DeletedOk,
        E::DeleteNotHidden,
        E::LateStop,
        E::LateShellLost,
    ];
    let (mut wrong, mut cells) = (Vec::new(), 0);
    for kind in [Kind::Typed, Kind::Spoken, Kind::Pictured] {
        for moment in [
            Moment::Unsaved,
            Moment::Saved,
            Moment::Sent,
            Moment::Answering,
            Moment::Finished,
        ] {
            for event in events {
                // An answer that began was neither refused whole nor unreachable; a delete written with the turn is answered with it.
                if moment == Moment::Answering && matches!(event, E::Unreachable | E::Rejected)
                    || moment == Moment::Saved && event == E::DeleteNotHidden
                {
                    continue;
                }
                let mut sweep = Sweep::new(kind);
                sweep.reach(moment);
                if !sweep.event(event, moment) {
                    continue;
                }
                cells += 1;
                if event != E::Crash {
                    sweep.flush();
                    for lease in std::mem::take(&mut sweep.leases) {
                        sweep.input(Input::SendSettled { lease });
                    }
                    sweep.flush();
                }
                let last = sweep.told.iter().rev().find_map(|told| match told {
                    ControlToShell::RunState { run: R, phase, .. } => Some(*phase),
                    _ => None,
                });
                let ended = matches!(last, Some(Phase::Done | Phase::Failed | Phase::Interrupted));
                let listening = !matches!(event, E::Crash | E::LinkLost | E::LinkLostStoreFails);
                let rows: Vec<_> = sweep
                    .rows()
                    .into_iter()
                    .filter(|row| row.text == WORDS)
                    .collect();
                let cell = format!("{kind:?} | {moment:?} | {event:?}");
                if listening && !ended {
                    wrong.push(format!("NEVER ENDED: {cell}"));
                }
                if rows.len() != usize::from(stored(moment, event)) {
                    wrong.push(format!("{} ROWS: {cell}", rows.len()));
                }
                for row in rows {
                    let says = match row.kind {
                        PageEventKind::ConnectionFailed { failure, .. } => Some(failure.delivery),
                        _ => None,
                    };
                    // runs.md saves a failure with no named cause as generic, whatever it proves.
                    let unnamed = matches!(event, E::Admission | E::Unreachable | E::Rejected);
                    if !unnamed && says != proven(moment, event) {
                        wrong.push(format!(
                            "LABEL {says:?}, KNOWN {:?}: {cell}",
                            proven(moment, event)
                        ));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {cells} cells\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

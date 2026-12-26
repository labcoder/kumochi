//! What becomes of a message at every interruption: each moment of a turn's life crossed with each
//! event that can end it. The real store keeps the turn; what the shell is told is read from the
//! effects.

use kumochi_protocol::message::{
    ConnectionKind, ControlToShell, DeliveryProof, ErrorKey, PageEventKind, Phase,
};
use tokio::sync::mpsc;

use super::*;
use crate::config::DefaultIntent;
use crate::connections::model::error::{Failure as Responses, ProviderError, RejectionOrigin};
use crate::coordinator::LeaseId;
use crate::engines::{EngineFailure, Finish};
use crate::runtime::{Schedule, StoreThread};
use crate::store::{RunEnd, Store};
use crate::test_support::{Scratch, custody};

const WORDS: &str = "the words";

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
    StopRefused,
    StoreFails,
    Refused,
    Provider,
    SignedOut,
    NoAccess,
    Unreachable,
    RefusedWhole,
    Crash,
    LinkLost,
    Stalled,
    Next,
    NextFails,
    Deleted,
}

struct Sweep {
    core: Coordinator,
    thread: StoreThread,
    replies: mpsc::UnboundedReceiver<Input>,
    scratch: Scratch,
    queued: Vec<StoreOp>,
    held: bool,
    told: Vec<ControlToShell>,
    leases: Vec<LeaseId>,
}

impl Sweep {
    fn new(send: fn(&mut Coordinator) -> Vec<Effect>) -> Self {
        let scratch = Scratch::new("interruptions");
        let mut store = Store::open(&scratch.db()).expect("store");
        store.recover().expect("recovered");
        store.main_thread().expect("main");
        store
            .begin_turn(T, Some("task"), RunId(9), "before")
            .expect("turn");
        store.end_run(T, RunId(9), &[], RunEnd::Done).expect("done");
        let (acks, replies) = mpsc::unbounded_channel();
        let lock = custody(&store);
        let mut sweep = Self {
            core: ready_for("captured"),
            thread: StoreThread::spawn(store, lock, acks, Schedule::default()).expect("thread"),
            replies,
            scratch,
            queued: Vec::new(),
            held: true,
            told: Vec::new(),
            leases: Vec::new(),
        };
        let effects = send(&mut sweep.core);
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
                    self.input(context);
                }
                Effect::Store(mut op) => {
                    if let StoreOp::BeginTurn { local_default, .. } = &mut op {
                        *local_default = DefaultIntent::Other(None);
                    }
                    self.queued.push(op);
                }
                Effect::Control(told) => self.told.push(told),
                // How a stored hold is told it was kept.
                Effect::HoldStored(_) => {
                    self.told
                        .push(ControlToShell::TurnKept { run: R, kept: true });
                }
                Effect::Grant(lease) => self.leases.push(lease),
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
            assert!(self.thread.send(op));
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

    fn fails(&mut self, failure: EngineFailure) {
        self.engine(TurnEvent::Finished(Finish::Failed(failure)));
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

    /// The turn's queued write is answered with `input` instead.
    fn unwritten(&mut self, input: Input) {
        let turn = |op: &StoreOp| matches!(op, StoreOp::BeginTurn { run: R, .. });
        let at = self.queued.iter().position(turn).expect("the turn's write");
        self.queued.remove(at);
        self.input(input);
    }

    fn refuse(&mut self) {
        self.unwritten(Input::TurnRefused {
            run: R,
            reason: ErrorKey::LocalMoved.into(),
        });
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
        match event {
            Event::Stop => self.stop(),
            Event::StopRefused if unsaved => {
                self.stop();
                self.refuse();
            }
            Event::StoreFails if unsaved => self.unwritten(Input::StoreFailed { run: R }),
            Event::Refused if unsaved => self.refuse(),
            Event::Provider if live && moment >= Moment::Sent => {
                self.fails(EngineFailure::Provider);
            }
            Event::SignedOut if live && !unsaved => self.input(Input::Engines(
                ConnectionKind::ChatGpt,
                Availability::Unavailable(ErrorKey::SessionEnded.into()),
            )),
            Event::NoAccess if moment == Moment::Saved => self.fails(EngineFailure::Access(None)),
            Event::Unreachable if moment == Moment::Sent => {
                self.fails(EngineFailure::Stream(Responses::Unreachable));
            }
            Event::RefusedWhole if moment == Moment::Sent => {
                self.fails(EngineFailure::Stream(Responses::Provider(ProviderError {
                    origin: RejectionOrigin::Whole,
                    ..ProviderError::answered(429, b"")
                })));
            }
            Event::Crash => self.queued.clear(),
            Event::LinkLost => self.input(Input::ShellLost),
            Event::Stalled if live => self.input(Input::Stalled { run: R }),
            Event::Next if live => self.next(),
            Event::NextFails if unsaved => {
                self.next();
                self.unwritten(Input::StoreFailed { run: R });
            }
            Event::Deleted => self.input(Input::Delete {
                thread: T,
                after_turns: 1,
                resend: false,
            }),
            _ => return false,
        }
        true
    }

    /// The delivery label of each copy of the message a restarted brain finds.
    fn labels(self) -> Vec<Option<DeliveryProof>> {
        self.thread.close().blocking_recv().expect("closed");
        let mut store = Store::open(&self.scratch.db()).expect("reopened");
        store.recover().expect("recovered");
        let rows = store.pages().events_page(T, None, 50);
        rows.map_or(Vec::new(), |(rows, _)| rows)
            .into_iter()
            .filter(|row| row.text == WORDS)
            .map(|row| match row.kind {
                PageEventKind::ConnectionFailed { failure, .. } => Some(failure.delivery),
                _ => None,
            })
            .collect()
    }
}

/// Every interruption leaves a message in the store once or, where its write failed or its thread
/// was deleted, not at all; says of its delivery what is known; and tells a listening shell whether
/// the message was kept and that its run ended.
fn sweep(send: fn(&mut Coordinator) -> Vec<Effect>) {
    use {Event::*, Moment::*};
    let events = [
        Stop,
        StopRefused,
        StoreFails,
        Refused,
        Provider,
        SignedOut,
        NoAccess,
        Unreachable,
        RefusedWhole,
        Crash,
        LinkLost,
        Stalled,
        Next,
        NextFails,
        Deleted,
    ];
    let mut wrong = Vec::new();
    for moment in [Unsaved, Saved, Sent, Answering, Finished] {
        for event in events {
            let mut sweep = Sweep::new(send);
            sweep.reach(moment);
            if !sweep.event(event, moment) {
                continue;
            }
            let cell = format!("{moment:?} | {event:?}");
            sweep.flush();
            for lease in std::mem::take(&mut sweep.leases) {
                sweep.input(if event == Unreachable {
                    Input::SendUnsent { lease }
                } else {
                    Input::SendSettled { lease }
                });
            }
            let written = moment > Unsaved
                || !matches!(
                    event,
                    StopRefused | StoreFails | Refused | Crash | NextFails
                );
            if !matches!(event, Crash | LinkLost) {
                let phase = sweep.told.iter().rev().find_map(|told| match told {
                    ControlToShell::RunState { run: R, phase, .. } => Some(*phase),
                    _ => None,
                });
                if !matches!(
                    phase,
                    Some(Phase::Done | Phase::Failed | Phase::Interrupted)
                ) {
                    wrong.push(format!("NEVER ENDED: {cell}"));
                }
                let kept = sweep.told.iter().rev().find_map(|told| match told {
                    ControlToShell::TurnKept { run: R, kept } => Some(*kept),
                    _ => None,
                });
                if kept != Some(written) {
                    wrong.push(format!("TOLD KEPT {kept:?}: {cell}"));
                }
            }
            let proven = match event {
                Stop | SignedOut if moment < Sent => Some(DeliveryProof::NotSent),
                NoAccess | Unreachable => Some(DeliveryProof::NotSent),
                RefusedWhole => Some(DeliveryProof::NotAccepted),
                SignedOut if moment == Answering => Some(DeliveryProof::PartialAnswer),
                _ => None,
            };
            let known = vec![proven; usize::from(written && event != Deleted)];
            let labels = sweep.labels();
            if labels != known {
                wrong.push(format!("STORED {labels:?}, NOT {known:?}: {cell}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn every_interruption_stores_typed_words_once_with_a_true_label() {
    sweep(|core| {
        core.handle(Input::Turn {
            turn: 1,
            thread: Some(T),
            text: WORDS.into(),
        })
        .unwrap()
    });
}

#[test]
fn every_interruption_stores_a_hold_s_words_once_with_a_true_label() {
    sweep(|core| {
        core.submit_hold(prepared(core, Some(T)), WORDS.into(), None)
            .unwrap()
    });
}

#[test]
fn every_interruption_stores_a_hold_with_a_picture_once_with_a_true_label() {
    sweep(|core| {
        core.submit_hold(prepared(core, Some(T)), WORDS.into(), Some(image()))
            .unwrap()
    });
}

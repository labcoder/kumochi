//! One real narrated answer over a real store, for the shell's tests: it drew steps that each wait
//! for their own sentence.

use kumochi_protocol::message::{
    ControlToBrain, DataToShell, Narration, OutputGeneration, RunId, SpokenLanguage, ThreadId,
};
use serde_json::json;

use super::{ContextBuilt, Coordinator, Effect, Input, StoreOp, Synthesized};
use crate::dispatch::{Dispatch, DrawAction, LedgerKey, Route, validate_draw};
use crate::engines::{Finish, TurnEvent};
use crate::fixture_support::Scratch;
use crate::store::{RunEnd, Store};

const THREAD: ThreadId = ThreadId(4);

/// The answer, and how its run ended once it has.
pub struct NarratedRun {
    core: Coordinator,
    store: Store,
    end: Option<RunEnd>,
    _scratch: Scratch,
}

impl std::fmt::Debug for NarratedRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NarratedRun")
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

impl NarratedRun {
    /// The answer's run.
    pub const RUN: RunId = RunId(10);
    /// The samples each sentence plays.
    pub const SAMPLES: u32 = 240;

    /// An answer still being written on `output`, with the frames of the `steps` it drew.
    ///
    /// # Panics
    /// Panics if the store or the run can't start.
    #[must_use]
    pub fn new(output: OutputGeneration, steps: u32) -> (Self, Vec<DataToShell>) {
        let scratch = Scratch::new("narrated-run");
        let mut store = Store::open(&scratch.db()).expect("a store");
        store.recover().expect("a fresh store");
        store.main_thread().expect("the main thread");
        store
            .begin_turn(THREAD, Some("draw"), Self::RUN, "draw")
            .expect("the turn is stored");
        let core = Coordinator::ready_for_tests(ThreadId(1), ThreadId(3), RunId(9), Vec::new());
        let mut run = Self {
            core,
            store,
            end: None,
            _scratch: scratch,
        };
        run.core
            .register_queued_output(24_000, output, Narration::Conducted)
            .expect("a new output");
        run.handle(Input::SpokenReplies {
            language: Some(SpokenLanguage::English),
        });
        run.handle(Input::Turn {
            turn: 1,
            thread: None,
            text: "draw".into(),
        });
        let frames = run.draw(steps);
        (run, frames)
    }

    /// The model finishes: what the shell hears once only speech is left.
    ///
    /// # Panics
    /// Panics if the answer already ended.
    pub fn finish_writing(&mut self) -> Vec<DataToShell> {
        let build = self.core.current.live().and_then(|run| run.build.as_ref());
        self.handle(Input::Engine {
            key: build.expect("the answer is current").key(),
            event: TurnEvent::Finished(Finish::Completed),
        })
    }

    /// The shell's word on the answer's speech or its stop.
    ///
    /// # Panics
    /// Panics on any other message.
    pub fn hear(&mut self, message: ControlToBrain) -> Vec<DataToShell> {
        self.handle(match message {
            ControlToBrain::Stop { run, revealed } => Input::Stop { run, revealed },
            ControlToBrain::StopSpeech { run } => Input::StopSpeech { run },
            ControlToBrain::StopScenes { run, cuts } => Input::StopScenes { run, cuts },
            ControlToBrain::SpeechDecision(key, decision) => Input::SpeechDecision(key, decision),
            ControlToBrain::SpeechRetired(receipt) => Input::SpeechRetired(receipt),
            ControlToBrain::SpeechStopped { run, cursor } => Input::SpeechStopped { run, cursor },
            other => panic!("not about the answer: {other:?}"),
        })
    }

    /// How the store keeps the answer, once it ended.
    #[must_use]
    pub fn end(&self) -> Option<RunEnd> {
        self.end
    }

    fn draw(&mut self, steps: u32) -> Vec<DataToShell> {
        let mut records =
            vec![json!({"begin":{"v":1,"scene":"boxes","surface":"overlay","alt":"boxes"}})];
        records.extend((0..steps).map(|at| {
            let id = format!("s{at}");
            json!({"step":{"id":id,"say":format!("Box {at}."),"start":"speech","put":[
                {"shape":{"id":id,"kind":"rect","box":[20 * at,0,10,10],"enter":"none"}}
            ]}})
        }));
        records.push(json!({"end":{}}));
        let args = serde_json::to_vec(&json!({"records":records})).expect("JSON");
        let key = LedgerKey {
            run: Self::RUN,
            route: Route::Model,
            call: "draw".into(),
        };
        let mut effects = Vec::new();
        let drawn = self.core.drawing_call(
            THREAD,
            &key,
            DrawAction::Complete(validate_draw(&args)),
            &mut effects,
        );
        assert_eq!(drawn, Dispatch::Committing, "a valid drawing is stored");
        self.settle(effects)
    }

    fn handle(&mut self, input: Input) -> Vec<DataToShell> {
        let effects = self.core.handle(input).expect("the answer takes it");
        self.settle(effects)
    }

    /// Carries out `effects` against the store, a quiet shell's painter and a voice that makes
    /// each sentence at once, and returns the shell's frames in order.
    fn settle(&mut self, effects: Vec<Effect>) -> Vec<DataToShell> {
        let mut frames = Vec::new();
        let mut effects = std::collections::VecDeque::from(effects);
        while let Some(effect) = effects.pop_front() {
            let inputs = match effect {
                Effect::Data(frame) => {
                    let ready = match &frame {
                        DataToShell::SceneStepCommit {
                            run, scene, index, ..
                        } => vec![Input::Drawing(crate::drawing::Input::StepReady {
                            run: *run,
                            scene: *scene,
                            index: *index,
                        })],
                        _ => Vec::new(),
                    };
                    frames.push(frame);
                    ready
                }
                Effect::Store(StoreOp::BeginTurn { run, .. }) => vec![Input::TurnStored { run }],
                Effect::Store(StoreOp::BuildContext(build)) => {
                    vec![Input::ContextBuilt(ContextBuilt::own_thread(&build))]
                }
                Effect::Store(StoreOp::Drawing { serial, write }) => vec![Input::DrawingWritten {
                    serial,
                    reply: Ok(self.store.drawing_write(&write).expect("a stored drawing")),
                }],
                Effect::PrepareDrawing(job) => vec![Input::Drawing(job.run())],
                Effect::Store(StoreOp::EndRun { run, end, .. }) => {
                    self.end = Some(end);
                    vec![Input::RunStored { run }]
                }
                Effect::Speak { run, segment, .. }
                | Effect::ReleaseSpeech(kumochi_protocol::message::SpeechDispatch {
                    run,
                    segment,
                    ..
                }) => {
                    let samples = usize::try_from(Self::SAMPLES).expect("a short sentence");
                    [Synthesized::Audio(vec![0; samples]), Synthesized::Done]
                        .map(|made| Input::Tts { run, segment, made })
                        .into()
                }
                _ => Vec::new(),
            };
            for input in inputs {
                effects.extend(self.core.handle(input).expect("the answer takes it"));
            }
        }
        frames
    }
}

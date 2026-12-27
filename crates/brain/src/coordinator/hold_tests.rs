use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kumochi_protocol::message::{
    AssistantName, ConnectionKind, Effort, EffortSet, GestureId, HoldFailure, ModelChoice,
    ModelInfo, ModelName, ModelSlug, RunOrigin, ThreadOp,
};

use super::*;
use crate::context::{ConnectionTag, RunSnapshot};
use crate::coordinator::{Availability, HoldKey, HoldRead, HoldSnapshot, Ready};
use crate::store::Generation;

const KEY: HoldKey = HoldKey {
    epoch: 7,
    gesture: GestureId(11),
};

fn defaults() -> RunSnapshot {
    RunSnapshot {
        origin: Origin::Kumo,
        assistant: AssistantName::new("private-name-sentinel").unwrap(),
        user: None,
        choice: Some(choice("captured", Effort::High)),
        connection: ConnectionTag(99),
        help_instructions: None,
    }
}

fn choice(model: &str, effort: Effort) -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new(model).unwrap(),
        effort,
        connection: ConnectionKind::ChatGpt,
    }
}

fn read(core: &Coordinator, thread: Option<ThreadId>) -> HoldRead {
    let StoreOp::ReadHold(read) = core
        .prepare_hold(
            KEY,
            thread,
            12,
            defaults(),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
    else {
        panic!("hold read")
    };
    read
}

pub(super) fn prepared(core: &Coordinator, thread: Option<ThreadId>) -> HoldSnapshot {
    let mut snapshot = read(core, thread).snapshot;
    snapshot.generation = thread.map(|_| Generation(0));
    snapshot
}

#[test]
fn a_cross_task_hold_checks_the_exact_run_again_after_release() {
    let mut core = ready_for("captured");
    let typed = |turn| Input::Turn {
        turn,
        thread: Some(T),
        text: "working task".into(),
    };
    core.handle(typed(1)).unwrap();
    let stale = prepared(&core, None);

    core.handle(typed(2)).unwrap();
    let current = core.current_run();
    assert_eq!(current, Some(RunId(11)));
    assert_eq!(
        core.submit_hold(stale.clone(), "late recognized words".into(), None),
        Err(()),
    );
    assert!(stale.cancel.load(Ordering::SeqCst));
    assert_eq!(core.current_run(), current);

    let blank = prepared(&core, None);
    assert_eq!(core.submit_hold(blank.clone(), "\n ".into(), None), Err(()));
    assert_eq!(core.submit_hold(blank, "later words".into(), None), Err(()));
    assert_eq!(core.current_run(), current);

    let aborted = prepared(&core, None);
    aborted.cancel.store(true, Ordering::SeqCst);
    assert_eq!(
        core.submit_hold(aborted, "aborted words".into(), None),
        Err(())
    );
    assert_eq!(core.current_run(), current);

    core.submit_hold(prepared(&core, None), "new task".into(), None)
        .unwrap();
    assert_eq!(core.current_run(), Some(RunId(12)));
}

fn sending(core: &mut Coordinator) -> Vec<Effect> {
    core.handle_with_screen_grant(Input::SendReady {
        key: SendKey::Build(engine_key(core, R)),
        hold: None,
    })
    .unwrap()
}

#[test]
fn new_hold_allocates_only_at_submit_with_real_origin_and_no_typed_watermark() {
    let mut core = fresh();
    let read = read(&core, None);
    assert_eq!(
        (
            core.last_thread,
            core.last_run,
            core.current_run(),
            core.turns_read
        ),
        (ThreadId(3), RunId(9), None, 0)
    );
    assert_eq!(read.snapshot.thread, None);
    assert_eq!(read.snapshot.defaults.connection, ConnectionTag(0));
    let effects = core
        .submit_hold(read.snapshot, "exact recognized words".into(), None)
        .unwrap();
    assert_eq!(
        effects[0],
        Effect::Store(StoreOp::BeginTurn {
            thread: T,
            title: Some("exact recognized words".into()),
            app: None,
            run: R,
            text: "exact recognized words".into(),
            written: true,
            screen: None,
            local_default: crate::config::DefaultIntent::Unknown,
            local: Err(crate::coordinator::model_unavailable()),
            audience: crate::coordinator::Audience::Any,
            replaced: None,
            generation: None,
        })
    );
    assert_eq!(
        effects[1],
        Effect::Control(ControlToShell::RunState {
            run: R,
            thread: T,
            phase: Phase::Thinking,
            error: None,
            origin: Some(RunOrigin::Hold {
                gesture: KEY.gesture
            }),
        })
    );
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::Store(StoreOp::BeginTurn { .. })))
            .count(),
        1
    );
    assert_eq!(core.turns_read, 0);
    let current = core.current.live().unwrap();
    assert_eq!(current.snapshot.as_ref().unwrap().origin, Origin::Task(T));
    assert_eq!(current.hold.as_ref().unwrap().selection, 12);
    assert_eq!(
        core.handle(Input::HoldPrepared {
            key: KEY,
            result: Err(())
        }),
        Err(Stale)
    );
}

#[test]
fn preparation_refuses_pending_delete_unavailable_or_cancelled_without_revival() {
    for refusal in 0..3 {
        let mut core = fresh();
        let cancel = Arc::new(AtomicBool::new(false));
        let failure = match refusal {
            0 => {
                cancel.store(true, Ordering::SeqCst);
                HoldFailure::ChoiceChanged
            }
            1 => {
                core.availability[ConnectionKind::ChatGpt] =
                    Availability::Unavailable(super::super::availability::sign_in_needed());
                HoldFailure::NoConnection
            }
            2 => {
                core.handle(Input::Delete {
                    thread: T,
                    after_turns: 0,
                    resend: false,
                })
                .unwrap();
                HoldFailure::ChoiceChanged
            }
            _ => unreachable!(),
        };
        // A task may be on a local model, so only its read says why nothing can answer.
        let thread = (failure != HoldFailure::NoConnection).then_some(T);
        assert_eq!(
            core.prepare_hold(KEY, thread, 12, defaults(), Arc::clone(&cancel)),
            Err(failure)
        );
        core.availability[ConnectionKind::ChatGpt] = Availability::Ready(Ready::fixture());
        assert_eq!(
            core.prepare_hold(KEY, None, 12, defaults(), cancel),
            Err(HoldFailure::ChoiceChanged)
        );
        assert_eq!(
            (core.last_run, core.last_thread, core.turns_read),
            (RunId(9), ThreadId(3), 0)
        );
    }
}

#[test]
fn stale_cancel_connection_pending_delete_and_unread_target_create_no_turn() {
    for refusal in 0..5 {
        let mut core = fresh();
        let mut snapshot = prepared(&core, Some(T));
        match refusal {
            0 => snapshot.cancel.store(true, Ordering::SeqCst),
            1 => snapshot.defaults.connection = ConnectionTag(2),
            2 => {
                core.handle(Input::Delete {
                    thread: T,
                    after_turns: 3,
                    resend: false,
                })
                .unwrap();
            }
            3 => snapshot.generation = None,
            4 => {
                core.availability[ConnectionKind::ChatGpt] = Availability::Ready(Ready {
                    connection: ConnectionTag(0),
                    models: Vec::new(),
                    trusted_draw: false,
                    images: Some(Vec::new()),
                });
            }
            _ => unreachable!(),
        }
        let retry = snapshot.clone();
        assert_eq!(core.submit_hold(snapshot, "words".into(), None), Err(()));
        core.availability[ConnectionKind::ChatGpt] = Availability::Ready(Ready::fixture());
        assert_eq!(
            core.submit_hold(retry, "later valid words".into(), None),
            Err(())
        );
        assert_eq!(
            (
                core.last_run,
                core.last_thread,
                core.turns_read,
                core.current_run()
            ),
            (RunId(9), ThreadId(3), 0, None)
        );
    }
}

#[test]
fn pinned_choice_survives_delayed_build_but_still_gets_the_first_catalog_check() {
    for listed in [false, true] {
        let mut core = fresh();
        core.submit_hold(prepared(&core, Some(T)), "words".into(), None)
            .unwrap();
        let effects = core.handle(Input::TurnStored { run: R }).unwrap();
        let [
            Effect::HoldStored(KEY),
            Effect::Store(StoreOp::BuildContext(build)),
        ] = effects.as_slice()
        else {
            panic!("build: {effects:?}")
        };
        assert!(!build.first, "a pinned build must not reread thread choice");
        let mut build = build.clone();
        let mut changed = defaults();
        changed.choice = Some(choice("later", Effort::Low));
        build.snapshot.get_or_insert(changed.clone());
        assert_eq!(
            build.snapshot.as_ref().unwrap().choice,
            Some(choice("captured", Effort::High))
        );
        core.handle(Input::Engines(
            kumochi_protocol::message::ConnectionKind::ChatGpt,
            Availability::Ready(Ready {
                connection: ConnectionTag(0),
                models: if listed {
                    vec![ModelInfo {
                        slug: ModelSlug::new("captured").unwrap(),
                        display_name: ModelName::new("captured model").unwrap(),
                        supported_efforts: kumochi_protocol::message::EffortSet::new([
                            kumochi_protocol::message::Effort::Low,
                        ]),
                    }]
                } else {
                    Vec::new()
                },
                trusted_draw: false,
                images: Some(vec![ModelSlug::new("captured").unwrap()]),
            }),
        ))
        .unwrap();
        let Input::ContextBuilt(mut done) = built(R, 1, &[T]) else {
            unreachable!()
        };
        done.snapshot = Some(changed);
        let effects = core.handle(Input::ContextBuilt(done)).unwrap();
        assert_eq!(
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::StartEngine { .. }))
                .count(),
            usize::from(listed)
        );
        if listed {
            assert_eq!(
                core.current
                    .live()
                    .unwrap()
                    .snapshot
                    .as_ref()
                    .unwrap()
                    .choice,
                Some(choice("captured", Effort::High))
            );
            assert_eq!(
                sending(&mut core)
                    .iter()
                    .filter(|effect| matches!(effect, Effect::Grant(_)))
                    .count(),
                1
            );
        }
    }
}

#[test]
fn cancellation_after_begin_turn_and_model_away_back_never_grant() {
    for invalidation in 0..3 {
        let mut core = fresh();
        let snapshot = prepared(&core, Some(T));
        let cancel = Arc::clone(&snapshot.cancel);
        core.submit_hold(snapshot, "words".into(), None).unwrap();
        core.handle(Input::TurnStored { run: R }).unwrap();
        core.handle(built(R, 1, &[T])).unwrap();
        let key = engine_key(&core, R);
        match invalidation {
            0 => cancel.store(true, Ordering::SeqCst),
            1 => {
                for model in ["away", "captured"] {
                    core.handle(Input::ThreadOp(ThreadOp::SetModel {
                        request: 1,
                        thread: T,
                        choice: Some(choice(model, Effort::High)),
                    }))
                    .unwrap();
                }
            }
            2 => {
                for connection in [ConnectionTag(2), ConnectionTag(0)] {
                    core.handle(Input::Engines(
                        kumochi_protocol::message::ConnectionKind::ChatGpt,
                        Availability::Ready(Ready {
                            connection,
                            ..Ready::fixture()
                        }),
                    ))
                    .unwrap();
                }
            }
            _ => unreachable!(),
        }
        assert!(cancel.load(Ordering::SeqCst));
        assert!(
            !core
                .handle(Input::SendReady {
                    key: SendKey::Build(key),
                    hold: None
                })
                .unwrap()
                .iter()
                .any(|effect| matches!(effect, Effect::Grant(_)))
        );
        assert!(
            !core
                .handle(Input::SendReady {
                    key: SendKey::Build(key),
                    hold: None
                })
                .unwrap()
                .iter()
                .any(|effect| matches!(effect, Effect::Grant(_)))
        );
    }
}

#[test]
fn explicit_cancel_matches_epoch_and_preserves_the_typed_counter() {
    let mut core = fresh();
    core.submit_hold(prepared(&core, None), "words".into(), None)
        .unwrap();
    assert_eq!(core.cancel_hold(HoldKey { epoch: 8, ..KEY }), Vec::new());
    assert_eq!(core.current_run(), Some(R));
    assert_ne!(core.cancel_hold(KEY).len(), 0);
    assert_eq!(core.current_run(), None);
    assert_eq!(core.turns_read, 0);
    assert_eq!(core.cancel_hold(KEY), Vec::new());
}

#[test]
fn hold_carriers_redact_content_and_ignore_execution_capabilities_in_equality() {
    let mut core = fresh();
    let read = read(&core, None);
    let mut other = read.clone();
    other.control = crate::recall::control::Control::new(std::time::Instant::now());
    other.snapshot.cancel = Arc::new(AtomicBool::new(true));
    assert_eq!(read, other);
    let prepared = Input::HoldPrepared {
        key: KEY,
        result: Ok(read.snapshot.clone()),
    };
    let failed = StoreOp::ReadHold(read.clone()).failed();
    assert_eq!(
        failed,
        Some(Input::HoldPrepared {
            key: KEY,
            result: Err(())
        })
    );
    let effects = core
        .submit_hold(
            read.snapshot.clone(),
            "zqx-transcript-sentinel".into(),
            None,
        )
        .unwrap();
    for debug in [
        format!("{:?}", StoreOp::ReadHold(read)),
        format!("{prepared:?}"),
        format!("{effects:?}"),
    ] {
        for marker in ["zqx-transcript-sentinel", "private-name-sentinel"] {
            crate::test_support::assert_no_preview(&debug, marker);
        }
    }
}

/// A hold's picture line for a 1280 by 720 picture.
fn hold_line() -> String {
    crate::context::screen_picture_line(1280, 720, crate::context::Attached::Hold)
        .expect("bundled picture line")
}

#[test]
fn a_held_runs_screen_goes_with_its_request_or_fails_the_run() {
    use crate::context::{InputItem, Jpeg, ModelRequest, Role, Screen, ScreenClass};
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    let user = InputItem::Message {
        role: Role::User,
        text: "words".to_owned(),
    };
    let line = |text: &str| InputItem::Message {
        role: Role::Developer,
        text: text.to_owned(),
    };
    let picture = hold_line();
    let not_ready = "The screen was not included: it wasn't ready in time.";
    let cant_see = "The screen was not included: this model can't be sent images.";
    let cases = [
        (
            Some(Screen::Picture(
                image.clone(),
                None,
                crate::context::Geometry::FIXTURE,
            )),
            ConnectionKind::ChatGpt,
            Some(vec![
                user.clone(),
                InputItem::Image(image.clone()),
                line(&picture),
            ]),
        ),
        (
            Some(Screen::PictureNotIncluded(ScreenClass::NotReady)),
            ConnectionKind::ChatGpt,
            Some(vec![user.clone(), line(not_ready)]),
        ),
        (None, ConnectionKind::ChatGpt, Some(vec![user.clone()])),
        (
            Some(Screen::Picture(
                image,
                None,
                crate::context::Geometry::FIXTURE,
            )),
            ConnectionKind::AnthropicKey,
            Some(vec![user.clone(), line(cant_see)]),
        ),
    ];
    for (screen, connection, sent) in cases {
        let mut core = fresh();
        core.handle(Input::Engines(
            kumochi_protocol::message::ConnectionKind::ChatGpt,
            Availability::Ready(Ready {
                connection: ConnectionTag(0),
                models: vec![ModelInfo {
                    slug: ModelSlug::new("captured").unwrap(),
                    display_name: ModelName::new("captured model").unwrap(),
                    supported_efforts: kumochi_protocol::message::EffortSet::new([
                        kumochi_protocol::message::Effort::Low,
                    ]),
                }],
                trusted_draw: false,
                images: Some(vec![ModelSlug::new("captured").unwrap()]),
            }),
        ))
        .unwrap();
        core.submit_hold(prepared(&core, Some(T)), "words".into(), screen)
            .unwrap();
        core.handle(Input::TurnStored { run: R }).unwrap();
        let Input::ContextBuilt(mut done) = built(R, 1, &[T]) else {
            unreachable!()
        };
        done.result = Ok(Built {
            left_out: false,
            request: ModelRequest {
                choice: Some(ModelChoice {
                    connection,
                    ..choice("captured", Effort::High)
                }),
                instructions: String::new(),
                input: vec![user.clone()],
                tools: Vec::new(),
            },
            sources: vec![T],
        });
        let effects = core.handle(Input::ContextBuilt(done)).unwrap();
        let started = effects.iter().find_map(|effect| match effect {
            Effect::StartEngine { request } => Some(request.request.input.clone()),
            _ => None,
        });
        assert_eq!(started, sent);
        if sent.is_none() {
            assert!(effects.iter().any(|effect| matches!(
                effect,
                Effect::Control(ControlToShell::RunState { error: Some(error), .. })
                    if error.key() == kumochi_protocol::message::ErrorKey::ScreenUnavailable
            )));
        }
    }
}

#[test]
fn a_held_runs_image_stays_out_of_inline_compaction_and_follows_its_turn_after() {
    use kumochi_protocol::message::EventId;

    use crate::context::{InputItem, Jpeg, ModelRequest, Role, Screen};
    use crate::coordinator::{CompactBuilt, ContextBuilt, JobAsk, Unbuilt};
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    let message = |role, text: &str| InputItem::Message {
        role,
        text: text.to_owned(),
    };
    let request = |input| ModelRequest {
        choice: Some(choice("captured", Effort::High)),
        instructions: String::new(),
        input,
        tools: Vec::new(),
    };
    let mut core = ready_for("captured");
    core.submit_hold(
        prepared(&core, Some(T)),
        "words".into(),
        Some(Screen::Picture(
            image.clone(),
            None,
            crate::context::Geometry::FIXTURE,
        )),
    )
    .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let first = engine_key(&core, R);
    let effects = core
        .handle(Input::ContextBuilt(ContextBuilt {
            key: first,
            snapshot: None,
            result: Err(Unbuilt::TooLarge { room: Some(500) }),
        }))
        .unwrap();
    assert!(matches!(
        effects[..],
        [Effect::Store(StoreOp::CompactContext(_))]
    ));
    let compacting = engine_key(&core, R);
    let summary = vec![message(Role::User, "older runs")];
    let effects = core
        .handle(Input::CompactBuilt(CompactBuilt {
            key: compacting,
            result: Ok(Some((
                JobAsk {
                    generation: Generation(5),
                    built: Built {
                        left_out: false,
                        request: request(summary.clone()),
                        sources: vec![T],
                    },
                    covers: Some((EventId(20), EventId(31))),
                },
                100,
            ))),
        }))
        .unwrap();
    assert_eq!(
        started(&effects),
        vec![summary],
        "the summary goes without the image"
    );
    core.handle(Input::SendReady {
        key: SendKey::Build(compacting),
        hold: None,
    })
    .unwrap();
    core.handle(engine(compacting, TurnEvent::TextDelta("Short".to_owned())))
        .unwrap();
    core.handle(engine(compacting, TurnEvent::Finished(Finish::Completed)))
        .unwrap();
    core.handle(Input::SummaryStored {
        owner: SendKey::Build(compacting),
        applied: true,
    })
    .unwrap();
    let rebuilt = engine_key(&core, R);
    let note = message(Role::Developer, "summary of older runs");
    let user = message(Role::User, "words");
    let effects = core
        .handle(Input::ContextBuilt(ContextBuilt {
            key: rebuilt,
            snapshot: None,
            result: Ok(Built {
                left_out: false,
                request: request(vec![note.clone(), user.clone()]),
                sources: vec![T],
            }),
        }))
        .unwrap();
    assert_eq!(
        started(&effects),
        vec![vec![
            note,
            user,
            InputItem::Image(image),
            message(Role::Developer, &hold_line()),
        ]]
    );
}

/// `key`'s build of `sources`: the user's words, on a model that can take an image.
fn screened(key: BuildKey, sources: &[ThreadId]) -> Input {
    use crate::context::{InputItem, ModelRequest, Role};
    Input::ContextBuilt(ContextBuilt {
        key,
        snapshot: None,
        result: Ok(Built {
            left_out: false,
            request: ModelRequest {
                choice: Some(choice("captured", Effort::High)),
                instructions: String::new(),
                input: vec![InputItem::Message {
                    role: Role::User,
                    text: "words".to_owned(),
                }],
                tools: Vec::new(),
            },
            sources: sources.to_vec(),
        }),
    })
}

fn told(effects: &[Effect]) -> Vec<&Effect> {
    effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::Control(ControlToShell::HoldScreen { .. }) | Effect::HoldScreen { .. }
            )
        })
        .collect()
}

fn starts(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::Store(StoreOp::BuildContext(_)) | Effect::StartEngine { .. }
            )
        })
        .count()
}

#[test]
fn a_held_turn_stores_its_screen_before_any_build_can_start() {
    use kumochi_protocol::message::HeldScreen;

    use crate::context::{Jpeg, Screen, ScreenClass};
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    let changed = HeldScreen::NotIncluded(ScreenClass::Changed);
    for (screen, held) in [
        (
            Some(Screen::PictureNotIncluded(ScreenClass::Changed)),
            Some(changed),
        ),
        (
            Some(Screen::Picture(
                image,
                None,
                crate::context::Geometry::FIXTURE,
            )),
            Some(HeldScreen::Screen),
        ),
        (
            Some(Screen::PictureNotIncluded(ScreenClass::TooLarge)),
            Some(HeldScreen::NotIncluded(ScreenClass::TooLarge)),
        ),
        (None, None),
    ] {
        let mut core = ready_for("captured");
        let effects = core
            .submit_hold(prepared(&core, Some(T)), "words".into(), screen)
            .unwrap();
        assert_eq!(
            effects[0],
            Effect::Store(StoreOp::BeginTurn {
                thread: T,
                title: None,
                app: None,
                run: R,
                text: "words".into(),
                written: true,
                screen: held,
                local_default: crate::config::DefaultIntent::Unknown,
                local: Err(crate::coordinator::model_unavailable()),
                audience: crate::coordinator::Audience::Any,
                replaced: None,
                generation: None,
            })
        );
        assert_eq!(
            starts(&effects),
            0,
            "nothing builds before the turn commits"
        );
        let effects = core.handle(Input::TurnStored { run: R }).unwrap();
        assert!(matches!(
            effects[..],
            [
                Effect::HoldStored(KEY),
                Effect::Store(StoreOp::BuildContext(_))
            ]
        ));
    }
}

fn receipts(effects: &[Effect]) -> Vec<HoldKey> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::HoldStored(key) => Some(*key),
            _ => None,
        })
        .collect()
}

#[test]
fn only_the_held_runs_stored_turn_sends_its_receipt() {
    let mut core = fresh();
    let effects = core
        .submit_hold(prepared(&core, Some(T)), "words".into(), None)
        .unwrap();
    assert_eq!(
        receipts(&effects),
        [],
        "the queued turn and Thinking aren't a receipt"
    );
    let effects = core.handle(Input::TurnStored { run: R }).unwrap();
    assert_eq!(receipts(&effects), [KEY]);

    let mut core = fresh();
    let effects = core
        .handle(Input::Turn {
            turn: 1,
            thread: Some(T),
            text: "typed words".into(),
        })
        .unwrap();
    assert_eq!(receipts(&effects), []);
    let effects = core.handle(Input::TurnStored { run: R }).unwrap();
    assert_eq!(receipts(&effects), [], "a typed turn has no hold");

    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "words".into(), None)
        .unwrap();
    let effects = core.handle(Input::StoreFailed { run: R }).unwrap();
    assert_eq!(receipts(&effects), []);
}

#[test]
fn a_held_turn_whose_write_fails_sends_nothing_and_fails_the_run() {
    use crate::context::{Jpeg, Screen};
    let mut core = ready_for("captured");
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    core.submit_hold(
        prepared(&core, Some(T)),
        "words".into(),
        Some(Screen::Picture(
            image,
            None,
            crate::context::Geometry::FIXTURE,
        )),
    )
    .unwrap();
    let effects = core.handle(Input::StoreFailed { run: R }).unwrap();
    assert_eq!(starts(&effects), 0, "{effects:?}");
    assert_eq!(told(&effects), Vec::<&Effect>::new());
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::Control(ControlToShell::RunState {
            run: R,
            phase: Phase::Failed,
            ..
        })
    )));
    assert!(
        effects.contains(&Effect::Control(ControlToShell::TurnKept {
            run: R,
            kept: false
        })),
        "its words are the shell's to give back"
    );
    assert_eq!(core.current_run(), None);
    assert_eq!(core.handle(Input::TurnStored { run: R }), Err(Stale));
}

#[test]
fn a_held_runs_screen_is_told_once_and_an_image_once_its_send_may_have_written_it() {
    use kumochi_protocol::message::{Deleted, HeldScreen};

    use crate::context::{Geometry, Jpeg, Screen, ScreenClass};
    const B: ThreadId = ThreadId(2);
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    for (screen, held, early) in [
        (
            Some(Screen::Picture(image, None, Geometry::FIXTURE)),
            Some(HeldScreen::Screen),
            false,
        ),
        (
            Some(Screen::PictureNotIncluded(ScreenClass::Changed)),
            Some(HeldScreen::NotIncluded(ScreenClass::Changed)),
            true,
        ),
        (None, None, false),
    ] {
        let mut core = ready_for("captured");
        core.submit_hold(prepared(&core, Some(T)), "words".into(), screen)
            .unwrap();
        core.handle(Input::TurnStored { run: R }).unwrap();
        let first = engine_key(&core, R);
        let effects = core.handle(screened(first, &[T, B])).unwrap();
        let expected = held.filter(|_| early).map_or_else(Vec::new, |outcome| {
            vec![Effect::Control(ControlToShell::HoldScreen {
                gesture: KEY.gesture,
                outcome,
            })]
        });
        assert_eq!(effects.len(), expected.len() + 1, "{effects:?}");
        assert_eq!(effects[..expected.len()], expected[..]);
        assert!(matches!(effects.last(), Some(Effect::StartEngine { .. })));
        core.handle(Input::Delete {
            thread: B,
            after_turns: 0,
            resend: false,
        })
        .unwrap();
        let mut later = core
            .handle(Input::SendReady {
                key: SendKey::Build(first),
                hold: None,
            })
            .unwrap();
        assert!(later.contains(&Effect::Rebuild(SendKey::Build(first))));
        later.extend(
            core.handle(Input::Deleted {
                thread: B,
                outcome: Deleted::Hidden,
                last_run: None,
            })
            .unwrap(),
        );
        let again = engine_key(&core, R);
        assert_ne!(again, first, "a new attempt");
        later.extend(core.handle(screened(again, &[T])).unwrap());
        assert_eq!(
            later
                .iter()
                .filter(|effect| matches!(effect, Effect::StartEngine { .. }))
                .count(),
            1,
            "the rebuilt request starts"
        );
        later.extend(
            core.handle_with_screen_grant(Input::SendReady {
                key: SendKey::Build(again),
                hold: None,
            })
            .unwrap(),
        );
        let lease = later
            .iter()
            .find_map(|effect| match effect {
                Effect::Grant(lease) => Some(*lease),
                _ => None,
            })
            .expect("granted");
        assert_eq!(told(&later), Vec::<&Effect>::new(), "nothing at the grant");
        let settled = core.handle(Input::SendSettled { lease }).unwrap();
        let sent: Vec<Effect> = held
            .filter(|_| !early)
            .map(|outcome| {
                [
                    Effect::HoldScreen { hold: KEY, outcome },
                    Effect::Store(StoreOp::SentScreen { run: R }),
                    Effect::EventsChanged {
                        hold: KEY,
                        thread: T,
                    },
                ]
            })
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(settled, sent, "told once");
    }
}

#[test]
fn a_held_run_that_never_starts_a_request_tells_nothing() {
    use crate::context::{Jpeg, Screen};
    let mut core = ready_for("captured");
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    let mut effects = core
        .submit_hold(
            prepared(&core, Some(T)),
            "words".into(),
            Some(Screen::Picture(
                image,
                None,
                crate::context::Geometry::FIXTURE,
            )),
        )
        .unwrap();
    effects.extend(core.handle(Input::TurnStored { run: R }).unwrap());
    let key = engine_key(&core, R);
    effects.extend(core.cancel_hold(KEY));
    assert_eq!(core.current_run(), None);
    assert_eq!(core.handle(screened(key, &[T])), Err(Stale));
    assert_eq!(told(&effects), Vec::<&Effect>::new());
}

#[test]
fn a_picture_its_route_cant_take_goes_as_model_cant_see_before_any_send() {
    use crate::context::{InputItem, Jpeg, Role, Screen, ScreenClass};
    use kumochi_protocol::message::HeldScreen;
    let mut core = ready_for("captured");
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    core.submit_hold(
        prepared(&core, Some(T)),
        "words".into(),
        Some(Screen::Picture(
            image,
            None,
            crate::context::Geometry::FIXTURE,
        )),
    )
    .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let key = engine_key(&core, R);
    let Input::ContextBuilt(mut done) = screened(key, &[T]) else {
        unreachable!()
    };
    done.result.as_mut().unwrap().request.choice = Some(ModelChoice {
        connection: ConnectionKind::AnthropicKey,
        ..choice("captured", Effort::High)
    });
    let effects = core.handle(Input::ContextBuilt(done)).unwrap();
    let started = effects.iter().find_map(|effect| match effect {
        Effect::StartEngine { request } => Some(request.request.input.clone()),
        _ => None,
    });
    assert_eq!(
        started,
        Some(vec![
            InputItem::Message {
                role: Role::User,
                text: "words".to_owned(),
            },
            InputItem::Message {
                role: Role::Developer,
                text: "The screen was not included: this model can't be sent images.".to_owned(),
            },
        ])
    );
    assert!(effects.contains(&Effect::Store(StoreOp::CantSeeScreen { run: R })));
    let cant_see = Effect::Control(ControlToShell::HoldScreen {
        gesture: KEY.gesture,
        outcome: HeldScreen::NotIncluded(ScreenClass::ModelCantSee),
    });
    assert_eq!(told(&effects), [&cant_see]);
    assert!(!effects.iter().any(|effect| matches!(
        effect,
        Effect::Control(ControlToShell::RunState { error: Some(_), .. })
    )));
}

/// `kind` under `tag`, Ready with "captured", listing `images` as taking pictures.
/// The made-up endpoint local tests record: no test connects to it.
fn endpoint() -> crate::connections::local::endpoint::LoopbackEndpoint {
    crate::connections::local::endpoint::LoopbackEndpoint::for_tests("127.0.0.1:1")
}

/// Records the local server's identity as the runtime does beside its Ready report.
fn local_arrived(core: &mut Coordinator, tag: u64) {
    core.set_local_arrival(Some(crate::coordinator::LocalArrival {
        tag,
        endpoint: endpoint(),
        model: kumochi_protocol::message::LocalModelId::new("captured").unwrap(),
        screen: false,
        served: Some(crate::coordinator::Served::plain("captured")),
    }));
}

fn local_ready(kind: ConnectionKind, tag: u64, images: &[&str]) -> Input {
    Input::Engines(
        kind,
        Availability::Ready(Ready {
            connection: ConnectionTag(tag),
            models: vec![ModelInfo {
                slug: ModelSlug::new("captured").unwrap(),
                display_name: ModelName::new("captured model").unwrap(),
                supported_efforts: None,
            }],
            trusted_draw: false,
            images: Some(
                images
                    .iter()
                    .map(|slug| ModelSlug::new(slug).unwrap())
                    .collect(),
            ),
        }),
    )
}

fn local_choice() -> ModelChoice {
    ModelChoice {
        connection: ConnectionKind::LocalChat,
        ..choice("captured", Effort::Low)
    }
}

/// A coordinator with `pictures` and the local server Ready under tag 0 listing `images`, after a
/// hold on task `T` for "captured" submitted `screen`: the effects of its submission.
fn local_hold(
    pictures: crate::coordinator::PictureRoutes,
    images: &[&str],
    screen: crate::context::Screen,
) -> (Coordinator, Vec<Effect>) {
    let mut core = fresh();
    core.set_pictures(pictures);
    core.handle(local_ready(ConnectionKind::LocalChat, 0, images))
        .unwrap();
    local_arrived(&mut core, 0);
    let StoreOp::ReadHold(read) = core
        .prepare_hold(
            KEY,
            Some(T),
            12,
            RunSnapshot {
                choice: Some(local_choice()),
                ..defaults()
            },
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
    else {
        panic!("hold read")
    };
    let mut snapshot = read.snapshot;
    snapshot.generation = Some(Generation(0));
    let submitted = core
        .submit_hold(snapshot, "words".into(), Some(screen))
        .unwrap();
    (core, submitted)
}

/// Run `R`'s build on the local route.
fn local_build(core: &Coordinator) -> Input {
    let Input::ContextBuilt(mut done) = screened(engine_key(core, R), &[T]) else {
        unreachable!()
    };
    done.result.as_mut().unwrap().request.choice = Some(local_choice());
    Input::ContextBuilt(done)
}

/// What the `BeginTurn` among `effects` tells the store of the local server.
fn local_arrival(effects: &[Effect]) -> crate::coordinator::LocalArrival {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Store(StoreOp::BeginTurn { local, .. }) => local.clone().ok(),
            _ => None,
        })
        .expect("a BeginTurn")
}

fn not_included_lines() -> Vec<crate::context::InputItem> {
    use crate::context::{InputItem, Role};
    vec![
        InputItem::Message {
            role: Role::User,
            text: "words".to_owned(),
        },
        InputItem::Message {
            role: Role::Developer,
            text: "The screen was not included: this model can't be sent images.".to_owned(),
        },
    ]
}

/// A held screen on a local route goes to its server only while the local switch is on and the
/// server's saved capabilities list its model as taking pictures, and only then may the store keep
/// its picture with the turn: a picture taken otherwise fails the turn there, as the store answers.
/// A screen that went as not included is kept and the turn goes on with its line, as on every
/// route. Mutations: leave the local switch out of `PictureRoutes::allows`, or tell the store
/// every local screen was taken for its server.
#[test]
fn a_held_screen_goes_to_a_local_server_only_while_it_takes_pictures() {
    use crate::context::{InputItem, Jpeg, Role, Screen, ScreenClass};
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    let picture = Screen::Picture(image.clone(), None, crate::context::Geometry::FIXTURE);
    let not_included = Screen::PictureNotIncluded(ScreenClass::ModelCantSee);
    for (switch, listed, screen) in [
        (true, true, picture.clone()),
        (true, false, picture.clone()),
        (false, true, picture),
        (true, false, not_included),
    ] {
        let pictured = matches!(screen, Screen::Picture(..));
        let routes = if switch {
            crate::coordinator::PictureRoutes::SHIPPED
        } else {
            crate::coordinator::PictureRoutes::new(true, true)
        };
        let images: &[&str] = if listed { &["captured"] } else { &[] };
        let (mut core, submitted) = local_hold(routes, images, screen);
        let taken = switch && listed;
        let kept = crate::coordinator::LocalArrival {
            tag: 0,
            endpoint: endpoint(),
            model: kumochi_protocol::message::LocalModelId::new("captured").unwrap(),
            screen: taken,
            served: Some(crate::coordinator::Served::plain("captured")),
        };
        let case = format!("{switch} {listed} {pictured}");
        assert_eq!(local_arrival(&submitted), kept, "{case}");
        if pictured && !taken {
            let effects = core
                .handle(Input::TurnRefused {
                    run: R,
                    reason: kumochi_protocol::message::ErrorKey::ScreenUnavailable.into(),
                })
                .unwrap();
            assert!(screen_unavailable(&effects), "{case}");
            assert_eq!(started(&effects), Vec::<Vec<InputItem>>::new(), "{case}");
            continue;
        }
        core.handle(Input::TurnStored { run: R }).unwrap();
        let input = started(&core.handle(local_build(&core)).unwrap());
        assert_eq!(input.len(), 1, "{case}: the run goes on");
        if taken {
            assert_eq!(
                input[0][..2],
                [
                    InputItem::Message {
                        role: Role::User,
                        text: "words".to_owned(),
                    },
                    InputItem::Image(image.clone())
                ]
            );
            assert!(matches!(
                &input[0][2..],
                [InputItem::Message {
                    role: Role::Developer,
                    ..
                }]
            ));
        } else {
            assert_eq!(input[0], not_included_lines(), "{case}");
        }
    }
}

/// A local task's store is told its turn's picture was taken for its server only when the picture
/// was frozen for that server, kind and tag, and its model takes pictures there now: a picture
/// frozen for another route, or for another local server, never. Mutation: drop the route's
/// equality from the coordinator's check.
#[test]
fn a_local_task_keeps_only_a_picture_frozen_for_its_own_server() {
    use crate::context::{PictureRecipient, Route};
    for (kind, tag, taken) in [
        (ConnectionKind::LocalChat, 0, true),
        (ConnectionKind::LocalChat, 1, false),
        (ConnectionKind::AnthropicKey, 0, false),
    ] {
        let mut core = fresh();
        for ready in [ConnectionKind::LocalChat, ConnectionKind::AnthropicKey] {
            core.handle(local_ready(ready, 0, &["captured"])).unwrap();
        }
        local_arrived(&mut core, 0);
        let recipient = PictureRecipient {
            route: Route {
                kind,
                tag: ConnectionTag(tag),
            },
            model: ModelSlug::new("captured").unwrap(),
        };
        let effects = core.submit_typed_picture(3, Some(T), image(), recipient);
        let kept = crate::coordinator::LocalArrival {
            tag: 0,
            endpoint: endpoint(),
            model: kumochi_protocol::message::LocalModelId::new("captured").unwrap(),
            screen: taken,
            served: Some(crate::coordinator::Served::plain("captured")),
        };
        assert_eq!(local_arrival(&effects), kept, "{kind:?} {tag}");
    }
}

/// A pictured local hold's picture never goes to a server that changed after its request
/// started: a server that stops taking pictures before the send gets the request again, its
/// screen not included, and a replacement under a new tag ends the run with nothing granted.
/// Mutation: keep the picture when its recipient stops taking it.
#[test]
fn a_pictured_local_hold_loses_its_picture_when_its_server_changes_before_the_send() {
    use crate::context::{InputItem, Jpeg, Screen};
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    for replaced in [false, true] {
        let picture = Screen::Picture(image.clone(), None, crate::context::Geometry::FIXTURE);
        let pictures = crate::coordinator::PictureRoutes::SHIPPED;
        let (mut core, _) = local_hold(pictures, &["captured"], picture);
        core.handle(Input::TurnStored { run: R }).unwrap();
        let first = engine_key(&core, R);
        let first_input = started(&core.handle(local_build(&core)).unwrap());
        assert_eq!(first_input.len(), 1);
        assert_eq!(first_input[0][1], InputItem::Image(image.clone()));
        let changed = if replaced {
            local_ready(ConnectionKind::LocalChat, 1, &["captured"])
        } else {
            local_ready(ConnectionKind::LocalChat, 0, &[])
        };
        let mut effects = core.handle(changed).unwrap();
        effects.extend(
            core.handle(Input::SendReady {
                key: SendKey::Build(first),
                hold: None,
            })
            .unwrap_or_default(),
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Grant(_))),
            "{replaced}"
        );
        if replaced {
            assert_eq!(core.current_run(), None);
            continue;
        }
        assert!(effects.contains(&Effect::Rebuild(SendKey::Build(first))));
        let again = started(&core.handle(local_build(&core)).unwrap());
        assert_eq!(again, [not_included_lines()]);
    }
}

#[test]
fn a_local_screenshot_stopped_mid_write_reports_the_revoked_grant() {
    use crate::connections::local::Failure;
    use crate::engines::{EngineFailure, Finish, TurnEvent};
    let routes = crate::coordinator::PictureRoutes::SHIPPED;
    let (mut core, _) = local_hold(routes, &["captured"], image());
    core.handle(Input::TurnStored { run: R }).unwrap();
    core.handle(local_build(&core)).unwrap();
    let lease = sending(&mut core)
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Grant(lease) => Some(lease),
            _ => None,
        })
        .expect("granted");
    let grant = core.picture_grant(lease).expect("pictured");
    let write = grant.reserve_write().expect("admitted");
    core.handle(local_ready(ConnectionKind::LocalChat, 0, &[]))
        .unwrap();
    assert!(grant.reserve_write().is_none());
    drop(write);
    let end = TurnEvent::Finished(Finish::Failed(EngineFailure::Local(Failure::Withheld)));
    let effects = core.handle(engine(engine_key(&core, R), end)).unwrap();
    assert_eq!(
        super::routes::failure(&effects),
        Some(kumochi_protocol::message::ErrorKey::ScreenPictureStopped.into())
    );
}

#[test]
fn local_vision_loss_omits_a_typed_screenshot_but_never_drops_a_chosen_file() {
    use crate::context::{PictureRecipient, Route};
    for (picture, attached) in [(image(), false), (attached_image(), true)] {
        let mut core = fresh();
        let kind = ConnectionKind::LocalChat;
        core.handle(local_ready(kind, 0, &["captured"])).unwrap();
        local_arrived(&mut core, 0);
        let mut local = core.local_arrival().unwrap().clone();
        local.served = None;
        core.set_local_arrival(Some(local));
        let recipient = PictureRecipient {
            route: Route {
                kind,
                tag: ConnectionTag(0),
            },
            model: local_choice().model,
        };
        core.submit_typed_picture(3, Some(T), picture, recipient);
        core.handle(Input::TurnStored { run: R }).unwrap();
        let key = engine_key(&core, R);
        let asked = core
            .handle(Input::ContextBuilt(ContextBuilt {
                key,
                snapshot: Some(RunSnapshot {
                    choice: Some(local_choice()),
                    ..defaults()
                }),
                result: Err(crate::coordinator::Unbuilt::Unsized),
            }))
            .unwrap();
        assert!(
            asked
                .iter()
                .any(|it| matches!(it, Effect::SizeLocal { local, .. } if local.screen))
        );
        let mut served = crate::coordinator::Served::plain("captured");
        served.vision = false;
        let effects = core
            .handle(Input::LocalSized {
                key,
                served: Ok(served),
            })
            .unwrap();
        if attached {
            assert!(image_unavailable(&effects));
            assert_eq!(
                started(&effects),
                Vec::<Vec<crate::context::InputItem>>::new()
            );
        } else {
            let send = core.handle(local_build(&core)).unwrap();
            assert_eq!(started(&send), [not_included_lines()]);
        }
    }
}

/// A coordinator whose engines are ready with `model` listed.
fn held_catalog(model: &str, effort: Effort) -> Input {
    Input::Engines(
        ConnectionKind::ChatGpt,
        Availability::Ready(Ready {
            connection: ConnectionTag(0),
            models: vec![ModelInfo {
                slug: ModelSlug::new(model).unwrap(),
                display_name: ModelName::new("captured model").unwrap(),
                supported_efforts: EffortSet::new([effort]),
            }],
            trusted_draw: false,
            images: Some(vec![ModelSlug::new(model).unwrap()]),
        }),
    )
}

fn ready_for(model: &str) -> Coordinator {
    let mut core = fresh();
    core.handle(held_catalog(model, Effort::Low)).unwrap();
    core
}

#[test]
fn a_held_chatgpt_turn_checks_its_catalog_only_until_the_first_grant() {
    for granted in [false, true] {
        let mut core = ready_for("captured");
        core.submit_hold(prepared(&core, Some(T)), "words".into(), None)
            .unwrap();
        core.handle(Input::TurnStored { run: R }).unwrap();
        let build = engine_key(&core, R);
        core.handle(screened(build, &[T])).unwrap();
        let ask = || Input::SendReady {
            key: SendKey::Build(build),
            hold: None,
        };
        if granted {
            let effects = core.handle(ask()).unwrap();
            let [Effect::Grant(lease), ..] = effects.as_slice() else {
                panic!("the first request is granted")
            };
            core.handle(Input::SendSettled { lease: *lease }).unwrap();
        }
        core.handle(held_catalog("different", Effort::Low)).unwrap();
        let effects = core.handle(ask()).unwrap();
        assert_eq!(
            super::routes::failure(&effects),
            (!granted).then(crate::coordinator::availability::model_unavailable)
        );
        assert_eq!(
            effects.iter().any(|e| matches!(e, Effect::Grant(_))),
            granted
        );
    }
}

#[test]
fn held_round_one_reentry_keeps_its_granted_effort_and_raw_fence() {
    const B: ThreadId = ThreadId(2);
    let mut core = ready_for("captured");
    let hold = prepared(&core, Some(T));
    assert_eq!(hold.defaults.choice, Some(choice("captured", Effort::High)));
    core.submit_hold(hold, "words".into(), None).unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let first = engine_key(&core, R);
    let body = |effects: &[Effect]| {
        let request = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::StartEngine { request } => Some(&request.request),
                _ => None,
            })
            .expect("an eligible request starts");
        crate::engines::responses::body(request).unwrap()
    };
    let started = core.handle(screened(first, &[T, B])).unwrap();
    assert_eq!(body(&started)["reasoning"]["effort"], "low");
    let Input::Engines(kind, Availability::Ready(mut refreshed)) =
        held_catalog("captured", Effort::Medium)
    else {
        unreachable!()
    };
    refreshed.models[0].supported_efforts = EffortSet::new([Effort::Low, Effort::Medium]);
    core.handle(Input::Engines(kind, Availability::Ready(refreshed)))
        .unwrap();
    core.handle(Input::Delete {
        thread: B,
        after_turns: 0,
        resend: false,
    })
    .unwrap();
    assert!(
        core.handle(Input::SendReady {
            key: SendKey::Build(first),
            hold: None,
        })
        .unwrap()
        .contains(&Effect::Rebuild(SendKey::Build(first)))
    );
    let effects = core
        .handle(Input::Deleted {
            thread: B,
            outcome: kumochi_protocol::message::Deleted::Hidden,
            last_run: None,
        })
        .unwrap();
    let rebuild = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Store(StoreOp::BuildContext(rebuild)) => Some(rebuild),
            _ => None,
        })
        .expect("the deleted source is rebuilt");
    assert_ne!(rebuild.key, first);
    assert_eq!(rebuild.key.round, 1);
    assert_eq!(
        rebuild.snapshot.as_ref().unwrap().choice,
        Some(choice("captured", Effort::Low)),
    );
    let restarted = core.handle(screened(rebuild.key, &[T])).unwrap();
    let body = body(&restarted);
    assert_eq!(body["model"], "captured");
    assert_eq!(body["reasoning"]["effort"], "low");
    let granted = core
        .handle(Input::SendReady {
            key: SendKey::Build(rebuild.key),
            hold: None,
        })
        .unwrap();
    assert!(granted.iter().any(|effect| matches!(
        effect, Effect::Grant(lease) if lease.key == SendKey::Build(rebuild.key)
    )));
}

/// The inputs of every engine start in `effects`.
fn started(effects: &[Effect]) -> Vec<Vec<crate::context::InputItem>> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::StartEngine { request } => Some(request.request.input.clone()),
            _ => None,
        })
        .collect()
}

fn image() -> crate::context::Screen {
    crate::context::Screen::Picture(
        crate::context::Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap(),
        None,
        crate::context::Geometry::FIXTURE,
    )
}

/// The runs whose screen `effects` mark withdrawn.
fn withdrawals(effects: &[Effect]) -> Vec<RunId> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Store(
                StoreOp::WithdrawScreen { run }
                | StoreOp::RepairScreen {
                    run,
                    correction: crate::store::UnsentScreen::Withdrawn,
                },
            ) => Some(*run),
            _ => None,
        })
        .collect()
}

/// The runs whose stored screen `effects` clear because no request carried it.
fn forgotten(effects: &[Effect]) -> Vec<RunId> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Store(
                StoreOp::RepairScreen {
                    run,
                    correction: crate::store::UnsentScreen::Unsent,
                }
                | StoreOp::EndRun {
                    run,
                    screen: Some(crate::store::UnsentScreen::Unsent),
                    ..
                },
            ) => Some(*run),
            _ => None,
        })
        .collect()
}

/// Ends the current run R: 0 the user's cancel, 1 a Stop, 2 its turn's failed store write, 3 its
/// engine failing once a request has started, 4 its model connection failing, 5 its body refused
/// as too large, or 6 no bearer for its connection.
fn ended(core: &mut Coordinator, how: usize) -> Vec<Effect> {
    use crate::engines::{EngineFailure, Finish};
    match how {
        0 => core.cancel_hold(KEY),
        1 => core
            .handle(Input::Stop {
                run: R,
                revealed: Vec::new(),
            })
            .expect("current"),
        3 => core
            .handle(engine(
                engine_key(core, R),
                TurnEvent::Finished(Finish::Failed(EngineFailure::Provider)),
            ))
            .expect("current"),
        4 => core
            .handle(engine(
                engine_key(core, R),
                TurnEvent::Finished(Finish::Failed(EngineFailure::Stream(
                    crate::connections::model::error::Failure::Transport,
                ))),
            ))
            .expect("current"),
        5 => core
            .handle(engine(
                engine_key(core, R),
                TurnEvent::Finished(Finish::Failed(EngineFailure::Stream(
                    crate::connections::model::error::Failure::Request,
                ))),
            ))
            .expect("current"),
        6 => core
            .handle(engine(
                engine_key(core, R),
                TurnEvent::Finished(Finish::Failed(EngineFailure::Access(None))),
            ))
            .expect("current"),
        _ => core.handle(Input::StoreFailed { run: R }).expect("current"),
    }
}

#[test]
fn a_run_that_ends_before_its_first_request_stores_no_picture() {
    use crate::context::{Jpeg, Screen, ScreenClass};
    let picture = || {
        Screen::Picture(
            Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap(),
            None,
            crate::context::Geometry::FIXTURE,
        )
    };
    for how in 0..3 {
        for (screen, cleared) in [
            (picture(), vec![R]),
            (Screen::PictureNotIncluded(ScreenClass::Changed), vec![]),
        ] {
            let mut core = ready_for("captured");
            core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(screen))
                .unwrap();
            if how != 2 {
                core.handle(Input::TurnStored { run: R }).unwrap();
            }
            let effects = ended(&mut core, how);
            assert_eq!(core.current_run(), None, "{how}");
            assert_eq!(
                forgotten(&effects),
                if how == 2 { vec![] } else { cleared },
                "{how}"
            );
        }
    }
}

#[test]
fn a_run_whose_first_send_was_granted_keeps_its_picture_however_it_ends() {
    for how in [0, 1, 3, 4] {
        let mut core = ready_for("captured");
        core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(image()))
            .unwrap();
        core.handle(Input::TurnStored { run: R }).unwrap();
        let first = engine_key(&core, R);
        assert_eq!(starts(&core.handle(screened(first, &[T])).unwrap()), 1);
        assert!(
            sending(&mut core)
                .iter()
                .any(|effect| matches!(effect, Effect::Grant(_)))
        );
        let effects = ended(&mut core, how);
        assert_eq!(core.current_run(), None, "{how}");
        assert_eq!(forgotten(&effects), [], "{how}");
    }
}

#[test]
fn turning_showing_the_screen_off_before_the_first_request_records_the_turn_withdrawn() {
    use crate::context::{Screen, ScreenClass};
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(image()))
        .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    assert_eq!(
        withdrawals(&core.handle(Input::ShowScreenOff).unwrap()),
        [R]
    );
    assert!(matches!(core.current_screen(), Some(Screen::Withdrawn)));
    assert_eq!(
        withdrawals(&core.handle(Input::ShowScreenOff).unwrap()),
        [],
        "written once"
    );

    let mut core = ready_for("captured");
    let closed = Screen::PictureNotIncluded(ScreenClass::Changed);
    core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(closed))
        .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    assert_eq!(withdrawals(&core.handle(Input::ShowScreenOff).unwrap()), []);
    assert!(matches!(
        core.current_screen(),
        Some(Screen::PictureNotIncluded(ScreenClass::Changed))
    ));
}

#[test]
fn a_turn_still_queued_behind_an_older_run_is_stored_withdrawn() {
    use kumochi_protocol::message::HeldScreen;
    const NEXT: RunId = RunId(R.0 + 1);
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "first".into(), None)
        .unwrap();
    let queued = core
        .submit_hold(prepared(&core, Some(T)), "second".into(), Some(image()))
        .unwrap();
    assert!(
        !queued
            .iter()
            .any(|effect| matches!(effect, Effect::Store(StoreOp::BeginTurn { .. }))),
        "{queued:?}"
    );
    assert_eq!(withdrawals(&core.handle(Input::ShowScreenOff).unwrap()), []);
    let effects = core.handle(Input::TurnStored { run: R }).unwrap();
    assert!(
        effects.contains(&Effect::Store(StoreOp::BeginTurn {
            thread: T,
            title: None,
            app: None,
            run: NEXT,
            text: "second".into(),
            written: true,
            screen: Some(HeldScreen::Withdrawn),
            local_default: crate::config::DefaultIntent::Unknown,
            local: Err(crate::coordinator::model_unavailable()),
            audience: crate::coordinator::Audience::Any,
            replaced: Some(kumochi_protocol::message::WorkingTask { thread: T, run: R }),
            generation: None,
        })),
        "{effects:?}"
    );
}

#[test]
fn a_turn_still_queued_when_its_run_ends_is_stored_with_no_picture() {
    use kumochi_protocol::message::HeldScreen;

    const NEXT: RunId = RunId(R.0 + 1);
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "first".into(), None)
        .unwrap();
    core.submit_hold(prepared(&core, Some(T)), "second".into(), Some(image()))
        .unwrap();
    let stopped = core
        .handle(Input::Stop {
            run: NEXT,
            revealed: Vec::new(),
        })
        .unwrap();
    assert_eq!(forgotten(&stopped), []);
    let effects = core.handle(Input::TurnStored { run: R }).unwrap();
    assert!(
        effects.contains(&Effect::Store(StoreOp::BeginTurn {
            thread: T,
            title: None,
            app: None,
            run: NEXT,
            text: "second".into(),
            written: true,
            screen: Some(HeldScreen::Unsent),
            local_default: crate::config::DefaultIntent::Unknown,
            local: Err(crate::coordinator::model_unavailable()),
            audience: crate::coordinator::Audience::Any,
            replaced: Some(kumochi_protocol::message::WorkingTask { thread: T, run: R }),
            generation: None,
        })),
        "{effects:?}"
    );
}

#[test]
fn turning_showing_the_screen_off_after_the_first_granted_send_keeps_the_turn_attached() {
    use crate::context::Screen;
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(image()))
        .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let first = engine_key(&core, R);
    assert_eq!(starts(&core.handle(screened(first, &[T])).unwrap()), 1);
    assert!(
        sending(&mut core)
            .iter()
            .any(|effect| matches!(effect, Effect::Grant(_)))
    );
    assert_eq!(withdrawals(&core.handle(Input::ShowScreenOff).unwrap()), []);
    assert!(
        matches!(core.current_screen(), Some(Screen::Withdrawn)),
        "the image still drops"
    );
}

#[test]
fn a_started_requests_send_is_refused_once_showing_the_screen_is_off() {
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(image()))
        .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let first = engine_key(&core, R);
    assert_eq!(starts(&core.handle(screened(first, &[T])).unwrap()), 1);
    let mut effects = core.handle(Input::ShowScreenOff).unwrap();
    effects.extend(
        core.handle(Input::SendReady {
            key: SendKey::Build(first),
            hold: None,
        })
        .unwrap(),
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Grant(_))),
        "{effects:?}"
    );
    assert!(effects.contains(&Effect::Rebuild(SendKey::Build(first))));
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::Control(ControlToShell::RunState { run: R, error: Some(error), .. })
            if error.key() == kumochi_protocol::message::ErrorKey::ScreenUnavailable
    )));
    assert_eq!(
        withdrawals(&effects),
        [R],
        "no send was granted, so the turn says withdrawn"
    );
    assert_eq!(told(&effects), Vec::<&Effect>::new());
    assert_eq!(core.current_run(), None);
}

#[test]
fn a_run_still_ending_has_its_image_withdrawn_too() {
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(image()))
        .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    core.cancel_hold(KEY);
    assert_eq!(core.current_run(), None);
    assert_eq!(
        withdrawals(&core.handle(Input::ShowScreenOff).unwrap()),
        [R]
    );
}

#[test]
fn a_withdrawn_run_fails_with_screen_unavailable_before_any_request() {
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(image()))
        .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let key = engine_key(&core, R);
    let mut effects = core.handle(Input::ShowScreenOff).unwrap();
    effects.extend(core.handle(screened(key, &[T])).unwrap());
    assert_eq!(starts(&effects), 0, "{effects:?}");
    assert_eq!(told(&effects), Vec::<&Effect>::new());
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::Control(ControlToShell::RunState { run: R, error: Some(error), .. })
            if error.key() == kumochi_protocol::message::ErrorKey::ScreenUnavailable
    )));
    assert_eq!(core.current_run(), None);
}

#[test]
fn only_a_screen_hold_s_picture_makes_a_run_store_its_items_without_boxes() {
    use crate::context::{Jpeg, Screen, ScreenClass};
    let image = Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    for (screen, pictured) in [
        (
            Some(Screen::PictureNotIncluded(ScreenClass::Changed)),
            false,
        ),
        (
            Some(Screen::Picture(
                image,
                None,
                crate::context::Geometry::FIXTURE,
            )),
            true,
        ),
        (
            Some(Screen::PictureNotIncluded(ScreenClass::TooLarge)),
            false,
        ),
        (None, false),
    ] {
        let mut core = ready_for("captured");
        core.submit_hold(prepared(&core, Some(T)), "words".into(), screen)
            .unwrap();
        assert_eq!(core.current.live().expect("run").pictured, pictured);
    }
}

/// A request admitted but never granted its send, such as one whose body was refused as too large
/// or whose sign-in couldn't be read, sent nothing of the hold's screen.
#[test]
fn a_run_admitted_but_never_granted_a_send_stores_no_picture_and_tells_nothing() {
    use crate::context::{Jpeg, Screen};
    let picture = || {
        Screen::Picture(
            Jpeg::new(vec![0xFF, 0xD8, 0xFF, 0xD9]).unwrap(),
            None,
            crate::context::Geometry::FIXTURE,
        )
    };
    for how in [0, 1, 3, 5, 6] {
        for screen in [image(), picture()] {
            let mut core = ready_for("captured");
            core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(screen))
                .unwrap();
            core.handle(Input::TurnStored { run: R }).unwrap();
            let first = engine_key(&core, R);
            let admitted = core.handle(screened(first, &[T])).unwrap();
            assert_eq!(starts(&admitted), 1);
            let effects = ended(&mut core, how);
            assert_eq!(core.current_run(), None, "{how}");
            assert_eq!(forgotten(&effects), [R], "{how}");
            assert_eq!(told(&admitted), Vec::<&Effect>::new(), "{how}");
            assert_eq!(told(&effects), Vec::<&Effect>::new(), "{how}");
        }
    }
}

/// An inline compaction's request holds only text, so its grant leaves the image untold: a Stop
/// then clears the stored picture, sharing turned off records it withdrawn, and the image's own
/// send afterwards tells once it may have written it.
#[test]
fn an_inline_compaction_s_grant_leaves_a_held_image_untold() {
    use kumochi_protocol::message::{EventId, HeldScreen};

    use crate::coordinator::{CompactBuilt, JobAsk, Unbuilt};
    for after in ["a stop", "sharing off", "the image's send"] {
        let mut core = ready_for("captured");
        core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(image()))
            .unwrap();
        core.handle(Input::TurnStored { run: R }).unwrap();
        let first = engine_key(&core, R);
        core.handle(Input::ContextBuilt(ContextBuilt {
            key: first,
            snapshot: None,
            result: Err(Unbuilt::TooLarge { room: Some(500) }),
        }))
        .unwrap();
        let compaction = engine_key(&core, R);
        let started = core
            .handle(Input::CompactBuilt(CompactBuilt {
                key: compaction,
                result: Ok(Some((
                    JobAsk {
                        generation: Generation(5),
                        built: crate::context::Built {
                            left_out: false,
                            request: request(),
                            sources: vec![T],
                        },
                        covers: Some((EventId(20), EventId(31))),
                    },
                    100,
                ))),
            }))
            .unwrap();
        assert_eq!(starts(&started), 1, "{after}");
        let granted = core
            .handle(Input::SendReady {
                key: SendKey::Build(compaction),
                hold: None,
            })
            .unwrap();
        assert!(
            granted
                .iter()
                .any(|effect| matches!(effect, Effect::Grant(_))),
            "{after}"
        );
        assert_eq!(told(&granted), Vec::<&Effect>::new(), "{after}");
        match after {
            "a stop" => {
                let effects = ended(&mut core, 1);
                assert_eq!(forgotten(&effects), [R]);
                assert_eq!(told(&effects), Vec::<&Effect>::new());
            }
            "sharing off" => assert_eq!(
                withdrawals(&core.handle(Input::ShowScreenOff).unwrap()),
                [R]
            ),
            _ => {
                core.handle(engine(compaction, TurnEvent::TextDelta("Short".to_owned())))
                    .unwrap();
                core.handle(engine(compaction, TurnEvent::Finished(Finish::Completed)))
                    .unwrap();
                core.handle(Input::SummaryStored {
                    owner: SendKey::Build(compaction),
                    applied: true,
                })
                .unwrap();
                let built = engine_key(&core, R);
                assert_ne!(built, compaction);
                assert_eq!(starts(&core.handle(screened(built, &[T])).unwrap()), 1);
                let granted = sending(&mut core);
                assert_eq!(told(&granted), Vec::<&Effect>::new());
                let lease = granted
                    .iter()
                    .find_map(|effect| match effect {
                        Effect::Grant(lease) => Some(*lease),
                        _ => None,
                    })
                    .expect("granted");
                assert_eq!(
                    core.handle(Input::SendSettled { lease }).unwrap(),
                    [
                        Effect::HoldScreen {
                            hold: KEY,
                            outcome: HeldScreen::Screen,
                        },
                        Effect::Store(StoreOp::SentScreen { run: R }),
                        Effect::EventsChanged {
                            hold: KEY,
                            thread: T,
                        },
                    ]
                );
            }
        }
    }
}

#[path = "interruption_tests.rs"]
mod interruptions;
#[path = "screen_sent_tests.rs"]
mod sent;

#[test]
fn turning_showing_the_screen_off_before_any_send_is_granted_records_the_turn_withdrawn() {
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(image()))
        .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let first = engine_key(&core, R);
    assert_eq!(starts(&core.handle(screened(first, &[T])).unwrap()), 1);
    assert_eq!(
        withdrawals(&core.handle(Input::ShowScreenOff).unwrap()),
        [R]
    );
}

/// A `SetModel` that cancels a held run fails its bound launch's gate in that same transition.
/// A Clear does the same, and its failed write revives nothing.
#[test]
fn a_set_model_that_cancels_a_held_run_fails_its_launchs_gate_at_once() {
    for write in [Some(choice("away", Effort::High)), None] {
        set_model_fails_the_gate(write);
    }
}

fn set_model_fails_the_gate(write: Option<kumochi_protocol::message::ModelChoice>) {
    let mut core = fresh();
    let snapshot = prepared(&core, Some(T));
    core.submit_hold(snapshot, "words".into(), None).unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    core.handle(built(R, 1, &[T])).unwrap();
    let gate = crate::engines::claude_code::audit::AuditGate::new();
    gate.pass();
    let bind = crate::engines::claude_code::launch::Bind {
        build: engine_key(&core, R),
        launch: crate::bridge::LaunchId(1),
        offer: crate::engines::claude_code::launch::Offer::for_tests(Origin::Task(T), Vec::new()),
        until: std::time::Instant::now() + std::time::Duration::from_secs(60),
        reply: tokio::sync::oneshot::channel().0,
    };
    assert!(core.mcp_bound(&bind, T, gate.clone()).is_some());
    core.handle(Input::ThreadOp(ThreadOp::SetModel {
        request: 1,
        thread: T,
        choice: write,
    }))
    .unwrap();
    assert!(!gate.may_call());
    core.handle(Input::ModelSet {
        session: core.model_session(),
        request: 1,
        thread: T,
        result: kumochi_protocol::message::ChoiceRead::Failed,
    })
    .unwrap();
    assert!(!gate.may_call(), "a failed write doesn't reopen the gate");
}

/// `ready_for`'s first build of a typed run: the thread's choice, read as the build began.
fn typed_build(core: &Coordinator) -> Input {
    let Input::ContextBuilt(mut done) = screened(engine_key(core, R), &[T]) else {
        unreachable!()
    };
    done.snapshot = Some(RunSnapshot {
        connection: ConnectionTag(0),
        ..defaults()
    });
    Input::ContextBuilt(done)
}

/// Whether `effects` fail run `R` with `ScreenUnavailable`.
fn screen_unavailable(effects: &[Effect]) -> bool {
    effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::Control(ControlToShell::RunState { run: R, error: Some(error), .. })
                if error.key() == kumochi_protocol::message::ErrorKey::ScreenUnavailable
        )
    })
}

/// A picture names where it came from: a hold's is told to that hold's gesture, once, and a typed
/// turn's goes to its first request with no hold to tell.
#[test]
fn a_picture_is_told_only_to_the_hold_it_came_from() {
    use kumochi_protocol::message::HeldScreen;

    use crate::context::{PictureRecipient, Route, Screen, ScreenClass};
    let closed = || Screen::PictureNotIncluded(ScreenClass::Changed);
    let mut core = ready_for("captured");
    core.submit_hold(prepared(&core, Some(T)), "words".into(), Some(closed()))
        .unwrap();
    let mut effects = core.handle(Input::TurnStored { run: R }).unwrap();
    effects.extend(core.handle(screened(engine_key(&core, R), &[T])).unwrap());
    let to_hold = Effect::Control(ControlToShell::HoldScreen {
        gesture: GestureId(11),
        outcome: HeldScreen::NotIncluded(ScreenClass::Changed),
    });
    assert_eq!(told(&effects), [&to_hold]);
    assert_eq!(started(&effects).len(), 1);

    let mut core = ready_for("captured");
    let recipient = PictureRecipient {
        route: Route::chatgpt(0),
        model: ModelSlug::new("captured").unwrap(),
    };
    let mut effects = core.submit_typed_picture(3, Some(T), closed(), recipient);
    effects.extend(core.handle(Input::TurnStored { run: R }).unwrap());
    effects.extend(core.handle(typed_build(&core)).unwrap());
    assert_eq!(told(&effects), Vec::<&Effect>::new());
    assert_eq!(started(&effects).len(), 1);
    assert_eq!(core.current_run(), Some(R));
}

/// A picture goes only to the recipient frozen with it, the account included: the same model on
/// another `ChatGPT` sign-in, or another model on the same one, is another recipient, so the run
/// fails before any request starts.
#[test]
fn a_picture_goes_only_to_the_account_frozen_with_it() {
    use crate::context::{PictureRecipient, Route};
    for (tag, model, sends) in [
        (0, "captured", true),
        (1, "captured", false),
        (0, "other", false),
    ] {
        let mut core = ready_for("captured");
        let recipient = PictureRecipient {
            route: Route::chatgpt(tag),
            model: ModelSlug::new(model).unwrap(),
        };
        core.submit_typed_picture(3, Some(T), image(), recipient);
        core.handle(Input::TurnStored { run: R }).unwrap();
        let effects = core.handle(typed_build(&core)).unwrap();
        let engines = effects
            .iter()
            .filter(|effect| matches!(effect, Effect::StartEngine { .. }))
            .count();
        assert_eq!(engines, usize::from(sends), "{tag} {model}");
        assert_eq!(screen_unavailable(&effects), !sends, "{tag} {model}");
        assert_eq!(core.current_run(), sends.then_some(R), "{tag} {model}");
    }
}

/// Signed out and in as someone else while the shell still holds the old catalog's image answer:
/// a picture for the new sign-in goes nowhere until its own listing says the model takes one,
/// and the answer the shell hears with the catalog is unknown meanwhile. Mutation: keep the old
/// sign-in's image fact across the change.
#[test]
fn a_new_sign_in_takes_no_picture_on_the_old_catalogs_answer() {
    use crate::context::{PictureRecipient, Route};
    let mut core = ready_for("captured");
    let Input::Engines(kind, Availability::Ready(mut other)) =
        held_catalog("captured", Effort::Low)
    else {
        unreachable!()
    };
    core.handle(Input::Engines(
        kind,
        Availability::Unavailable(crate::coordinator::availability::sign_in_needed()),
    ))
    .unwrap();
    other.connection = ConnectionTag(1);
    other.images = None;
    let catalog = other.models.clone();
    core.handle(Input::Engines(kind, Availability::Ready(other)))
        .unwrap();
    assert_eq!(core.image_models(kind, &catalog), None);
    let recipient = PictureRecipient {
        route: Route::chatgpt(1),
        model: ModelSlug::new("captured").unwrap(),
    };
    core.submit_typed_picture(3, Some(T), image(), recipient);
    core.handle(Input::TurnStored { run: R }).unwrap();
    let effects = core.handle(typed_build(&core)).unwrap();
    assert_eq!(started(&effects).len(), 0);
    assert!(screen_unavailable(&effects));
    assert_eq!(core.current_run(), None);
}

/// A typed picture whose frozen model stops taking pictures before any send wrote it is lost for
/// good: when the catalog takes it again, the run fails rather than going without it, and its Try
/// again starts a run with no screenshot (D1). Mutation: strip the unsent typed picture instead.
#[test]
fn a_typed_picture_lost_to_its_recipient_stays_lost() {
    use kumochi_protocol::message::{EventId, RepeatHow};

    use crate::context::{PictureRecipient, Route};
    let mut core = ready_for("captured");
    let recipient = PictureRecipient {
        route: Route::chatgpt(0),
        model: ModelSlug::new("captured").unwrap(),
    };
    core.submit_typed_picture(3, Some(T), image(), recipient);
    core.handle(Input::TurnStored { run: R }).unwrap();
    let Input::Engines(kind, Availability::Ready(mut blind)) =
        held_catalog("captured", Effort::Low)
    else {
        unreachable!()
    };
    blind.images = Some(Vec::new());
    core.handle(Input::Engines(kind, Availability::Ready(blind)))
        .unwrap();
    core.handle(held_catalog("captured", Effort::Low)).unwrap();
    let effects = core.handle(typed_build(&core)).unwrap();
    assert_eq!(started(&effects).len(), 0);
    assert!(screen_unavailable(&effects));
    assert_eq!(core.current_run(), None);
    core.handle(Input::Repeat {
        turn: 4,
        thread: T,
        event: EventId(5),
        how: RepeatHow::TryAgain,
        working: None,
        sent_on: None,
    })
    .unwrap();
    assert!(core.current_run().is_some());
    assert!(core.current_screen().is_none());
}

/// A typed picture whose model stops taking pictures after its build was admitted, but before
/// any send was granted, fails its run at the send rather than going without it (D1); a hold's
/// would go on as not included. Mutation: strip the typed picture at the send.
#[test]
fn a_typed_picture_lost_at_its_send_fails_the_run() {
    use crate::context::{PictureRecipient, Route};
    let mut core = ready_for("captured");
    let recipient = PictureRecipient {
        route: Route::chatgpt(0),
        model: ModelSlug::new("captured").unwrap(),
    };
    core.submit_typed_picture(3, Some(T), image(), recipient);
    core.handle(Input::TurnStored { run: R }).unwrap();
    let first = engine_key(&core, R);
    assert_eq!(starts(&core.handle(typed_build(&core)).unwrap()), 1);
    let Input::Engines(kind, Availability::Ready(mut blind)) =
        held_catalog("captured", Effort::Low)
    else {
        unreachable!()
    };
    blind.images = Some(Vec::new());
    core.handle(Input::Engines(kind, Availability::Ready(blind)))
        .unwrap();
    let effects = core
        .handle(Input::SendReady {
            key: SendKey::Build(first),
            hold: None,
        })
        .unwrap();
    assert!(screen_unavailable(&effects), "{effects:?}");
    assert_eq!(starts(&effects), 0);
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            Effect::Grant(_) | Effect::Store(StoreOp::CantSeeScreen { .. })
        )),
        "{effects:?}"
    );
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::Store(StoreOp::EndRun {
                run: R,
                end: crate::store::RunEnd::Failed(crate::store::Failure::Connection(
                    kumochi_protocol::message::HistoryFailure {
                        cause: kumochi_protocol::message::HistoryFailureCause::Refused,
                        delivery: kumochi_protocol::message::DeliveryProof::NotSent,
                    }
                )),
                screen: Some(crate::store::UnsentScreen::Unsent),
                ..
            })
        )),
        "saved as not sent, with its picture unsent: {effects:?}"
    );
    assert_eq!(core.current_run(), None);
}

/// Words sent with a picture for the model on this computer are only for it, so a switch to a cloud
/// model that reaches the store first refuses them too. Mutation: give them to any model.
#[test]
fn a_local_pictures_words_are_only_for_the_local_model() {
    use crate::coordinator::Audience;
    for (kind, only) in [
        (ConnectionKind::LocalChat, Audience::Local),
        (ConnectionKind::ChatGpt, Audience::Any),
    ] {
        let mut core = ready_for("captured");
        let mut picture = typed_picture(&core, Some(T));
        picture.recipient.route.kind = kind;
        let effects = core.handle(Input::TypedPicture(Box::new(picture))).unwrap();
        let begun = effects.iter().find_map(|effect| match effect {
            Effect::Store(StoreOp::BeginTurn { audience, .. }) => Some(audience),
            _ => None,
        });
        assert_eq!(begun, Some(&only), "{kind:?}");
    }
}

/// Typed turn 3's sealed picture on `thread`, read on `captured` as the store would.
fn typed_picture(core: &Coordinator, thread: Option<ThreadId>) -> super::super::TypedPicture {
    let key = super::super::TypedKey { epoch: 0, turn: 3 };
    let Some(StoreOp::ReadTyped(read)) = core.prepare_typed(key, thread, defaults()) else {
        panic!("no typed read");
    };
    let mut snapshot = read.snapshot;
    snapshot.defaults.choice = Some(choice("captured", Effort::Low));
    snapshot.generation = thread.map(|_| Generation(5));
    let recipient = core.typed_recipient(&snapshot).expect("a recipient");
    super::super::TypedPicture {
        snapshot,
        text: "words".into(),
        screen: image(),
        recipient,
        picked: super::super::Picked::Screen,
        sent_on: None,
    }
}

/// A picture sent before "Use the default" was pressed can arrive after it. While that change waits
/// for an earlier turn, the picture's model is still read, and its run keeps the one it was sent to.
/// Mutation: refuse the read, or start the run on the default.
#[test]
fn a_picture_sent_before_a_waiting_model_change_keeps_its_model() {
    let mut core = ready_for("captured");
    core.set_local_arrival(Some(super::availability::local_server()));
    core.handle(Input::Turn {
        turn: 1,
        thread: Some(T),
        text: "before".into(),
    })
    .unwrap();
    core.handle(Input::TurnStored { run: R }).unwrap();
    let change = core.handle(Input::ThreadOp(ThreadOp::SetModel {
        request: 1,
        thread: T,
        choice: None,
    }));
    assert_eq!(change, Ok(Vec::new()), "it waits for the first message");
    let picture = typed_picture(&core, Some(T));
    core.handle(Input::TypedPicture(Box::new(picture))).unwrap();
    let run = core.current_run().expect("the picture's run");
    let sent = core.default_of(run).expect("the model it was sent under");
    assert_eq!(sent.choice(), Some(&choice("captured", Effort::Low)));
}

/// A typed turn's picture starts its run on the sign-ins its read saw, and its turn is written
/// only while its thread keeps the generation the read saw. Mutation, one each: take the sign-ins
/// now, or drop the generation.
#[test]
fn a_typed_picture_starts_its_run_as_its_read_saw_it() {
    let mut core = ready_for("captured");
    let picture = typed_picture(&core, Some(T));
    core.handle(Input::Engines(
        ConnectionKind::LocalChat,
        Availability::Ready(Ready {
            connection: ConnectionTag(9),
            models: Vec::new(),
            trusted_draw: false,
            images: Some(Vec::new()),
        }),
    ))
    .unwrap();
    let effects = core.handle(Input::TypedPicture(Box::new(picture))).unwrap();
    let begun = effects.iter().find_map(|effect| match effect {
        Effect::Store(StoreOp::BeginTurn {
            local,
            generation,
            screen,
            ..
        }) => Some((local.clone(), *generation, screen.is_some())),
        _ => None,
    });
    assert_eq!(
        begun,
        Some((
            Err(kumochi_protocol::message::ErrorKey::LocalNotAnswering.into()),
            Some(Generation(5)),
            true
        ))
    );
    assert!(matches!(
        core.current_screen(),
        Some(crate::context::Screen::Picture(..))
    ));
}

/// A typed picture whose thread is being deleted, whose read is inconsistent, or whose recipient
/// signed in again since its read is refused, and its turn with it. Mutation, one each: drop the
/// turn's admission, the read's consistency, or the recipient's check.
#[test]
fn a_typed_picture_checked_again_at_its_turn_is_refused() {
    type Moved = fn(&mut Coordinator, &mut super::super::TypedPicture);
    let cases: [Moved; 3] = [
        |core, _| {
            core.handle(Input::Delete {
                thread: T,
                after_turns: 0,
                resend: false,
            })
            .unwrap();
        },
        |_, picture| picture.snapshot.generation = None,
        |core, _| {
            let Input::Engines(kind, Availability::Ready(mut ready)) =
                held_catalog("captured", Effort::Low)
            else {
                unreachable!()
            };
            ready.connection = ConnectionTag(1);
            core.handle(Input::Engines(kind, Availability::Ready(ready)))
                .unwrap();
        },
    ];
    for (n, moved) in cases.into_iter().enumerate() {
        let mut core = ready_for("captured");
        let mut picture = typed_picture(&core, Some(T));
        moved(&mut core, &mut picture);
        let effects = core.handle(Input::TypedPicture(Box::new(picture))).unwrap();
        assert!(
            effects.contains(&Effect::Control(ControlToShell::TurnRefused {
                turn: 3,
                thread: Some(T),
                reason: None,
            })),
            "{n}"
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Store(StoreOp::BeginTurn { .. }))),
            "{n}"
        );
        assert!(core.current_screen().is_none(), "{n}");
    }
}

/// A typed turn's picture goes with the line that says the user chose to include it; a hold's
/// says it was attached automatically. Mutation: give a typed picture the hold's line.
#[test]
fn a_typed_picture_goes_with_its_own_line() {
    use crate::context::{Attached, InputItem, PictureRecipient, Role, Route};
    let mut core = ready_for("captured");
    let recipient = PictureRecipient {
        route: Route::chatgpt(0),
        model: ModelSlug::new("captured").unwrap(),
    };
    core.submit_typed_picture(3, Some(T), image(), recipient);
    core.handle(Input::TurnStored { run: R }).unwrap();
    let effects = core.handle(typed_build(&core)).unwrap();
    let typed = crate::context::screen_picture_line(4, 3, Attached::Typed).unwrap();
    let hold = crate::context::screen_picture_line(4, 3, Attached::Hold).unwrap();
    assert!(typed.contains("They chose to include it"), "{typed}");
    assert_ne!(typed, hold);
    let lines: Vec<_> = started(&effects)
        .concat()
        .into_iter()
        .filter_map(|item| match item {
            InputItem::Message {
                role: Role::Developer,
                text,
            } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("They chose to include it"), "{lines:?}");
}

/// A typed picture's request is a hold's, but for the line saying who included it. Mutation: put a
/// typed picture's image or line anywhere else.
#[test]
fn a_typed_pictures_request_is_a_holds_but_for_its_line() {
    use crate::context::{Attached, InputItem, PictureRecipient, Role, Route};
    let request = |typed: bool| {
        let mut core = ready_for("captured");
        if typed {
            let recipient = PictureRecipient {
                route: Route::chatgpt(0),
                model: ModelSlug::new("captured").unwrap(),
            };
            core.submit_typed_picture(3, Some(T), image(), recipient);
        } else {
            let hold = prepared(&core, Some(T));
            core.submit_hold(hold, "words".into(), Some(image()))
                .unwrap();
        }
        core.handle(Input::TurnStored { run: R }).unwrap();
        let effects = core.handle(typed_build(&core)).unwrap();
        (effects.into_iter())
            .find_map(|effect| match effect {
                Effect::StartEngine { request } => Some(request.request),
                _ => None,
            })
            .expect("the request starts")
    };
    let line = |attached| InputItem::Message {
        role: Role::Developer,
        text: crate::context::screen_picture_line(1280, 720, attached).unwrap(),
    };
    let (mut typed, hold) = (request(true), request(false));
    let at = (typed.input.iter()).position(|item| *item == line(Attached::Typed));
    typed.input[at.expect("its line")] = line(Attached::Hold);
    assert!(typed == hold, "{typed:?}\n{hold:?}");
}

/// A file the user attached, as its run carries it.
fn attached_image() -> crate::context::Screen {
    let jpeg = crate::test_support::sealed_jpeg(8, 8);
    crate::context::Screen::Images(vec![crate::context::Jpeg::sealed(
        zeroize::Zeroizing::new(jpeg),
        [8, 8],
        None,
    )])
}

/// A stopped run waiting for the store no longer holds its pictures' bytes, and still says what its
/// turn carried, and so does one that failed. Mutations: drop them only when the run is let go;
/// drop them only on Stop.
#[test]
fn a_stopped_run_drops_its_pictures_before_the_store_settles() {
    use crate::context::{PictureRecipient, Route, Screen};
    let Screen::Images(one) = attached_image() else {
        unreachable!("an attached image")
    };
    let shot = Screen::Picture(one[0].clone(), None, crate::context::Geometry::FIXTURE);
    for (how, screen) in [
        (1, Screen::Images(vec![one[0].clone(); 2])),
        (3, Screen::Images(vec![one[0].clone(); 2])),
        (1, shot),
    ] {
        let mut core = ready_for("captured");
        let recipient = PictureRecipient {
            route: Route::chatgpt(0),
            model: ModelSlug::new("captured").unwrap(),
        };
        let carried = screen.held();
        core.submit_typed_picture(3, Some(T), screen, recipient);
        core.handle(Input::TurnStored { run: R }).unwrap();
        core.handle(typed_build(&core)).unwrap();
        ended(&mut core, how);
        let ended = core
            .ending
            .iter()
            .find(|run| run.id == R)
            .expect("unsettled");
        let kept = ended.screen().expect("what it carried");
        assert_eq!(kept.held(), carried);
        let images = match kept {
            Screen::Picture(image, ..) => std::slice::from_ref(image),
            Screen::Images(images) => images,
            _ => unreachable!("a picture"),
        };
        assert!(
            !images.is_empty() && !images.contains(&one[0]),
            "{carried:?}"
        );
    }
}

/// Whether `effects` fail run `R` with `ImageUnavailable`.
fn image_unavailable(effects: &[Effect]) -> bool {
    effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::Control(ControlToShell::RunState { run: R, error: Some(error), .. })
                if error.key() == kumochi_protocol::message::ErrorKey::ImageUnavailable
        )
    })
}

/// Run `R`'s build on `kind`'s "captured", with the snapshot a first build reads.
fn typed_build_on(core: &Coordinator, kind: ConnectionKind) -> Input {
    let Input::ContextBuilt(mut done) = typed_build(core) else {
        unreachable!()
    };
    let on = Some(ModelChoice {
        connection: kind,
        ..choice("captured", Effort::High)
    });
    done.snapshot.as_mut().unwrap().choice.clone_from(&on);
    done.result.as_mut().unwrap().request.choice = on;
    Input::ContextBuilt(done)
}

/// How many images the build among `effects` is told of.
fn images_told(effects: &[Effect]) -> Option<usize> {
    effects.iter().find_map(|effect| match effect {
        Effect::Store(StoreOp::BuildContext(build)) => Some(build.pictures),
        _ => None,
    })
}

/// The lease `effects` grant and how long it has.
fn granted_for(effects: &[Effect]) -> Option<(crate::coordinator::LeaseId, u64)> {
    let lease = effects.iter().find_map(|effect| match effect {
        Effect::Grant(lease) => Some(*lease),
        _ => None,
    })?;
    effects.iter().find_map(|effect| match effect {
        Effect::ArmSendDeadline {
            lease: armed,
            after,
        } if *armed == lease => Some((lease, after.as_secs())),
        _ => None,
    })
}

/// A run's builds are told how many images it holds, and each send that carries them gets the
/// transport's time for each after the first, a tool round's too, though history hears of them
/// once. Mutations: count a run's images as one; arm every grant alike; count them only while
/// history is still to be told.
#[test]
fn several_attached_images_are_counted_for_every_build_and_send() {
    use crate::context::{PictureRecipient, Route, Screen};
    use crate::engines::anthropic::encode::ToolUse;
    let Screen::Images(one) = attached_image() else {
        unreachable!("an attached image")
    };
    for kind in [
        ConnectionKind::ChatGpt,
        ConnectionKind::AnthropicKey,
        ConnectionKind::LocalChat,
    ] {
        for (count, seconds) in [(1, 15), (5, 51)] {
            let case = format!("{kind:?} {count}");
            let mut core = fresh();
            let Input::Engines(_, listed) = held_catalog("captured", Effort::High) else {
                unreachable!()
            };
            core.handle(Input::Engines(kind, listed)).unwrap();
            if kind == ConnectionKind::LocalChat {
                local_arrived(&mut core, 0);
            }
            let recipient = PictureRecipient {
                route: Route {
                    kind,
                    tag: ConnectionTag(0),
                },
                model: ModelSlug::new("captured").unwrap(),
            };
            let images = Screen::Images(vec![one[0].clone(); count]);
            core.submit_typed_picture(3, Some(T), images, recipient);
            let stored = core.handle(Input::TurnStored { run: R }).unwrap();
            assert_eq!(images_told(&stored), Some(count), "{case}");
            core.handle(typed_build_on(&core, kind)).unwrap();
            let sent = sending(&mut core);
            let (lease, first) = granted_for(&sent).unwrap_or_else(|| panic!("{case}: {sent:?}"));
            assert_eq!(first, seconds, "{case}");
            let settled = core.handle(Input::SendSettled { lease }).unwrap();
            assert!(settled.contains(&Effect::Store(StoreOp::SentScreen { run: R })));

            let mut events = super::tools::called(1).to_vec();
            if kind == ConnectionKind::AnthropicKey {
                let call = r#"{"type":"tool_use","id":"tool-1","name":"lookup","input":{}}"#;
                let call = ToolUse::projected(call).expect("a tool call");
                events.push(TurnEvent::KeyCall { index: 0, call });
            }
            for event in events {
                core.handle(engine(engine_key(&core, R), event)).unwrap();
            }
            core.handle(super::tools::completed(&core)).unwrap();
            let next = core
                .handle(Input::RoundStored { run: R, round: 1 })
                .unwrap();
            assert_eq!(images_told(&next), Some(count), "{case}");
            core.handle(typed_build_on(&core, kind)).unwrap();
            let again = core
                .handle(Input::SendReady {
                    key: SendKey::Build(engine_key(&core, R)),
                    hold: None,
                })
                .unwrap();
            let (_, second) = granted_for(&again).expect("granted with no history write first");
            assert_eq!(second, seconds, "{case}: the round after a tool call");
        }
    }
}

/// An attached image's first request carries it with its own line, never the screen's, and the
/// turn is not told until a grant: its picture waits for durable authorization. Turning showing
/// the screen off leaves it, since it isn't the screen. Mutations: classify the image as told at the
/// first request; withdraw every picture when the screen goes off; give it the screenshot's line.
#[test]
fn an_attached_image_goes_with_its_own_line_and_waits_for_its_grant() {
    use crate::context::{InputItem, PictureRecipient, Route};
    let mut core = ready_for("captured");
    let recipient = PictureRecipient {
        route: Route::chatgpt(0),
        model: ModelSlug::new("captured").unwrap(),
    };
    core.submit_typed_picture(3, Some(T), attached_image(), recipient);
    core.handle(Input::TurnStored { run: R }).unwrap();
    let effects = core.handle(typed_build(&core)).unwrap();
    let [input] = started(&effects).try_into().expect("one request");
    let line = crate::context::localized_line("image-attached", None).unwrap();
    let lines: Vec<_> = input
        .iter()
        .filter_map(|item| match item {
            InputItem::Message {
                role: crate::context::Role::Developer,
                text,
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(lines.contains(&line.as_str()), "{lines:?}");
    assert!(
        !lines
            .iter()
            .any(|text| text.contains("screenshot of the user's screen"))
    );
    assert_eq!(
        input
            .iter()
            .filter(|item| matches!(item, InputItem::Image(_)))
            .count(),
        1
    );
    let carried = core
        .current
        .live()
        .unwrap()
        .carried()
        .expect("still to be granted");
    assert_eq!(
        carried.outcome,
        kumochi_protocol::message::HeldScreen::Image
    );
    assert!(matches!(
        carried.origin,
        super::super::PictureOrigin::Attached(_)
    ));

    let effects = core.handle(Input::ShowScreenOff).unwrap();
    assert!(!image_unavailable(&effects) && !screen_unavailable(&effects));
    assert!(matches!(
        core.current_screen(),
        Some(crate::context::Screen::Images(_))
    ));
    assert_eq!(core.current_run(), Some(R));
}

/// An attached image whose model stops taking pictures before any send fails its run with the
/// image's own line, and its turn reads unsent, as a typed screen turn's would. Mutation: strip the
/// image and go on, or fail with the screen's line.
#[test]
fn an_attached_image_lost_before_any_send_fails_its_run() {
    use crate::context::{PictureRecipient, Route};
    use crate::store::UnsentScreen;
    let mut core = ready_for("captured");
    let recipient = PictureRecipient {
        route: Route::chatgpt(0),
        model: ModelSlug::new("captured").unwrap(),
    };
    core.submit_typed_picture(3, Some(T), attached_image(), recipient);
    core.handle(Input::TurnStored { run: R }).unwrap();
    let Input::Engines(kind, Availability::Ready(mut blind)) =
        held_catalog("captured", Effort::Low)
    else {
        unreachable!()
    };
    blind.images = Some(Vec::new());
    core.handle(Input::Engines(kind, Availability::Ready(blind)))
        .unwrap();
    let effects = core.handle(typed_build(&core)).unwrap();
    assert_eq!(started(&effects).len(), 0);
    assert!(image_unavailable(&effects));
    assert!(!screen_unavailable(&effects));
    assert_eq!(core.current_run(), None);
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::Store(StoreOp::EndRun {
                screen: Some(UnsentScreen::Unsent),
                ..
            })
        )),
        "{effects:?}"
    );
}

/// An attached image pinned to one account fails its run with its own line when the first build
/// finds another, before any request starts. Mutation: fail it with the screen's line.
#[test]
fn an_attached_image_for_another_account_fails_with_its_own_line() {
    use crate::context::{PictureRecipient, Route};
    let mut core = ready_for("captured");
    let recipient = PictureRecipient {
        route: Route::chatgpt(1),
        model: ModelSlug::new("captured").unwrap(),
    };
    core.submit_typed_picture(3, Some(T), attached_image(), recipient);
    core.handle(Input::TurnStored { run: R }).unwrap();
    let effects = core.handle(typed_build(&core)).unwrap();
    assert_eq!(started(&effects).len(), 0);
    assert!(image_unavailable(&effects), "{effects:?}");
    assert!(!screen_unavailable(&effects));
    assert_eq!(core.current_run(), None);
}

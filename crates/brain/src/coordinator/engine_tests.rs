//! A round's events in the core loop: how its ending ends the run, the draw call's arguments,
//! and events for a run that already ended.

use kumochi_protocol::message::{
    Action, ControlToShell, DeliveryProof, ErrorKey, HistoryFailure, HistoryFailureCause,
    MAX_STEP_LABEL, Phase, UserError,
};

use super::{
    R, T, ack, call, commit_in_scene, committed, delta, draw_call, draw_step, end_run, ends_failed,
    engine, run_end, started, state,
};
use crate::connections::model::error::Failure as Stream;
use crate::coordinator::{Effect, Input, Stale};
use crate::engines::{EngineFailure, Finish, Opaque, Tokens, TurnEvent, Usage};
use crate::store::{Failure, Interruption, RunEnd};

fn args(delta: &str) -> TurnEvent {
    TurnEvent::ToolArgsDelta {
        call: call(),
        delta: delta.to_owned(),
    }
}

fn ready(args: &str) -> TurnEvent {
    TurnEvent::ToolCallReady {
        call: call(),
        args: args.to_owned(),
    }
}

/// Every event a round can send, for a run that ended.
fn late() -> Vec<TurnEvent> {
    vec![
        TurnEvent::TextDelta("late".to_owned()),
        draw_call(),
        delta("late"),
        ready("late\n"),
        TurnEvent::OutputItem {
            index: 0,
            item: Opaque::new(b"late".to_vec()).expect("small"),
        },
        TurnEvent::Finished(Finish::Completed),
        TurnEvent::Finished(Finish::Truncated),
    ]
}

/// The shell hears run 10 failed, with `error`.
fn failed(key: ErrorKey, action: Action) -> Effect {
    Effect::Control(ControlToShell::RunState {
        run: R,
        thread: T,
        phase: Phase::Failed,
        error: Some(UserError::new(key, Vec::new(), vec![action]).expect("one action")),
        origin: None,
    })
}

/// Each ending fails the run, and the shell hears the stream's or the account's reason; the
/// fixture's provider failure and an interruption carry none.
#[test]
fn a_truncated_failed_or_interrupted_round_fails_its_active_run() {
    for (finish, reason) in [
        (
            Finish::Truncated,
            Some(failed(ErrorKey::AccountOffline, Action::Retry)),
        ),
        (
            Finish::Failed(EngineFailure::Stream(Stream::Protocol)),
            Some(failed(ErrorKey::ResponseUnreadable, Action::Retry)),
        ),
        (
            Finish::Failed(EngineFailure::Anthropic(
                crate::connections::anthropic::error::Failure::Exhausted,
            )),
            Some(Effect::Control(ControlToShell::RunState {
                run: R,
                thread: T,
                phase: Phase::Failed,
                error: Some(
                    UserError::new(ErrorKey::AnthropicAnswerLimit, Vec::new(), Vec::new())
                        .expect("no actions"),
                ),
                origin: None,
            })),
        ),
        (
            Finish::Failed(EngineFailure::Anthropic(
                crate::connections::anthropic::error::Failure::Truncated,
            )),
            Some(failed(ErrorKey::AnthropicUnreachable, Action::Retry)),
        ),
        (
            Finish::Failed(EngineFailure::Access(None)),
            Some(failed(ErrorKey::SignInNeeded, Action::SignIn)),
        ),
        (Finish::Failed(EngineFailure::Provider), None),
        (Finish::Interrupted, None),
    ] {
        let mut core = started();
        // The fixture was granted nothing, so only a missing bearer proves the turn wasn't sent.
        let end = if finish == Finish::Failed(EngineFailure::Access(None)) {
            Failure::Connection(HistoryFailure {
                cause: HistoryFailureCause::Refused,
                delivery: DeliveryProof::NotSent,
            })
        } else {
            Failure::Engine
        };
        let mut ends = ends_failed(end);
        if let Some(reason) = reason {
            ends[1] = reason;
        }
        assert_eq!(
            core.handle(engine(
                super::engine_key(&core, R),
                TurnEvent::Finished(finish.clone())
            )),
            Ok(ends),
            "{finish:?}"
        );
        assert_eq!(core.current_run(), None, "{finish:?}");
    }
}

#[test]
fn text_then_a_truncated_round_is_never_done() {
    let mut core = started();
    core.handle(engine(
        super::engine_key(&core, R),
        TurnEvent::TextDelta("half".to_owned()),
    ))
    .expect("current");
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Truncated)
        ))
        .expect("current"),
        vec![
            Effect::CancelEngine { run: R },
            failed(ErrorKey::AccountOffline, Action::Retry),
            run_end(R),
            end_run(Some("half"), None, RunEnd::Failed(Failure::Engine)),
        ]
    );
}

#[test]
fn a_local_stop_is_not_truncation_and_nothing_follows_its_run_end() {
    let mut core = started();
    core.handle(engine(
        super::engine_key(&core, R),
        TurnEvent::TextDelta("so far".to_owned()),
    ))
    .expect("current");
    assert_eq!(
        core.handle(Input::Stop {
            run: R,
            revealed: Vec::new(),
        })
        .expect("current"),
        vec![
            Effect::CancelEngine { run: R },
            Effect::Revoke { run: R },
            state(R, T, Phase::Interrupted),
            run_end(R),
            end_run(
                Some("so far"),
                Some(Vec::new()),
                RunEnd::Interrupted(Interruption::Stop)
            ),
        ]
    );
    for event in late() {
        assert_eq!(
            core.handle(engine(super::engine_key(&core, R), event.clone())),
            Err(Stale),
            "{event:?}"
        );
    }
    assert_eq!(core.handle(Input::RunStored { run: R }), Ok(Vec::new()));
}

#[test]
fn a_completed_round_then_late_events_send_nothing_after_its_run_end() {
    let mut core = started();
    assert_eq!(
        core.handle(engine(
            super::engine_key(&core, R),
            TurnEvent::Finished(Finish::Completed)
        )),
        Ok(vec![end_run(None, None, RunEnd::Done)])
    );
    for event in late() {
        assert_eq!(
            core.handle(engine(super::engine_key(&core, R), event.clone())),
            Err(Stale),
            "{event:?}"
        );
    }
    assert_eq!(
        core.handle(Input::RunStored { run: R }),
        Ok(vec![state(R, T, Phase::Done), run_end(R)])
    );
}

#[test]
fn a_draw_line_with_no_newline_fails_at_the_label_cap() {
    let mut core = started();
    assert_eq!(
        core.handle_without_work(engine(super::engine_key(&core, R), draw_call())),
        Ok(Vec::new())
    );
    let quarter = "x".repeat(MAX_STEP_LABEL / 4);
    for _ in 0..4 {
        assert_eq!(
            core.handle(engine(super::engine_key(&core, R), args(&quarter))),
            Ok(Vec::new()),
            "the open line fits the cap"
        );
    }
    assert_eq!(
        core.handle(engine(super::engine_key(&core, R), args("x"))),
        Ok(ends_failed(Failure::Engine)),
        "one byte past the cap"
    );
}

#[test]
fn a_ready_draw_call_must_match_what_streamed_and_its_open_line_is_a_step() {
    let mut core = started();
    draw_step(&mut core, R, "a").expect("current");
    assert_eq!(
        core.handle(engine(super::engine_key(&core, R), args("b"))),
        Ok(Vec::new())
    );
    assert_eq!(
        core.handle(engine(super::engine_key(&core, R), ready("a\nb"))),
        Ok(Vec::new()),
        "b waits for a's scene id"
    );
    assert_eq!(
        core.handle(ack(0, "a")),
        Ok(vec![committed(0, "a"), commit_in_scene(None, 1, "b")])
    );
    assert_eq!(
        core.handle(engine(super::engine_key(&core, R), args("c\n"))),
        Ok(vec![
            Effect::CancelEngine { run: R },
            state(R, T, Phase::Failed),
            run_end(R)
        ]),
        "a ready call takes no more arguments; b's write is still answered first"
    );

    let mut core = started();
    core.handle(engine(super::engine_key(&core, R), draw_call()))
        .expect("current");
    core.handle(engine(super::engine_key(&core, R), args("a")))
        .expect("current");
    assert_eq!(
        core.handle(engine(super::engine_key(&core, R), ready("b"))),
        Ok(ends_failed(Failure::Engine)),
        "final arguments that differ from the streamed ones"
    );
}

#[test]
fn arguments_for_a_call_never_started_fail_the_run() {
    let mut core = started();
    assert_eq!(
        core.handle(engine(super::engine_key(&core, R), delta("a"))),
        Ok(ends_failed(Failure::Engine))
    );
}

#[test]
fn a_failed_run_logs_its_kind_and_the_line_that_ended_it_and_no_content() {
    const SENTINEL: &str = "zqxprivatefailure";
    let logs = crate::test_support::Captured::default();
    let _logging = logs.install();
    let mut core = started();
    core.handle(engine(
        super::engine_key(&core, R),
        TurnEvent::TextDelta(SENTINEL.to_owned()),
    ))
    .expect("current");
    let body = format!(
        r#"{{"error":{{"code":"invalid_request_error","param":"reasoning","message":"{SENTINEL}"}}}}"#
    );
    let refused = crate::connections::model::error::ProviderError::answered(400, body.as_bytes());
    let finish = TurnEvent::Finished(Finish::Failed(EngineFailure::Stream(Stream::Provider(
        refused,
    ))));
    core.handle(engine(super::engine_key(&core, R), finish))
        .expect("current");
    let text = logs.text();
    let (row, column) = super::site(include_str!("run.rs"), "fail(run, failure, effects)?;");
    assert_eq!(
        super::failure_lines(&text),
        [format!(
            "WARN kumochi_brain::coordinator: run failed run=10 failure=Engine \
             finish=failed/provider status=400 code=InvalidRequest param=Reasoning \
             at=coordinator/run.rs:{row}:{column}"
        )]
    );
    crate::test_support::assert_no_preview(&text, SENTINEL);
}

/// OSC-722: a round's usage is one debug line of its run, its round and its counts, changes
/// nothing else, and carries none of the round's text.
#[test]
fn a_rounds_usage_is_logged_as_counts_only() {
    const SENTINEL: &str = "zqxprivateusage";
    let logs = crate::test_support::Captured::default();
    let _logging = logs.install();
    let mut core = started();
    core.handle(engine(
        super::engine_key(&core, R),
        TurnEvent::TextDelta(SENTINEL.to_owned()),
    ))
    .expect("current");
    let usage = TurnEvent::Usage(Usage {
        whole: Tokens {
            input: 11,
            output: 7,
            cache_read: 1200,
            cache_write: 3,
        },
        first_request: Some(Tokens {
            input: 5,
            output: 2,
            cache_read: 600,
            cache_write: 1,
        }),
    });
    assert_eq!(
        core.handle(engine(super::engine_key(&core, R), usage)),
        Ok(Vec::new())
    );
    let text = logs.text();
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("round usage"))
        .filter_map(|line| line.split_once(' '))
        .map(|(_, line)| line.trim_start())
        .collect();
    assert_eq!(
        lines,
        [
            "DEBUG kumochi_brain::coordinator::run: round usage run=10 round=1 input=11 output=7 \
             cache_read=1200 cache_write=3 first_input=5 first_output=2 first_cache_read=600 \
             first_cache_write=1"
        ]
    );
    crate::test_support::assert_no_preview(&text, SENTINEL);
}

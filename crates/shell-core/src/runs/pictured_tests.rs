//! Typed turns that ask for the screen, as [`Runs`] sends, refuses and stops them.

use std::num::NonZeroU64;

use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::geometry::{PhysicalPoint, ReleasePointer};
use kumochi_protocol::message::{
    AudioSession, ControlToBrain, DataToBrain, Incarnation, LeaseGeneration, NoticeRevision, Phase,
    RunId, RunOrigin, ScreenChoice, ThreadId, TypedRelease,
};

use super::{PICTURED_OVERHEAD, Refused, Runs, Stopped};
use crate::presence::typing::Pictured;

#[test]
fn a_pictured_turn_s_longest_text_fills_a_data_frame_and_one_byte_more_is_too_long() {
    let limit = Pipe::Data.max_payload() - PICTURED_OVERHEAD;
    let largest = DataToBrain::TextSubmit {
        turn: u32::MAX,
        screen: ScreenChoice::Screen(Box::new(TypedRelease {
            lease: LeaseGeneration(u32::MAX),
            t_qpc: u64::MAX,
            excluded_qpc: u64::MAX,
            pointer: ReleasePointer(PhysicalPoint([i32::MIN, i32::MIN])),
            notice: NoticeRevision(NonZeroU64::MAX),
        })),
        thread: Some(ThreadId(u64::MAX)),
        text: "x".repeat(limit).into(),
    };
    assert_eq!(
        frame::encode_payload(&largest).expect("encodes").len(),
        Pipe::Data.max_payload()
    );

    let mut runs = connected();
    let over = "x".repeat(limit + 1);
    assert_eq!(
        runs.submit_pictured(&over, AudioSession::Legacy, Pictured(release()), |_| {
            panic!("a pictured turn over its limit must not send")
        }),
        Err(Refused::TooLong)
    );
    runs.submit(&over, |_| true)
        .expect("a plain turn keeps its own limit");
    let at_limit = "x".repeat(limit);
    let mut sent = None;
    runs.submit_pictured(
        &at_limit,
        AudioSession::Legacy,
        Pictured(release()),
        |turn| {
            sent = Some(turn);
            true
        },
    )
    .expect("the longest pictured turn is sent");
    assert_eq!(
        sent,
        Some(DataToBrain::TextSubmit {
            turn: 2,
            screen: ScreenChoice::Screen(Box::new(release())),
            thread: Some(ThreadId(1)),
            text: at_limit.into(),
        })
    );
}

#[test]
fn a_pictured_turn_is_numbered_before_its_cover_under_its_own_limit() {
    let mut runs = connected();
    let limit = Pipe::Data.max_payload() - PICTURED_OVERHEAD;
    assert_eq!(runs.pictured_turn(&"x".repeat(limit)), Ok(1));
    assert_eq!(
        runs.pictured_turn(&"x".repeat(limit + 1)),
        Err(Refused::TooLong)
    );
    assert_eq!(
        runs.pictured_turn(
            " 
"
        ),
        Err(Refused::Blank)
    );
    runs.submit("first", |_| true).expect("sent");
    assert_eq!(runs.pictured_turn("look"), Ok(2), "reading sends nothing");
    runs.apply_state(RunId(9), ThreadId(8), Phase::Thinking, None);
    assert_eq!(
        runs.pictured_turn("look"),
        Err(Refused::Busy),
        "a working task asks first"
    );
}

#[test]
fn a_refused_pictured_turn_gives_its_words_back_once_unless_edited_and_a_plain_one_never() {
    let mut runs = connected();
    runs.submit("plain words", |_| true).expect("sent");
    assert_eq!(runs.refused(1, Some(ThreadId(1))), None);
    runs.submit_pictured(
        "look at this",
        AudioSession::Legacy,
        Pictured(release()),
        |_| true,
    )
    .expect("sent");
    assert_eq!(
        runs.refused(2, Some(ThreadId(1))).as_deref(),
        Some("look at this")
    );
    assert_eq!(runs.refused(2, Some(ThreadId(1))), None, "once");
    runs.submit_pictured(
        "look again",
        AudioSession::Legacy,
        Pictured(release()),
        |_| true,
    )
    .expect("sent");
    runs.draft_edited();
    assert_eq!(
        runs.refused(3, Some(ThreadId(1))),
        None,
        "an edit after the send keeps its words gone"
    );
}

#[test]
fn esc_cancels_the_picture_only_of_a_pictured_turn_whose_run_isnt_named() {
    let mut runs = connected();
    runs.submit("plain", |_| true).expect("sent");
    assert_eq!(
        runs.stop(),
        Stopped {
            run: None,
            pictured: None
        }
    );
    runs.submit_pictured("look", AudioSession::Legacy, Pictured(release()), |_| true)
        .expect("sent");
    runs.submit("then this", |_| true).expect("sent");
    assert_eq!(
        runs.stop(),
        Stopped {
            run: None,
            pictured: Some(ControlToBrain::CancelPictured { through: 3 })
        }
    );
    assert_eq!(
        runs.stop(),
        Stopped {
            run: None,
            pictured: None
        },
        "already cancelled"
    );

    let mut runs = connected();
    runs.submit_pictured("look", AudioSession::Legacy, Pictured(release()), |_| true)
        .expect("sent");
    runs.apply_state(
        RunId(4),
        ThreadId(1),
        Phase::Thinking,
        Some(RunOrigin::Typed { turn: 1 }),
    );
    assert_eq!(
        runs.stop(),
        Stopped {
            run: Some(ControlToBrain::Stop {
                run: RunId(4),
                revealed: Vec::new(),
            }),
            pictured: None
        },
        "a named run's Stop ends its picture"
    );
}

#[test]
fn a_pictured_turn_s_words_and_pointer_never_reach_debug() {
    const MARK: &str = "pictured-sentinel-5d1e";
    let mut runs = connected();
    let pointer = ReleasePointer(PhysicalPoint([914_273_605, -803_517_229]));
    let mut sent = None;
    runs.submit_pictured(
        MARK,
        AudioSession::Legacy,
        Pictured(TypedRelease {
            pointer,
            ..release()
        }),
        |turn| {
            sent = Some(turn);
            true
        },
    )
    .expect("sent");
    let shown = format!("{runs:?} {:?}", sent.expect("sent"));
    for secret in [MARK, "914273605", "803517229"] {
        assert!(!shown.contains(secret), "{secret}");
        assert!(
            !shown
                .as_bytes()
                .windows(secret.len())
                .any(|bytes| bytes == secret.as_bytes()),
            "{secret}"
        );
    }
}

fn connected() -> Runs {
    let mut runs = Runs::default();
    runs.met(Incarnation(1));
    runs.connected(1);
    runs.settings(ThreadId(1));
    runs.apply_scenes(&[]).expect("valid");
    runs
}

fn release() -> TypedRelease {
    TypedRelease {
        lease: LeaseGeneration(1),
        t_qpc: 10,
        excluded_qpc: 10,
        pointer: ReleasePointer(PhysicalPoint([0, 0])),
        notice: NoticeRevision::FIRST,
    }
}

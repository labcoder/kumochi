//! Typed turns that ask for the screen, as [`Runs`] sends, refuses and stops them.

use std::num::NonZeroU64;

use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, ReleasePointer};
use kumochi_protocol::message::{
    AudioSession, ControlToBrain, DataToBrain, Incarnation, LeaseGeneration, NoticeRevision, Phase,
    RunId, RunOrigin, ScreenChoice, ThreadId, TypedRelease,
};
use kumochi_protocol::message::{ConnectionKind, MAX_SLUG_BYTES, ModelSlug, ScreenRecipient};

use super::{ATTACHED_OVERHEAD, Claimed, PICTURED_OVERHEAD, Refused, Runs, Stopped};
use crate::custody::Audience;
use crate::presence::typing::Pictured;

const CLOUD: Audience = Audience::Any;

#[test]
fn a_pictured_turn_s_longest_text_fills_a_data_frame_and_one_byte_more_is_too_long() {
    let limit = Pipe::Data.max_payload() - PICTURED_OVERHEAD;
    let largest = DataToBrain::TextSubmit {
        turn: u32::MAX,
        screen: ScreenChoice::ScreenSentOn(
            Box::new(TypedRelease {
                lease: LeaseGeneration(u32::MAX),
                t_qpc: u64::MAX,
                excluded_qpc: u64::MAX,
                pointer: ReleasePointer(PhysicalPoint([i32::MIN, i32::MIN])),
                display: DisplayId::new(u64::MAX),
                notice: NoticeRevision(NonZeroU64::MAX),
            }),
            ScreenRecipient {
                connection: ConnectionKind::LocalChat,
                slug: ModelSlug::new(&"a".repeat(MAX_SLUG_BYTES)).expect("a slug"),
            },
        ),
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
        runs.submit_claimed(
            &over,
            AudioSession::Legacy,
            Claimed::Pictured(Pictured(release())),
            &CLOUD,
            |_| { panic!("a pictured turn over its limit must not send") }
        ),
        Err(Refused::TooLong)
    );
    runs.submit(&over, |_| true)
        .expect("a plain turn keeps its own limit");
    let at_limit = "x".repeat(limit);
    let mut sent = None;
    runs.submit_claimed(
        &at_limit,
        AudioSession::Legacy,
        Claimed::Pictured(Pictured(release())),
        &CLOUD,
        |turn| {
            sent = Some(turn);
            Ok(())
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
fn an_attached_turn_s_longest_text_fills_a_data_frame() {
    let limit = Pipe::Data.max_payload() - ATTACHED_OVERHEAD;
    let largest = DataToBrain::TextSubmit {
        turn: u32::MAX,
        screen: ScreenChoice::Attached(ScreenRecipient {
            connection: ConnectionKind::LocalChat,
            slug: ModelSlug::new(&"a".repeat(MAX_SLUG_BYTES)).expect("a slug"),
        }),
        thread: Some(ThreadId(u64::MAX)),
        text: "x".repeat(limit).into(),
    };
    assert_eq!(
        frame::encode_payload(&largest).expect("encodes").len(),
        Pipe::Data.max_payload()
    );
}

/// Mutation: send it as a plain turn.
#[test]
fn an_attached_turn_names_its_model_and_is_kept_as_one_with_a_picture() {
    let to = ScreenRecipient {
        connection: ConnectionKind::AnthropicKey,
        slug: ModelSlug::new("a").expect("a slug"),
    };
    let mut runs = connected();
    let mut sent = None;
    let turn = runs.submit_claimed(
        "look",
        AudioSession::Legacy,
        Claimed::Attached(to.clone()),
        &CLOUD,
        |turn| {
            sent = Some(turn);
            Ok(())
        },
    );
    assert_eq!(turn, Ok(1));
    let expected = DataToBrain::TextSubmit {
        turn: 1,
        screen: ScreenChoice::Attached(to),
        thread: Some(ThreadId(1)),
        text: "look".into(),
    };
    assert!(sent == Some(expected), "{sent:?}");
    assert_eq!(
        runs.stop().pictured,
        Some(ControlToBrain::CancelPictured { through: 1 }),
        "a stop reaches its image"
    );
}

/// Words for the model on this computer that the user sent on keep the one cloud model they may go
/// to beside their picture, and never go with an image for another. Mutations: drop the name from
/// either picture; send an image whatever model its words may go to.
#[test]
fn a_picture_s_words_name_the_cloud_model_they_were_sent_on_to() {
    let on = |connection, slug| ScreenRecipient {
        connection,
        slug: ModelSlug::new(slug).expect("a slug"),
    };
    let a = || on(ConnectionKind::ChatGpt, "a");
    let here = || on(ConnectionKind::LocalChat, "here");
    let shown = || Claimed::Pictured(Pictured(release()));
    let screen = || Box::new(release());
    for (claim, audience, expected) in [
        (
            Claimed::Attached(a()),
            Audience::Any,
            Some(ScreenChoice::Attached(a())),
        ),
        (
            Claimed::Attached(a()),
            Audience::SentOn(a()),
            Some(ScreenChoice::AttachedSentOn(a())),
        ),
        (
            Claimed::Attached(a()),
            Audience::SentOn(on(ConnectionKind::ChatGpt, "b")),
            None,
        ),
        (Claimed::Attached(a()), Audience::Local, None),
        (
            Claimed::Attached(here()),
            Audience::Local,
            Some(ScreenChoice::Attached(here())),
        ),
        (shown(), Audience::Any, Some(ScreenChoice::Screen(screen()))),
        (
            shown(),
            Audience::Local,
            Some(ScreenChoice::Screen(screen())),
        ),
        (
            shown(),
            Audience::SentOn(a()),
            Some(ScreenChoice::ScreenSentOn(screen(), a())),
        ),
    ] {
        let mut runs = connected();
        let mut frame = None;
        let sent = runs.submit_claimed("look", AudioSession::Legacy, claim, &audience, |turn| {
            frame = Some(turn);
            Ok(())
        });
        let went = if expected.is_some() {
            Ok(1)
        } else {
            Err(Refused::Busy)
        };
        let expected = expected.map(|screen| DataToBrain::TextSubmit {
            turn: 1,
            screen,
            thread: Some(ThreadId(1)),
            text: "look".into(),
        });
        assert_eq!((sent, frame), (went, expected), "{audience:?}");
    }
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

/// A pictured turn is claimed: its refusal gives nothing back through `Runs`, so only custody
/// brings its words home. Mutation: give a claimed turn's words back.
#[test]
fn a_refused_pictured_turn_gives_nothing_back_through_runs() {
    let mut runs = connected();
    let pictured = Claimed::Pictured(Pictured(release()));
    runs.submit_claimed(
        "look at this",
        AudioSession::Legacy,
        pictured,
        &CLOUD,
        |_| Ok(()),
    )
    .expect("sent");
    assert_eq!(runs.refused(1, Some(ThreadId(1)), None), None);
}

#[test]
fn esc_cancels_the_picture_only_of_a_pictured_turn_whose_run_isnt_named() {
    let mut runs = connected();
    runs.submit("plain", |_| true).expect("sent");
    assert_eq!(
        runs.stop(),
        Stopped {
            run: None,
            voice: None,
            pictured: None
        }
    );
    runs.submit_claimed(
        "look",
        AudioSession::Legacy,
        Claimed::Pictured(Pictured(release())),
        &CLOUD,
        |_| Ok(()),
    )
    .expect("sent");
    runs.submit("then this", |_| true).expect("sent");
    assert_eq!(
        runs.stop(),
        Stopped {
            run: None,
            voice: None,
            pictured: Some(ControlToBrain::CancelPictured { through: 3 })
        }
    );
    assert_eq!(
        runs.stop(),
        Stopped {
            run: None,
            voice: None,
            pictured: None
        },
        "already cancelled"
    );

    let mut runs = connected();
    runs.submit_claimed(
        "look",
        AudioSession::Legacy,
        Claimed::Pictured(Pictured(release())),
        &CLOUD,
        |_| Ok(()),
    )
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
            voice: None,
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
    runs.submit_claimed(
        MARK,
        AudioSession::Legacy,
        Claimed::Pictured(Pictured(TypedRelease {
            pointer,
            ..release()
        })),
        &CLOUD,
        |turn| {
            sent = Some(turn);
            Ok(())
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
        display: None,
        notice: NoticeRevision::FIRST,
    }
}

/// The box's Stop cancels the turns its press saw: their picture is cancelled once, only when one
/// of the newly cancelled turns carried it, and never for an Esc-cancelled one. Mutations:
/// `cancel_through` never asks to cancel a picture; it counts turns already cancelled.
#[test]
fn a_stop_cancels_the_picture_only_of_turns_it_newly_cancels() {
    let mut runs = connected();
    let pictured = || Claimed::Pictured(Pictured(release()));
    runs.submit("plain", |_| true).expect("sent");
    runs.submit_claimed("look", AudioSession::Legacy, pictured(), &CLOUD, |_| Ok(()))
        .expect("sent");
    runs.submit("then this", |_| true).expect("sent");
    assert_eq!(runs.cancel_through(1), None, "turn 1 has no picture");
    assert_eq!(
        runs.cancel_through(2),
        Some(ControlToBrain::CancelPictured { through: 2 })
    );
    assert_eq!(runs.cancel_through(2), None, "already cancelled");
    assert_eq!(runs.cancel_through(3), None, "turn 3 has no picture");

    let mut runs = connected();
    runs.submit_claimed("look", AudioSession::Legacy, pictured(), &CLOUD, |_| Ok(()))
        .expect("sent");
    assert_eq!(
        runs.stop().pictured,
        Some(ControlToBrain::CancelPictured { through: 1 })
    );
    assert_eq!(runs.cancel_through(1), None, "Esc cancelled it");
}

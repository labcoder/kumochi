//! The data reader takes screen turns in order, on queued and plain pairs alike: it refuses an
//! `Include`, and hands a typed screen turn on for its checks.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use kumochi_protocol::frame::{self, HEADER_LEN, Pipe};
use kumochi_protocol::geometry::{PhysicalPoint, ReleasePointer};
use kumochi_protocol::message::{
    DataToBrain, LeaseGeneration, MAX_PENDING_TURNS, NoticeRevision, OutputGeneration,
    ScreenChoice, ThreadId, TypedRelease,
};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::{Notify, mpsc};

use super::controls::Registration;
use super::data::DataQueue;
use super::{Ended, read_data};
use crate::coordinator::Input;

const T: ThreadId = ThreadId(4);

fn screen() -> ScreenChoice {
    ScreenChoice::Screen(Box::new(TypedRelease {
        lease: LeaseGeneration(3),
        t_qpc: 5,
        excluded_qpc: 6,
        pointer: ReleasePointer(PhysicalPoint([7, 8])),
        notice: NoticeRevision::FIRST,
    }))
}

fn submit(turn: u32, screen: ScreenChoice) -> Vec<u8> {
    let message = DataToBrain::TextSubmit {
        turn,
        screen,
        thread: Some(T),
        text: "words".into(),
    };
    frame::encode(&message, Pipe::Data).expect("frame")
}

fn plain(turn: u32) -> Input {
    Input::Turn {
        turn,
        thread: Some(T),
        text: "words".into(),
    }
}

fn typed(turn: u32) -> Input {
    let ScreenChoice::Screen(release) = screen() else {
        unreachable!()
    };
    Input::TypedScreen(crate::coordinator::TypedTurn {
        turn,
        thread: Some(T),
        text: "words".into(),
        release,
    })
}

fn refused(turn: u32) -> Input {
    Input::ScreenTurn {
        turn,
        thread: Some(T),
    }
}

/// Reads `frames` on a queued pair, given its registration, or a plain one, behind `held` turns
/// the core hasn't taken, then the stream's end: how reading ended, and the turns it took after
/// the held ones.
async fn read(
    frames: Vec<Vec<u8>>,
    held: usize,
    registration: Option<Registration>,
) -> (Ended, Vec<Input>) {
    let (turns, mut taken) = mpsc::channel(MAX_PENDING_TURNS);
    for _ in 0..held {
        turns.try_send(plain(0)).expect("room for the held turns");
    }
    let (pages, _pages) = mpsc::channel(1);
    let queue = RefCell::new(DataQueue::new(64));
    let ready = Notify::new();
    let registration = registration.map(Cell::new);
    let (mut reader, mut writer) = tokio::io::duplex(64 * 1024);
    let read = read_data::<false>(
        &mut reader,
        &turns,
        &pages,
        &queue,
        &ready,
        0,
        None,
        registration.as_ref(),
        None,
    );
    let write = async move {
        for frame in frames {
            writer.write_all(&frame).await.expect("sent");
        }
    };
    let (ended, ()) =
        tokio::time::timeout(Duration::from_secs(2), async { tokio::join!(read, write) })
            .await
            .expect("reading ends");
    let mut inputs = Vec::new();
    while let Ok(input) = taken.try_recv() {
        inputs.push(input);
    }
    (ended, inputs.split_off(held))
}

/// Both screen choices keep their place between plain turns, on a queued pair too, where an
/// `Include` used to end the pair: an `Include` refused, a `Screen` handed on as a typed screen
/// turn. Mutations: route `Screen` to `Input::Turn` or `Input::ScreenTurn`; end a queued pair on
/// `Include` again.
#[tokio::test]
async fn screen_turns_are_refused_in_order_between_plain_turns() {
    for registration in [None, Some(Registration::Applied(OutputGeneration(1)))] {
        let include = ScreenChoice::Include {
            lease: LeaseGeneration(2),
        };
        let frames = vec![
            submit(1, ScreenChoice::None),
            submit(2, include),
            submit(3, screen()),
            submit(4, ScreenChoice::None),
        ];
        assert_eq!(
            read(frames, 0, registration).await,
            (Ended::Lost, vec![plain(1), refused(2), typed(3), plain(4)]),
            "registration: {}",
            registration.is_some()
        );
    }
}

/// A screen turn takes the last of the pending turns' room, and one more ends the pair as a plain
/// turn would. Mutation: the screen arm drops a turn the queue has no room for.
#[tokio::test]
async fn a_screen_turn_fills_the_last_pending_place_and_one_more_ends_the_pair() {
    assert_eq!(
        read(vec![submit(1, screen())], MAX_PENDING_TURNS - 1, None).await,
        (Ended::Lost, vec![typed(1)])
    );
    assert_eq!(
        read(vec![submit(1, screen())], MAX_PENDING_TURNS, None).await,
        (Ended::Broken("turns sent faster than taken"), vec![])
    );
}

/// A screen submit with a zero offer revision, one short of its fields, or cut off by the stream's
/// end ends the pair after the turns before it: it isn't taken, nor is a turn after it. Mutation:
/// the reader skips a frame that doesn't decode.
#[tokio::test]
async fn a_malformed_or_truncated_screen_submit_is_never_taken() {
    let whole = submit(2, screen());
    let notice = HEADER_LEN + 8;
    assert_eq!(whole[notice], 1, "the offer revision's byte");
    let mut zero = whole.clone();
    zero[notice] = 0;
    let short = [
        &u32::try_from(whole.len() - HEADER_LEN - 1)
            .expect("small")
            .to_le_bytes()[..],
        &whole[HEADER_LEN..whole.len() - 1],
    ]
    .concat();
    let cut = whole[..whole.len() - 1].to_vec();
    for frames in [
        vec![
            submit(1, ScreenChoice::None),
            zero,
            submit(3, ScreenChoice::None),
        ],
        vec![
            submit(1, ScreenChoice::None),
            short,
            submit(3, ScreenChoice::None),
        ],
        vec![submit(1, ScreenChoice::None), cut],
    ] {
        assert_eq!(read(frames, 0, None).await, (Ended::Lost, vec![plain(1)]));
    }
}

/// A screen submit on a queued pair before its audio registration ends the pair as any turn
/// would, and is never taken. Mutation: the screen arm before the registration check.
#[tokio::test]
async fn a_screen_turn_before_queued_registration_ends_the_pair() {
    assert_eq!(
        read(vec![submit(1, screen())], 0, Some(Registration::Awaiting)).await,
        (
            Ended::Broken("turn before queued audio registration"),
            vec![]
        )
    );
}

/// Stopping pictured turns is taken and ignored while every screen turn is refused: it neither
/// ends the pair nor reaches the coordinator. Mutation: it ends the pair.
#[test]
fn cancel_pictured_is_ignored() {
    use kumochi_protocol::message::ControlToBrain;
    let cancel = ControlToBrain::CancelPictured { through: 7 };
    assert_eq!(super::controls::control_input(cancel), Ok(None));
}

//! An attempt's wait for a text profile still being probed: each way it ends.

use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use kumochi_protocol::message::TextMetricsV1;

use super::{DrawingText, LinkEvent, LinkHandle, TextSample, TextWait};

const WAIT: Duration = Duration::from_secs(5);

/// A profile no shaper made, valid in every field.
const PROFILE: TextMetricsV1 = TextMetricsV1 {
    advances: [600; 95],
    line_height: 1200,
    range_maxima: [1024, 1536, 2048],
};

struct Waiting {
    link: LinkHandle,
    answer: Sender<TextMetricsV1>,
    ui: Receiver<LinkEvent>,
    result: mpsc::Receiver<Option<DrawingText>>,
    by: Instant,
    first_park_until: Instant,
}

fn waiting(within: Duration) -> Waiting {
    let link = LinkHandle::detached();
    let shared = Arc::clone(&link.shared);
    let (events, ui) = async_channel::unbounded();
    let (answer, probe) = async_channel::bounded(1);
    let (parked, entered) = mpsc::channel();
    let (done, result) = mpsc::channel();
    thread::spawn(move || {
        let by = Instant::now() + within;
        let sample = TextWait::start(
            |deadline| TextSample {
                snapshot: DrawingText {
                    font_family: Some(Arc::from("Test Family")),
                    profile: None,
                },
                pending: Some((probe, deadline + 2 * WAIT)),
            },
            by,
            &shared,
            &events,
        )
        .unwrap();
        let mut first = Some(parked);
        let text = sample.wait(|left| {
            if let Some(parked) = first.take() {
                parked.send((by, Instant::now() + left)).unwrap();
            }
            thread::park_timeout(left);
        });
        done.send(text).ok();
    });
    let (by, first_park_until) = entered.recv_timeout(WAIT).expect("the link is waiting");
    Waiting {
        link,
        answer,
        ui,
        result,
        by,
        first_park_until,
    }
}

fn snapshot(result: &mpsc::Receiver<Option<DrawingText>>) -> Option<TextMetricsV1> {
    let text = result
        .recv_timeout(WAIT)
        .expect("wait ended")
        .expect("still connecting");
    assert_eq!(text.font_family.as_deref(), Some("Test Family"));
    text.profile
}

#[test]
fn a_held_probe_ends_the_wait_with_its_snapshot_when_the_link_quits() {
    let wait = waiting(2 * WAIT);
    assert!(wait.link.begin_quit());
    assert_eq!(snapshot(&wait.result), None);
}

#[test]
fn a_profile_answered_after_quit_is_not_asked_for() {
    let link = LinkHandle::detached();
    let (events, _ui) = async_channel::unbounded();
    let (answer, probe) = async_channel::bounded(1);
    let wait = TextWait::start(
        |by| TextSample {
            snapshot: DrawingText::default(),
            pending: Some((probe, by)),
        },
        Instant::now() + WAIT,
        &link.shared,
        &events,
    )
    .unwrap();
    assert!(link.begin_quit());
    answer.try_send(PROFILE).unwrap();
    assert_eq!(wait.settle().unwrap().profile, None);
}

#[test]
fn a_held_probe_ends_the_wait_when_the_ui_drops_the_link() {
    let wait = waiting(2 * WAIT);
    drop(wait.ui);
    assert!(wait.result.recv_timeout(WAIT).unwrap().is_none());
}

#[test]
fn a_held_probe_is_waited_for_until_the_attempts_deadline_and_not_after() {
    // Timing is under test: the wait must end on the deadline, not before it or never.
    let wait = waiting(Duration::from_millis(100));
    assert_eq!(snapshot(&wait.result), None);
    assert!(Instant::now() >= wait.by);
}

#[test]
fn the_probes_answer_ends_the_wait_with_its_profile() {
    let wait = waiting(2 * WAIT);
    assert!(wait.first_park_until >= wait.by, "no periodic wake");
    wait.answer.try_send(PROFILE).unwrap();
    assert_eq!(snapshot(&wait.result), Some(PROFILE));
}

#[test]
fn a_probe_ending_without_an_answer_keeps_the_family() {
    let wait = waiting(2 * WAIT);
    drop(wait.answer);
    assert_eq!(snapshot(&wait.result), None);
}

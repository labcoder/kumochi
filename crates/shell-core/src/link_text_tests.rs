//! An attempt's wait for a text profile still being probed: each way it ends.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use async_channel::Sender;
use kumochi_protocol::message::TextMetricsV1;

use super::{DrawingText, LinkEvent, QUIT_INPUT, Shared, settled_text};

const WAIT: Duration = Duration::from_secs(10);

/// A profile no shaper made, valid in every field.
const PROFILE: TextMetricsV1 = TextMetricsV1 {
    advances: [600; 95],
    line_height: 1200,
    range_maxima: [1024, 1536, 2048],
};

fn held() -> DrawingText {
    DrawingText {
        probing: true,
        ..DrawingText::default()
    }
}

fn answered() -> DrawingText {
    DrawingText {
        profile: Some(PROFILE),
        ..DrawingText::default()
    }
}

fn quit(shared: &Shared) {
    shared.input.fetch_or(QUIT_INPUT, Ordering::SeqCst);
}

/// The wait's snapshot as its profile and whether a probe was out, from its own thread, so a wait
/// that never ends fails after `WAIT` instead of hanging; `Timeout` when it didn't end by then.
fn waited(
    mut text: impl FnMut(Instant) -> DrawingText + Send + 'static,
    by: Instant,
    shared: Arc<Shared>,
    events: Sender<LinkEvent>,
) -> Result<Option<(Option<TextMetricsV1>, bool)>, mpsc::RecvTimeoutError> {
    let (done, result) = mpsc::channel();
    thread::spawn(move || {
        let text = settled_text(&mut text, by, &shared, &events);
        done.send(text.map(|text| (text.profile, text.probing)))
            .ok()
    });
    result.recv_timeout(WAIT)
}

/// Counts each ask and answers it with `answer`, given the ask's index from zero.
fn counted(
    mut answer: impl FnMut(usize) -> DrawingText + Send + 'static,
) -> (
    Arc<AtomicUsize>,
    impl FnMut(Instant) -> DrawingText + Send + 'static,
) {
    let asks = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asks);
    (asks, move |_| answer(count.fetch_add(1, Ordering::SeqCst)))
}

#[test]
fn a_held_probe_ends_the_wait_with_its_snapshot_when_the_link_quits() {
    let shared = Arc::new(Shared::default());
    let (events, _ui) = async_channel::unbounded();
    let quitter = Arc::clone(&shared);
    let (asks, text) = counted(move |ask| {
        if ask == 2 {
            quit(&quitter);
        }
        held()
    });
    let result = waited(text, Instant::now() + 2 * WAIT, shared, events);
    assert_eq!(
        (result, asks.load(Ordering::SeqCst)),
        (Ok(Some((None, true))), 3)
    );
}

#[test]
fn a_profile_answered_after_quit_is_not_asked_for() {
    let shared = Arc::new(Shared::default());
    let (events, _ui) = async_channel::unbounded();
    let quitter = Arc::clone(&shared);
    let (asks, text) = counted(move |ask| match ask {
        0 => held(),
        1 => {
            quit(&quitter);
            held()
        }
        _ => answered(),
    });
    let result = waited(text, Instant::now() + 2 * WAIT, shared, events);
    assert_eq!(
        (result, asks.load(Ordering::SeqCst)),
        (Ok(Some((None, true))), 2)
    );
}

#[test]
fn a_held_probe_ends_the_wait_when_the_ui_drops_the_link() {
    let (events, ui) = async_channel::unbounded();
    let mut ui = Some(ui);
    let (asks, text) = counted(move |ask| {
        if ask == 1 {
            drop(ui.take());
        }
        held()
    });
    let result = waited(text, Instant::now() + 2 * WAIT, Arc::default(), events);
    assert_eq!((result, asks.load(Ordering::SeqCst)), (Ok(None), 2));
}

#[test]
fn a_held_probe_is_waited_for_until_the_attempts_deadline_and_not_after() {
    // Timing is under test: the wait must end on the 50 ms deadline, not before it or never.
    let (events, _ui) = async_channel::unbounded();
    let by = Instant::now() + Duration::from_millis(50);
    let result = waited(|_| held(), by, Arc::default(), events);
    assert_eq!(
        (result, Instant::now() >= by),
        (Ok(Some((None, true))), true)
    );
}

#[test]
fn the_probes_answer_ends_the_wait_with_its_profile() {
    let (events, _ui) = async_channel::unbounded();
    let (asks, text) = counted(|ask| if ask < 2 { held() } else { answered() });
    let result = waited(text, Instant::now() + 2 * WAIT, Arc::default(), events);
    assert_eq!(
        (result, asks.load(Ordering::SeqCst)),
        (Ok(Some((Some(PROFILE), false))), 3)
    );
}

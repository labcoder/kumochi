//! The daily check and its switch, driven through the brain against a server of the test's own
//! on `127.0.0.1:0`.

use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::time::Duration;

use kumochi_protocol::message::{ControlToShell, ErrorKey, SettingsOp, UpdateCheck, UpdateView};
use kumochi_protocol::update::Version;
use tokio::sync::{Notify, mpsc};
use tokio::time::{Instant, timeout};

use super::{Brain, Updates};
use crate::config::UpdateState;
use crate::config::tuning::UpdateTuning;
use crate::runtime::Link;
use crate::runtime::data::DataQueue;
use crate::test_support::{self, Scratch};
use crate::update::Source;
use crate::update::tests::{Reply, Server, answer, served, source};

/// How long a test waits to be sure something didn't happen.
const QUIET: Duration = Duration::from_millis(300);
/// The most a test waits, so a regression fails rather than hangs.
const BOUND: Duration = Duration::from_secs(10);
const DAY: Duration = Duration::from_hours(24);
/// What the test brain's clock says.
const NOW: u64 = 1_800_000_000;

/// A brain that updates itself from `source`, first after `first_check`.
fn updating(scratch: &Scratch, source: Source, first_check: Duration) -> Brain {
    let mut brain = test_support::brain(scratch, "");
    let tuning = UpdateTuning {
        first_check,
        check_every: DAY,
        answer: Duration::from_secs(5),
    };
    brain.update = Updates::new(Some(source), tuning, brain.config.update_state(), Some(NOW));
    brain
}

/// What the profile keeps after an answer with `serial`, read at `NOW`, that offered `newer`.
fn kept(serial: u64, newer: Option<&str>) -> UpdateState {
    UpdateState {
        serial,
        checked: Some(NOW),
        newer: newer.map(|version| Version::parse(version).expect("a version")),
    }
}

/// Forgets what the brain holds in memory about updates, as a restart at `now` does.
fn restart(brain: &mut Brain, now: u64) {
    let (source, tuning) = (brain.update.source.take(), brain.update.tuning);
    brain.update = Updates::new(source, tuning, brain.config.update_state(), Some(now));
}

/// Every update view and error sent so far.
fn told(frames: &mut mpsc::Receiver<Vec<u8>>) -> Vec<ControlToShell> {
    use kumochi_protocol::frame;

    std::iter::from_fn(|| frames.try_recv().ok())
        .map(|bytes| frame::decode::<ControlToShell>(&bytes[frame::HEADER_LEN..]).expect("decodes"))
        .filter(|frame| matches!(frame, ControlToShell::Update(_) | ControlToShell::Error(_)))
        .collect()
}

/// What the shell is told while the switch is on.
fn view(checked: Option<u64>, newer: Option<&str>, check: UpdateCheck) -> ControlToShell {
    ControlToShell::Update(shown(checked, newer, check))
}

/// What the shell is told once the switch is off, before any answer.
fn off() -> ControlToShell {
    ControlToShell::Update(UpdateView {
        automatic: false,
        ..shown(None, None, UpdateCheck::Idle)
    })
}

fn shown(checked: Option<u64>, newer: Option<&str>, check: UpdateCheck) -> UpdateView {
    UpdateView {
        automatic: true,
        checked,
        newer: newer.map(str::to_owned),
        check,
        page: "https://example.test/get".to_owned(),
    }
}

/// Sends one settings change and lets its write settle.
async fn change(brain: &mut Brain, link: &mut Link<'_, '_>, op: SettingsOp) {
    assert!(brain.queue_settings(op, Some(link)).is_ok());
    brain.pump_settings(Some(link)).expect("pumped");
    settle(brain, link).await;
}

async fn settle(brain: &mut Brain, link: &mut Link<'_, '_>) {
    while brain.config_write.is_some() {
        let done = crate::runtime::settings::written(&mut brain.config_write).await;
        brain.settings_done(done, Some(link)).expect("settled");
    }
}

/// Lets the brain act on its updates' next event, as its loops do.
async fn step(brain: &mut Brain, link: &mut Link<'_, '_>) {
    let checked = timeout(BOUND, brain.update.next(&brain.config))
        .await
        .expect("an update event");
    brain.update_event(checked, Some(link)).expect("handled");
    settle(brain, link).await;
}

/// Presses Check for updates and gives the last view told once the check has ended.
async fn pressed(
    brain: &mut Brain,
    link: &mut Link<'_, '_>,
    frames: &mut mpsc::Receiver<Vec<u8>>,
) -> ControlToShell {
    change(brain, link, SettingsOp::CheckForUpdates).await;
    step(brain, link).await;
    told(frames).pop().expect("a view")
}

/// Nothing is asked before the first check is due, and one request is made once it is. What the
/// answer leaves is saved, so a brain started later waits out the rest of the day. Without the
/// wait in `Updates::next`, the request comes at start. A last answer in the future, left by a
/// clock that was wrong once, doesn't put the next check off by a day at every start, and isn't
/// shown as the last check.
#[tokio::test(start_paused = true)]
async fn nothing_is_asked_before_the_first_check_is_due_and_once_after() {
    let server = Server::start(vec![served(&answer(3, "9.0.0"))]);
    let scratch = Scratch::new("update-due");
    let mut brain = updating(&scratch, source(&server), Duration::from_mins(5));
    // On the timer alone, which moves only as far as this test waits: nothing is due a moment
    // before the five minutes are over, and the check is due a moment after.
    let almost = Duration::from_millis(299_999);
    let early = timeout(almost, brain.update.next(&brain.config)).await;
    assert!(early.is_err(), "due before its time");
    assert!(brain.update.check.is_none());
    let due = timeout(Duration::from_millis(2), brain.update.next(&brain.config)).await;
    assert!(matches!(due, Ok(None)), "not due at its time");
    assert_eq!(
        server.accepted.load(Ordering::SeqCst),
        0,
        "asked before it was due"
    );
    tokio::time::resume();

    // Through the brain's own loop, until what the answer leaves is saved.
    timeout(BOUND, async {
        while brain.config.update_state() != kept(3, Some("9.0.0")) {
            assert!(timeout(QUIET / 10, brain.idle()).await.is_err());
        }
    })
    .await
    .expect("the check was made and what it left saved");
    assert_eq!(server.accepted.load(Ordering::SeqCst), 1, "asked once");
    assert!(brain.update.check.is_none());
    assert!(brain.update.due > Instant::now() + DAY - BOUND);

    restart(&mut brain, NOW + 60);
    let passed = DAY.saturating_sub(brain.update.due - Instant::now());
    let minute = Duration::from_mins(1);
    assert!(passed >= minute && passed < minute + BOUND, "{passed:?}");
    restart(&mut brain, NOW - 60);
    assert!(
        brain.update.due <= Instant::now() + brain.update.tuning.first_check,
        "a last answer in the future counts as none"
    );
    assert_eq!(brain.update.state.checked, None, "and isn't shown");
    brain.close().await;
}

/// With the switch off the server sees no connection, by the day or by a press, and turning it
/// off ends a check that is asking at once, not when its answer's time runs out. Without the
/// switch's test in `Updates::next` a request is made; without the abort in `update_switched`
/// the check goes on.
#[tokio::test]
async fn the_switch_off_asks_nothing_and_ends_a_check_that_is_asking() {
    let stalled = Reply {
        wire: Vec::new(),
        hold: true,
    };
    let mut server = Server::start(vec![stalled]);
    let scratch = Scratch::new("update-switch");
    let mut brain = updating(&scratch, source(&server), Duration::ZERO);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);

    change(&mut brain, &mut link, SettingsOp::SetAutoUpdate(false)).await;
    assert_eq!(told(&mut frames), [off()]);
    change(&mut brain, &mut link, SettingsOp::CheckForUpdates).await;
    assert_eq!(
        told(&mut frames),
        [ControlToShell::Error(ErrorKey::SettingsRefused.into())]
    );
    assert!(timeout(QUIET, brain.idle()).await.is_err());
    assert_eq!(server.accepted.load(Ordering::SeqCst), 0, "asked while off");

    change(&mut brain, &mut link, SettingsOp::SetAutoUpdate(true)).await;
    change(&mut brain, &mut link, SettingsOp::CheckForUpdates).await;
    assert_eq!(
        told(&mut frames),
        [
            view(None, None, UpdateCheck::Idle),
            view(None, None, UpdateCheck::Running)
        ]
    );
    timeout(BOUND, server.requests.recv())
        .await
        .expect("the check asked")
        .expect("a request");
    let asking = brain
        .update
        .check
        .as_ref()
        .expect("a check")
        .0
        .abort_handle();
    change(&mut brain, &mut link, SettingsOp::SetAutoUpdate(false)).await;
    assert_eq!(told(&mut frames), [off()]);
    assert!(brain.update.check.is_none());
    // The reply never comes, so left alone the check lasts the answer's whole five seconds.
    timeout(Duration::from_secs(2), async {
        while !asking.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the check ended with the switch");
    brain.close().await;
}

/// A check pressed while the daily one is asking joins it: the server sees one request, and when
/// that brings no answer the person is told. Without the promotion in `check_for_updates` the
/// press is lost and nothing is said.
#[tokio::test]
async fn a_check_pressed_while_the_daily_one_asks_joins_it_and_says_how_it_ended() {
    let stalled = Reply {
        wire: Vec::new(),
        hold: true,
    };
    let mut server = Server::start(vec![stalled]);
    let accepted = std::sync::Arc::clone(&server.accepted);
    let scratch = Scratch::new("update-joined");
    let mut brain = updating(&scratch, source(&server), Duration::ZERO);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);

    // The daily check, due at once here, asks and gets no reply yet.
    step(&mut brain, &mut link).await;
    timeout(BOUND, server.requests.recv())
        .await
        .expect("the daily check asked")
        .expect("a request");
    change(&mut brain, &mut link, SettingsOp::CheckForUpdates).await;
    // The server goes away without a reply.
    drop(server);
    step(&mut brain, &mut link).await;
    assert_eq!(
        told(&mut frames),
        [
            view(None, None, UpdateCheck::Running),
            view(None, None, UpdateCheck::Failed)
        ]
    );
    assert_eq!(accepted.load(Ordering::SeqCst), 1, "one request for both");
    brain.close().await;
}

/// A check the person pressed for says when it got no answer, and the next one waits a day. A
/// daily check that fails says nothing. Without `pressed`, either both speak or neither does.
#[tokio::test]
async fn only_a_pressed_check_says_that_it_got_no_answer() {
    let closed = source(&Server::start(vec![]));
    let scratch = Scratch::new("update-failed");
    let mut brain = updating(&scratch, closed, Duration::ZERO);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);

    // The daily check, due at once here.
    step(&mut brain, &mut link).await;
    step(&mut brain, &mut link).await;
    assert_eq!(
        told(&mut frames),
        [
            view(None, None, UpdateCheck::Running),
            view(None, None, UpdateCheck::Idle)
        ]
    );
    assert!(
        brain.update.due > Instant::now() + DAY - BOUND,
        "it waits a day"
    );
    assert!(
        timeout(QUIET, brain.update.next(&brain.config))
            .await
            .is_err()
    );

    change(&mut brain, &mut link, SettingsOp::CheckForUpdates).await;
    step(&mut brain, &mut link).await;
    assert_eq!(
        told(&mut frames),
        [
            view(None, None, UpdateCheck::Running),
            view(None, None, UpdateCheck::Failed)
        ]
    );
    brain.open(&mut link).expect("a shell connected");
    assert!(
        told(&mut frames).contains(&view(None, None, UpdateCheck::Failed)),
        "a new shell hears where updates stand"
    );
    brain.close().await;
}

/// An answer is told with its time, and a version only when it's higher than this copy's. One
/// older than the profile accepted changes nothing: not the serial, the time or the version.
/// The version is kept, so a copy that restarts within the day doesn't say it's up to date, and
/// forgotten once this copy has reached it.
#[tokio::test]
async fn an_answer_is_told_and_a_replayed_one_changes_nothing() {
    let server = Server::start(vec![
        served(&answer(6, "9.0.0")),
        served(&answer(5, "9.9.9")),
        served(&answer(7, "0.0.1")),
    ]);
    let scratch = Scratch::new("update-answer");
    let mut brain = updating(&scratch, source(&server), Duration::ZERO);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);

    assert_eq!(
        pressed(&mut brain, &mut link, &mut frames).await,
        view(Some(NOW), Some("9.0.0"), UpdateCheck::Idle)
    );
    restart(&mut brain, NOW);
    brain.open(&mut link).expect("a shell connected");
    assert!(
        told(&mut frames).contains(&view(Some(NOW), Some("9.0.0"), UpdateCheck::Idle)),
        "a restarted copy still knows of the newer version"
    );
    assert_eq!(
        pressed(&mut brain, &mut link, &mut frames).await,
        view(Some(NOW), Some("9.0.0"), UpdateCheck::Failed)
    );
    assert_eq!(brain.config.update_state(), kept(6, Some("9.0.0")));
    assert_eq!(
        pressed(&mut brain, &mut link, &mut frames).await,
        view(Some(NOW), None, UpdateCheck::Idle)
    );
    assert_eq!(brain.config.update_state(), kept(7, None));
    let reached = kept(7, Some(env!("CARGO_PKG_VERSION")));
    let installed = Updates::new(None, brain.update.tuning, reached, Some(NOW));
    assert_eq!(installed.state.newer, None, "this copy is that version now");
    brain.close().await;
}

/// A copy that doesn't update itself, as every copy is until the address is settled: it asks
/// nothing, tells the shell nothing and refuses the switch. Without the source's test, such a
/// copy would save a switch that does nothing.
#[tokio::test]
async fn a_copy_that_does_not_update_itself_asks_nothing_and_has_no_switch() {
    assert!(
        Source::compiled().is_none(),
        "no address is compiled in yet"
    );
    let scratch = Scratch::new("update-none");
    let mut brain = test_support::brain(&scratch, "");
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);

    brain.open(&mut link).expect("a shell connected");
    assert_eq!(told(&mut frames), []);
    for op in [
        SettingsOp::SetAutoUpdate(false),
        SettingsOp::CheckForUpdates,
    ] {
        change(&mut brain, &mut link, op).await;
        assert_eq!(
            told(&mut frames),
            [ControlToShell::Error(ErrorKey::SettingsRefused.into())]
        );
    }
    assert!(brain.config.auto_update(), "nothing was saved");
    brain.update.due = Instant::now();
    assert!(
        timeout(QUIET, brain.update.next(&brain.config))
            .await
            .is_err()
    );
    assert!(brain.update.check.is_none());
    brain.close().await;
}

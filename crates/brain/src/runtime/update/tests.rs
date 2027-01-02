//! The daily check and its switch, driven through the brain against a server of the test's own
//! on `127.0.0.1:0`.

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;
use std::time::Duration;

use kumochi_protocol::message::{
    ControlToShell, ErrorKey, SettingsOp, UpdateCheck, UpdateDownload, UpdateView,
};
use kumochi_protocol::update::{File, Version};
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::{Instant, timeout};

use super::{Asked, Brain, Connections, Download, Event, NAP, Updates};
use crate::config::UpdateState;
use crate::config::tuning::UpdateTuning;
use crate::connections::clock::{Clock, FixedClock};
use crate::coordinator::EraseKey;
use crate::runtime::Link;
use crate::runtime::data::DataQueue;
use crate::test_support::{self, Scratch};
#[cfg(windows)]
use crate::update::FOLDER;
use crate::update::tests::{Reply, Server, answer, held, named, offer, replace, served, source};
use crate::update::{OFFER, REVIEWS_FOLDER, Source};
use crate::voice::download::{FetchPhase, Progress};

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
    // The store made the folder; a download needs it private, as the product's own is.
    #[cfg(unix)]
    std::fs::set_permissions(
        scratch.dir(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .expect("a private folder");
    let tuning = UpdateTuning {
        first_check,
        check_every: DAY,
        answer: Duration::from_secs(5),
        download: 1024,
    };
    brain.update = Updates::new(
        Some(source),
        tuning,
        brain.config.update_state(),
        Arc::new(FixedClock(NOW)),
        scratch.dir(),
        &mut brain.account.connections,
    );
    brain
}

/// What the profile keeps after an answer with `serial`, read at `NOW`, that offered `newer`.
fn kept(serial: u64, newer: Option<&str>) -> UpdateState {
    UpdateState {
        serial,
        checked: Some(NOW),
        newer: newer.map(|version| Version::parse(version).expect("a version")),
        tried: None,
    }
}

/// Forgets what the brain holds in memory about updates, as a restart at `now` does.
fn restart(brain: &mut Brain, now: u64) {
    let (state, update) = (brain.config.update_state(), &mut brain.update);
    *update = Updates::new(
        update.source.take(),
        update.tuning,
        state,
        Arc::new(FixedClock(now)),
        brain.profile.data_dir(),
        &mut brain.account.connections,
    );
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
        download: UpdateDownload::None,
        page: "https://example.test/get".to_owned(),
        tried: 0,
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
    let server = Server::start(vec![served(&crate::update::tests::reviews(3, &[]))]);
    let scratch = Scratch::trusted("update-due");
    let mut brain = updating(&scratch, source(&server), Duration::from_mins(5));
    // On the timer alone, which moves only as far as this test waits: nothing is due a moment
    // before the five minutes are over, and the check is due a moment after.
    let almost = Duration::from_millis(299_999);
    let early = timeout(almost, brain.update.next(&brain.config)).await;
    assert!(early.is_err(), "due before its time");
    assert!(brain.update.check.is_none());
    let due = timeout(Duration::from_millis(2), brain.update.next(&brain.config)).await;
    assert!(matches!(due, Ok(Event::Due)), "not due at its time");
    assert_eq!(
        server.accepted.load(Ordering::SeqCst),
        0,
        "asked before it was due"
    );
    tokio::time::resume();

    // Through the brain's own loop, until what the answer leaves is saved.
    timeout(BOUND, async {
        while brain.config.update_state() != kept(3, None) {
            assert!(timeout(QUIET / 10, brain.idle()).await.is_err());
        }
    })
    .await
    .expect("the check was made and what it left saved");
    assert_eq!(server.accepted.load(Ordering::SeqCst), 1, "asked once");
    assert!(brain.update.check.is_none());
    assert!(brain.update.due.0 > Instant::now() + DAY - BOUND);

    restart(&mut brain, NOW + 60);
    if cfg!(any(windows, target_os = "macos")) {
        let passed = DAY.saturating_sub(brain.update.due.0 - Instant::now());
        let minute = Duration::from_mins(1);
        assert!(passed >= minute && passed < minute + BOUND, "{passed:?}");
    } else {
        assert_eq!(
            brain.update.due.1,
            Some(NOW + 60 + 300),
            "no protected storage"
        );
    }
    restart(&mut brain, NOW - 60);
    assert!(
        brain.update.due.0 <= Instant::now() + brain.update.tuning.first_check,
        "a last answer in the future counts as none"
    );
    assert_eq!(brain.update.state.checked, None, "and isn't shown");
    brain.close().await;
}

#[tokio::test]
async fn a_failed_list_write_keeps_the_serial_but_rechecks_soon_after_restart() {
    use crate::update::tests::reviews;

    let server = Server::start(vec![served(&reviews(7, &["claude-next"]))]);
    let scratch = Scratch::trusted("update-list-write");
    let first = Duration::from_mins(5);
    let mut brain = updating(&scratch, source(&server), first);
    let folder = scratch.dir().join(REVIEWS_FOLDER);
    std::fs::write(&folder, b"not a directory").unwrap();
    brain.check_for_updates(Asked::Pressed, None).unwrap();
    let event = timeout(BOUND, brain.update.next(&brain.config))
        .await
        .unwrap();
    brain.update_event(event, None).unwrap();
    brain.drain_settings().await;
    brain.close().await;

    std::fs::remove_file(folder).unwrap();
    let brain = updating(&scratch, source(&server), first);
    assert_eq!(brain.update.state, kept(7, None));
    assert_eq!(brain.update.due.1, Some(NOW + first.as_secs()));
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
        brain.update.due.0 > Instant::now() + DAY - BOUND,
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

    let known = || view(Some(NOW), Some("9.0.0"), UpdateCheck::Idle);
    assert_eq!(
        pressed(&mut brain, &mut link, &mut frames).await,
        with(known(), UpdateDownload::Fetching(0))
    );
    // The answer's file is at an address off the list, which isn't asked.
    assert_eq!(
        fetched(&mut brain, &mut link, &mut frames).await,
        with(known(), UpdateDownload::Cut)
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
    let clock = Arc::new(FixedClock(NOW));
    let installed = Updates::new(
        None,
        brain.update.tuning,
        reached,
        clock,
        scratch.dir(),
        &mut Connections::default(),
    );
    assert_eq!(installed.state.newer, None, "this copy is that version now");
    brain.close().await;
}

#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage on Windows or Mac: `cargo test -p kumochi-brain --lib runtime::update::tests`"
)]
async fn reviewed_models_cached_before_a_manual_upgrade_cannot_hide_a_builtin() {
    use crate::update::tests::reviews_for;

    let older = reviews_for(7, "0.0.1", &["claude-next"]);
    let models = Box::pin(after_restart(&older)).await;
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].slug.as_str(), "claude-haiku-5-5");
}

#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage on Windows or Mac: `cargo test -p kumochi-brain --lib runtime::update::tests`"
)]
async fn reviewed_models_survive_restart_with_checks_off_before_the_key_arrives() {
    use crate::update::tests::reviews;

    let current = reviews(7, &["claude-next"]);
    let models = Box::pin(after_restart(&current)).await;
    assert!(
        models.is_empty(),
        "the signed list excludes the key's Haiku"
    );
}

async fn after_restart(signed: &str) -> Vec<kumochi_protocol::message::ModelInfo> {
    use crate::runtime::connections::verified_accounts;

    let server = Server::start(vec![served(signed)]);
    let scratch = Scratch::trusted("update-before-key");
    let mut brain = updating(&scratch, source(&server), DAY);
    brain.check_for_updates(Asked::Pressed, None).unwrap();
    let event = timeout(BOUND, brain.update.next(&brain.config))
        .await
        .unwrap();
    brain.update_event(event, None).unwrap();
    brain
        .queue_settings(SettingsOp::SetAutoUpdate(false), None)
        .unwrap();
    brain.drain_settings().await;
    brain.close().await;
    let (account, _, _) = verified_accounts(&scratch).await;
    let mut brain = test_support::brain_with(&scratch, "", account);
    assert!(!brain.config.auto_update());
    assert_eq!(brain.config.update_state().serial, 7);
    brain.update.source = Some(source(&server));
    restart(&mut brain, NOW);
    let key = &mut brain.account.connections;
    key.connected();
    let models = key.models_unsent().unwrap();
    assert_eq!(server.accepted.load(Ordering::SeqCst), 1);
    brain.close().await;
    models
}

/// A copy that doesn't update itself, as every Dev and Gate build is: it asks nothing, tells
/// the shell nothing and refuses the switch. Without the source's test, such a copy would save
/// a switch that does nothing.
#[tokio::test]
async fn a_copy_that_does_not_update_itself_asks_nothing_and_has_no_switch() {
    assert!(
        Source::compiled().is_none(),
        "only Kumochi itself has the address"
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
    brain.update.wait(Duration::ZERO);
    assert!(
        timeout(QUIET, brain.update.next(&brain.config))
            .await
            .is_err()
    );
    assert!(brain.update.check.is_none());
    brain.close().await;
}

/// `view` with the newer version's file where `download` says.
fn with(view: ControlToShell, download: UpdateDownload) -> ControlToShell {
    match view {
        ControlToShell::Update(view) => ControlToShell::Update(UpdateView { download, ..view }),
        other => other,
    }
}

fn assert_review_saved(scratch: &Scratch, serial: u64) {
    let mut state = kept(serial, None);
    assert!(
        crate::update::reviews(scratch.dir(), &mut state).is_some() && state.serial == serial,
        "the signed reviews at serial {serial} were saved"
    );
}

/// A server that offers `body` at its own address: an answer before each of `files`, which
/// are its replies when that address is asked, and one more after them.
fn offering(body: &str, files: Vec<Reply>) -> Server {
    Server::start_with(|base| {
        let file = named(&base.join("file").expect("address"), body.as_bytes());
        let offered = || served(&offer(4, "9.0.0", &file));
        let mut replies: Vec<Reply> = files
            .into_iter()
            .flat_map(|file| [offered(), file])
            .collect();
        replies.push(offered());
        replies
    })
}

/// Steps the brain until it says the download is no longer on its way, and gives that view.
async fn fetched(
    brain: &mut Brain,
    link: &mut Link<'_, '_>,
    frames: &mut mpsc::Receiver<Vec<u8>>,
) -> ControlToShell {
    loop {
        step(brain, link).await;
        match told(frames).pop() {
            Some(ControlToShell::Update(view))
                if matches!(view.download, UpdateDownload::Fetching(_)) => {}
            Some(view) => return view,
            None => {}
        }
    }
}

/// Waits until the unfinished file `part` holds `arrived` bytes. Only its length is asked:
/// Windows lets no one else read a part while its download holds it.
async fn arrived(part: &Path, arrived: u64) {
    timeout(BOUND, async {
        while std::fs::metadata(part).map_or(0, |part| part.len()) != arrived {
            tokio::time::sleep(QUIET / 10).await;
        }
    })
    .await
    .expect("the first bytes arrived");
}

/// A brain shutting down.
type Closing = std::pin::Pin<Box<dyn Future<Output = crate::runtime::Shutdown> + Send>>;

/// Waits until `task`, told to end, has ended; left alone it lasts the reply's five seconds.
async fn ended(task: &tokio::task::AbortHandle) {
    timeout(Duration::from_secs(2), async {
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("it ended at once");
}

/// A newer version an answer offers is fetched while the shell hears how far it is, and is kept
/// once it is what the answer named. A copy that starts again says at once that it is ready,
/// from the signed offer kept beside it, and doesn't wait out the day: its first check finds
/// the file whole and asks for no byte of it again. The shell hears how often its install was
/// tried, and an answer with nothing newer removes the file. Without the fetch in
/// `update_checked` nothing is downloaded; without `kept` in `Updates::new` the restarted copy
/// offers no Restart to update until its first check, and never with the switch off; without
/// the clearing every installed version would leave its download behind.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib runtime::update::tests`"
)]
async fn a_newer_version_is_fetched_and_found_whole_after_a_restart() {
    let server = offering("a newer version", vec![served("a newer version")]);
    let scratch = Scratch::trusted("update-fetched");
    let mut brain = updating(&scratch, source(&server), Duration::ZERO);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let known = || view(Some(NOW), Some("9.0.0"), UpdateCheck::Idle);

    assert_eq!(
        pressed(&mut brain, &mut link, &mut frames).await,
        with(known(), UpdateDownload::Fetching(0))
    );
    assert_eq!(
        fetched(&mut brain, &mut link, &mut frames).await,
        with(known(), UpdateDownload::Ready)
    );
    assert_review_saved(&scratch, 4);
    let whole = held(&scratch, b"a newer version").0;
    assert_eq!(std::fs::read(&whole).expect("the file"), b"a newer version");

    restart(&mut brain, NOW + 60);
    assert!(
        brain.update.due.0 <= Instant::now(),
        "a known newer version doesn't wait out the day"
    );
    brain.open(&mut link).expect("a shell connected");
    let ready_now = with(known(), UpdateDownload::Ready);
    assert!(
        told(&mut frames).contains(&ready_now),
        "ready before a check"
    );
    // The check comes due and brings the same answer.
    step(&mut brain, &mut link).await;
    step(&mut brain, &mut link).await;
    assert_eq!(
        fetched(&mut brain, &mut link, &mut frames).await,
        with(
            view(Some(NOW + 60), Some("9.0.0"), UpdateCheck::Idle),
            UpdateDownload::Ready
        )
    );
    assert_eq!(server.accepted.load(Ordering::SeqCst), 3, "the file once");

    let file = brain.update.offer.clone().expect("offered");
    for (of, tried) in [(file.sha256.clone(), 2), ("another file".to_owned(), 0)] {
        brain.update.state.tried = Some((of, 2));
        brain.tell_update(Some(&mut link)).expect("told");
        let Some(ControlToShell::Update(view)) = told(&mut frames).pop() else {
            panic!("no view");
        };
        assert_eq!(view.tried, tried, "tries count for the file that is here");
    }
    brain
        .update_event(brought(5, "0.0.1", None), Some(&mut link))
        .expect("handled");
    assert!(!whole.exists(), "nothing newer: the download goes");
    // A newer offer the profile would accept, and no file of its own where the download goes.
    let folder = brain.update.folder.clone();
    replace(&folder.join(OFFER), offer(5, "9.0.0", &file).as_bytes());
    for why in ["an offer alone", "a folder in the file's place"] {
        restart(&mut brain, NOW + 120);
        assert_eq!(brain.update.file, UpdateDownload::None, "{why}");
        std::fs::create_dir_all(&whole).expect("a folder");
    }
    brain.close().await;
}

/// Restart to update is kept for the Quit that follows, also when it is read only as the
/// connection ends, and only in a copy that updates itself. Without the test in
/// `control_offline` a press right before Quit would end as a plain Quit.
#[tokio::test]
async fn restart_to_update_is_kept_for_the_quit_that_follows() {
    use kumochi_protocol::message::ControlToBrain;

    let scratch = Scratch::new("update-restart");
    let mut tap = crate::tap::Tap::from_env();
    let mut brain = test_support::brain(&scratch, "");
    brain.control_offline(ControlToBrain::RestartToUpdate, 1, &mut tap);
    assert!(
        !brain.restarts_to_update(),
        "this copy doesn't update itself"
    );
    let closed = source(&Server::start(vec![]));
    let mut brain = updating(&scratch, closed, DAY);
    brain.control_offline(ControlToBrain::Pong, 1, &mut tap);
    assert!(!brain.restarts_to_update(), "nobody asked");
    brain.control_offline(ControlToBrain::RestartToUpdate, 1, &mut tap);
    assert!(brain.restarts_to_update());
    // That connection is lost without its Quit. The next one clears it as it begins, before
    // anything of it is read, so a Quit that is its first word is a plain Quit.
    brain.begin_pair();
    assert!(
        !brain.restarts_to_update(),
        "kept for another connection's Quit"
    );
    brain.close().await;
}

/// A later answer that offers the same file while it is on its way is the one kept beside it
/// once it is whole: an install trusts only an offer at least as late as the last answer the
/// profile accepted. Without `later` the first answer stays, so About says the file is ready
/// and no start installs it.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib runtime::update::tests`"
)]
async fn the_answer_kept_beside_a_file_is_the_latest_that_offered_it() {
    let server = offering("a newer version", vec![served("a newer version")]);
    let scratch = Scratch::trusted("update-later-answer");
    let mut brain = updating(&scratch, source(&server), Duration::ZERO);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let known = view(Some(NOW), Some("9.0.0"), UpdateCheck::Idle);

    assert_eq!(
        pressed(&mut brain, &mut link, &mut frames).await,
        with(known.clone(), UpdateDownload::Fetching(0))
    );
    let file = brain.update.offer.clone().expect("offered");
    brain
        .update_event(brought(6, "9.0.0", Some(&file)), Some(&mut link))
        .expect("handled");
    settle(&mut brain, &mut link).await;
    assert_eq!(
        fetched(&mut brain, &mut link, &mut frames).await,
        with(known, UpdateDownload::Ready)
    );
    assert_eq!(brain.config.update_state().serial, 6);
    assert_review_saved(&scratch, 6);
    let folder = brain.update.folder.clone();
    assert!(
        crate::update::kept(&folder, 6).is_some(),
        "ready, with an offer older than the last answer"
    );
    assert_eq!(server.accepted.load(Ordering::SeqCst), 2, "the file once");
    brain.close().await;
}

/// The shell hears how much of the file is here, in hundredths, each time more is. Without the
/// progress in `Download::next` the row says 0% until the file is whole.
#[tokio::test]
async fn the_shell_hears_how_much_of_the_download_is_here() {
    let scratch = Scratch::new("update-progress");
    let closed = source(&Server::start(vec![]));
    let mut brain = updating(&scratch, closed, DAY);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let (progress, shown) = watch::channel(Progress {
        phase: FetchPhase::Downloading,
        done: 0,
        total: 50,
    });
    brain.update.download = Some(Download {
        task: tokio::spawn(std::future::pending()),
        progress: shown,
        later: None,
    });

    progress.send_modify(|progress| progress.done = 21);
    step(&mut brain, &mut link).await;
    assert_eq!(
        told(&mut frames),
        [with(
            view(None, None, UpdateCheck::Idle),
            UpdateDownload::Fetching(42)
        )]
    );
    brain.close().await;
}

/// How a download that ended is told: one that didn't all arrive is tried again, one that
/// wasn't what the answer named isn't fetched again for that version, and a full disk has its
/// own line. Without the `Refused` test in `fetch`, every check would fetch a wrong file again.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib runtime::update::tests`"
)]
async fn a_download_that_failed_says_how_and_a_wrong_file_is_not_fetched_again() {
    let cases = [
        (served("abc"), UpdateDownload::Refused),
        (served("abcdeX"), UpdateDownload::Refused),
        (
            Reply::raw("HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabc"),
            UpdateDownload::Cut,
        ),
    ];
    for (reply, ended) in cases {
        let server = offering("abcdef", vec![reply]);
        let scratch = Scratch::trusted("update-ended");
        let mut brain = updating(&scratch, source(&server), Duration::ZERO);
        let (out, mut frames) = mpsc::channel(32);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready = Notify::new();
        let mut tap = crate::tap::Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready, &mut tap);
        let known = || view(Some(NOW), Some("9.0.0"), UpdateCheck::Idle);

        pressed(&mut brain, &mut link, &mut frames).await;
        assert_eq!(
            fetched(&mut brain, &mut link, &mut frames).await,
            with(known(), ended)
        );
        // The same version offered again, as the next day's answer would.
        let again = match ended {
            UpdateDownload::Cut => UpdateDownload::Fetching(0),
            ended => ended,
        };
        assert_eq!(
            pressed(&mut brain, &mut link, &mut frames).await,
            with(known(), again)
        );
        brain.close().await;
    }

    // A file over `download_mb` and a disk without the room aren't asked for at all.
    for (most, space, ended) in [
        (5, u64::MAX, UpdateDownload::Refused),
        (6, 19, UpdateDownload::NoSpace),
    ] {
        let server = offering("abcdef", vec![]);
        let scratch = Scratch::trusted("update-unasked");
        let source = Source {
            space: Some(space),
            ..source(&server)
        };
        let mut brain = updating(&scratch, source, Duration::ZERO);
        brain.update.tuning.download = most;
        let (out, mut frames) = mpsc::channel(32);
        let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
        let ready = Notify::new();
        let mut tap = crate::tap::Tap::from_env();
        let mut link = Link::new(&out, &queue, &ready, &mut tap);
        pressed(&mut brain, &mut link, &mut frames).await;
        assert_eq!(
            fetched(&mut brain, &mut link, &mut frames).await,
            with(view(Some(NOW), Some("9.0.0"), UpdateCheck::Idle), ended)
        );
        assert_eq!(server.accepted.load(Ordering::SeqCst), 1, "{ended:?}");
        brain.close().await;
    }
}

/// A copy that can't be replaced where it is, as a Mac's app in a folder it can't write, asks
/// for no file: the check's answer alone says so. Without the question it would fetch a
/// version it then fails to install twice.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib runtime::update::tests`"
)]
async fn a_copy_that_cannot_be_replaced_where_it_is_fetches_nothing() {
    let server = offering("abcdef", vec![]);
    let scratch = Scratch::trusted("update-unplaced");
    let source = Source {
        place: || false,
        ..source(&server)
    };
    let mut brain = updating(&scratch, source, Duration::ZERO);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    assert_eq!(
        pressed(&mut brain, &mut link, &mut frames).await,
        with(
            view(Some(NOW), Some("9.0.0"), UpdateCheck::Idle),
            UpdateDownload::NoPlace
        )
    );
    assert_eq!(server.accepted.load(Ordering::SeqCst), 1, "the answer only");
    brain.close().await;
}

/// Turning the switch off midway ends the download at once and keeps what arrived; turning it
/// on again puts the next check `first_check` away, not a day, so the download goes on. Quit
/// and a lost shell end a download as shutdown begins and keep what arrived. Without the stop
/// in `update_switched`, `Brain::quit` or `Brain::close` the download goes on until its reply's
/// time runs out.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib runtime::update::tests`"
)]
async fn the_switch_off_and_quit_end_a_download_and_keep_what_arrived() {
    let stalled = || Reply {
        wire: b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabc".to_vec(),
        hold: true,
    };
    let server = offering("abcdef", vec![stalled()]);
    let scratch = Scratch::trusted("update-stopped");
    let mut brain = updating(&scratch, source(&server), Duration::ZERO);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let known = || shown(Some(NOW), Some("9.0.0"), UpdateCheck::Idle);

    pressed(&mut brain, &mut link, &mut frames).await;
    let part = held(&scratch, b"abcdef").1;
    arrived(&part, 3).await;
    let fetching = |brain: &Brain| {
        let download = brain.update.download.as_ref().expect("a download");
        download.task.abort_handle()
    };
    let task = fetching(&brain);
    change(&mut brain, &mut link, SettingsOp::SetAutoUpdate(false)).await;
    let off = UpdateView {
        automatic: false,
        ..known()
    };
    assert_eq!(told(&mut frames).pop(), Some(ControlToShell::Update(off)));
    assert!(brain.update.download.is_none());
    ended(&task).await;
    // The server has shown what it had to; a reply it holds must not outwait its patience.
    drop(server);
    assert_eq!(std::fs::read(&part).expect("kept"), b"abc");
    assert!(brain.update.due.0 > Instant::now() + DAY - BOUND);
    change(&mut brain, &mut link, SettingsOp::SetAutoUpdate(true)).await;
    assert!(
        brain.update.due.0 <= Instant::now(),
        "the day is waited out"
    );
    brain.close().await;

    let ways: [fn(Brain) -> Closing; 2] =
        [Brain::close, |brain| brain.quit(Instant::now() + BOUND)];
    for way in ways {
        let server = offering("abcdef", vec![stalled()]);
        let scratch = Scratch::trusted("update-quit");
        let mut brain = updating(&scratch, source(&server), Duration::ZERO);
        let mut link = Link::new(&out, &queue, &ready, &mut tap);
        pressed(&mut brain, &mut link, &mut frames).await;
        let part = held(&scratch, b"abcdef").1;
        arrived(&part, 3).await;
        let task = fetching(&brain);
        // As far as its first wait: by then nothing of updates is left running.
        let mut closing = way(brain);
        let waits = std::future::poll_fn(|cx| Poll::Ready(closing.as_mut().poll(cx).is_pending()));
        assert!(waits.await, "shutdown waits for the store");
        ended(&task).await;
        drop(server);
        closing.await;
        assert_eq!(std::fs::read(&part).expect("kept"), b"abc");
    }
}

/// The answer for `version` as a check would bring it, offering `file`.
fn brought(serial: u64, version: &str, file: Option<&File>) -> Event {
    let signed = file.map_or_else(
        || answer(serial, version),
        |file| offer(serial, version, file),
    );
    let (_, body) = signed.split_once('\n').expect("a signature line");
    let answer = serde_json::from_str(body).expect("an answer");
    Event::Checked(Ok((answer, signed.clone().into_bytes())), Asked::Daily)
}

/// A download and where a file stands belong to the file the last answer offered. The same
/// file offered again changes nothing: a wrong one isn't fetched again, and one on its way goes
/// on. Another file, also under the same version, starts its own download and ends the older
/// one; an offer withdrawn ends it and forgets where the file stood. Without the `offer` test
/// in `update_checked` an older file's download would be called ready under the newer one.
#[tokio::test]
async fn a_download_belongs_to_the_file_the_last_answer_offered() {
    let scratch = Scratch::new("update-offer");
    let closed = source(&Server::start(vec![]));
    let mut brain = updating(&scratch, closed, DAY);
    let address = "https://example.test/file".parse().expect("address");
    let (wrong, other) = (named(&address, b"wrong"), named(&address, b"other"));
    let offered = |brain: &mut Brain, version, file| {
        brain
            .update_event(brought(5, version, file), None)
            .expect("handled");
    };
    brain.update.offer = Some(wrong.clone());
    brain.update.file = UpdateDownload::Refused;
    offered(&mut brain, "9.0.0", Some(&wrong));
    assert!(brain.update.download.is_none(), "a wrong file again");
    offered(&mut brain, "9.0.0", Some(&other));
    assert!(brain.update.download.is_some(), "other bytes");

    let (_progress, shown) = watch::channel(Progress {
        phase: FetchPhase::Downloading,
        done: 0,
        total: 1,
    });
    let task = tokio::spawn(std::future::pending());
    let older = task.abort_handle();
    brain.update.download = Some(Download {
        task,
        progress: shown,
        later: None,
    });
    offered(&mut brain, "9.0.1", Some(&other));
    tokio::time::sleep(QUIET / 10).await;
    assert!(!older.is_finished(), "ended while its file is offered");
    brain.update.file = UpdateDownload::Ready;
    offered(&mut brain, "0.0.1", None);
    ended(&older).await;
    let update = &brain.update;
    assert!(update.download.is_none() && update.offer.is_none());
    assert_eq!(update.file, UpdateDownload::None, "an offer withdrawn");
    brain.close().await;
}

/// A file's tries stay counted while an answer names that file, also in a copy that is
/// offered nothing, as the one it installed: an older copy put back later reads them. An
/// answer that names another file for this system, or none, forgets them. With the count kept
/// only for a file that is offered, the installed copy's first check would forget that the
/// file was installed.
#[tokio::test]
async fn a_files_tries_are_kept_while_an_answer_names_it() {
    let scratch = Scratch::new("update-tries-kept");
    let closed = source(&Server::start(vec![]));
    let mut brain = updating(&scratch, closed, DAY);
    let address = "https://example.test/file".parse().expect("address");
    let (file, other) = (named(&address, b"file"), named(&address, b"other"));
    let spent = Some((file.sha256.clone(), 2));
    for (version, names, left) in [
        ("9.0.0", Some(&file), &spent),
        ("0.0.1", Some(&file), &spent),
        ("9.0.0", Some(&other), &None),
        ("0.0.1", None, &None),
    ] {
        brain.update.state.tried.clone_from(&spent);
        let mut event = brought(5, version, names.or(Some(&file)));
        if let (None, Event::Checked(Ok((answer, _)), _)) = (names, &mut event) {
            answer.files.clear();
        }
        brain.update_event(event, None).expect("handled");
        assert_eq!(brain.update.state.tried, *left, "{version}, {names:?}");
    }
    brain.close().await;
}

/// The reviewer's two orders with real files. A newer file offered while an older one's
/// download is on its way: the older download ends and the newer file is told ready under its
/// own name. Then the same version with other bytes, switched off midway: nothing is called
/// ready, since the file that was isn't the one offered now.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib runtime::update::tests`"
)]
async fn ready_is_said_only_of_the_file_offered_now() {
    let stalled = |body: &str| Reply {
        wire: format!("HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\n{body}")
            .into_bytes(),
        hold: true,
    };
    let server = Server::start_with(|base| {
        let older = named(&base.join("file").expect("address"), b"abcdef");
        let offered = served(&offer(4, "9.0.0", &older));
        vec![offered, stalled("abc"), served("uvwxyz"), stalled("123")]
    });
    let scratch = Scratch::trusted("update-offered-now");
    let mut brain = updating(&scratch, source(&server), Duration::ZERO);
    let (out, mut frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let address = server.base.join("file").expect("address");

    pressed(&mut brain, &mut link, &mut frames).await;
    arrived(&held(&scratch, b"abcdef").1, 3).await;
    let download = brain.update.download.as_ref().expect("a download");
    let older = download.task.abort_handle();
    let newer = named(&address, b"uvwxyz");
    brain
        .update_event(brought(5, "9.0.1", Some(&newer)), Some(&mut link))
        .expect("handled");
    settle(&mut brain, &mut link).await;
    ended(&older).await;
    // The server lets go of the reply it held and answers the newer download.
    server.release.send(()).expect("the server waits");
    assert_eq!(
        fetched(&mut brain, &mut link, &mut frames).await,
        with(
            view(Some(NOW), Some("9.0.1"), UpdateCheck::Idle),
            UpdateDownload::Ready
        )
    );
    let whole = held(&scratch, b"uvwxyz").0;
    assert_eq!(std::fs::read(whole).expect("the file"), b"uvwxyz");
    assert_review_saved(&scratch, 5);

    let other = named(&address, b"123456");
    brain
        .update_event(brought(6, "9.0.1", Some(&other)), Some(&mut link))
        .expect("handled");
    settle(&mut brain, &mut link).await;
    arrived(&held(&scratch, b"123456").1, 3).await;
    drop(server);
    change(&mut brain, &mut link, SettingsOp::SetAutoUpdate(false)).await;
    let off = UpdateView {
        automatic: false,
        ..shown(Some(NOW), Some("9.0.1"), UpdateCheck::Idle)
    };
    assert_eq!(told(&mut frames).pop(), Some(ControlToShell::Update(off)));
    assert_review_saved(&scratch, 6);
    brain.close().await;
}

#[cfg(windows)]
#[tokio::test]
async fn a_first_offer_downloads_with_a_busy_or_refused_review_cache() {
    use std::fs::File;
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ADD_FILE, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };

    for save_reviews in [true, false] {
        let server = Server::start(vec![served("abcdef")]);
        let scratch = Scratch::trusted("update-first-offer");
        let mut brain = updating(&scratch, source(&server), DAY);
        let cache = scratch.dir().join(REVIEWS_FOLDER);
        let writer = if save_reviews {
            drop(crate::platform::create_model_dir(&scratch.dir().join(FOLDER)).unwrap());
            drop(crate::platform::create_model_dir(&cache).unwrap());
            Some(
                File::options()
                    .access_mode(FILE_ADD_FILE)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .open(cache)
                    .expect("the directory access needed by a rename into the cache"),
            )
        } else {
            std::fs::write(cache, b"not a directory").unwrap();
            None
        };
        let file = named(&server.base.join("file").unwrap(), b"abcdef");
        brain
            .update_event(brought(5, "9.0.0", Some(&file)), None)
            .unwrap();
        brain.drain_settings().await;
        timeout(BOUND, async {
            while brain.update.download.is_some() {
                let event = brain.update.next(&brain.config).await;
                brain.update_event(event, None).unwrap();
            }
        })
        .await
        .expect("download completion");
        drop(writer);
        assert_eq!(
            brain.update.file,
            UpdateDownload::Ready,
            "save reviews: {save_reviews}"
        );
        assert_eq!(
            std::fs::read(held(&scratch, b"abcdef").0).unwrap(),
            b"abcdef"
        );
        let mut state = brain.config.update_state();
        assert_eq!(state.serial, 5);
        assert_eq!(
            crate::update::reviews(scratch.dir(), &mut state).is_some(),
            save_reviews
        );
        brain.close().await;
    }
}

#[cfg(windows)]
#[tokio::test]
async fn a_later_review_saves_while_download_setup_holds_its_folder() {
    let scratch = Scratch::trusted("update-later-review");
    let folder = scratch.dir().join(FOLDER);
    drop(crate::platform::create_model_dir(&folder).unwrap());
    let creation = crate::platform::hold_model_creation(&folder).unwrap();
    let closed = source(&Server::start(vec![]));
    let mut brain = updating(&scratch, closed, DAY);
    let file = named(&"https://example.test/file".parse().unwrap(), b"abcdef");
    brain.update.offer = Some(file.clone());
    let (_progress, shown) = watch::channel(Progress {
        phase: FetchPhase::Verifying,
        done: 0,
        total: 6,
    });
    brain.update.download = Some(Download {
        task: tokio::spawn(std::future::pending()),
        progress: shown,
        later: None,
    });
    brain
        .update_event(brought(5, "9.0.0", Some(&file)), None)
        .unwrap();
    brain.drain_settings().await;
    drop(creation);
    assert_review_saved(&scratch, 5);
    brain.close().await;
}

/// Delete everything, once fenced, tells the shell that the download it ended is no longer on
/// its way, and puts the next check `first_check` away, so an erase that is refused doesn't
/// leave a dead progress line and a day's wait. With nothing to end it says nothing and leaves
/// the day's wait alone.
#[tokio::test]
async fn a_fenced_delete_everything_tells_what_it_ended_and_checks_again_soon() {
    let scratch = Scratch::new("update-fence-told");
    let closed = source(&Server::start(vec![]));
    let mut brain = updating(&scratch, closed, Duration::from_mins(5));
    brain.update.wait(DAY);
    let (_progress, shown) = watch::channel(Progress {
        phase: FetchPhase::Downloading,
        done: 1,
        total: 2,
    });
    let task = tokio::spawn(std::future::pending());
    let fetching = task.abort_handle();
    brain.update.download = Some(Download {
        task,
        progress: shown,
        later: None,
    });

    let told = brain.fence_updates();
    assert_eq!(told, Some(view(None, None, UpdateCheck::Idle)));
    ended(&fetching).await;
    assert!(brain.update.due.0 <= Instant::now() + Duration::from_mins(5));

    brain.update.wait(DAY);
    assert_eq!(brain.fence_updates(), None, "nothing was ended");
    assert!(brain.update.due.0 > Instant::now() + DAY - BOUND);
    brain.close().await;
}

/// No check starts while Delete everything is under way, by the day or by a press, and one it
/// couldn't go through with lets the next check start. Shutdown is the same: a press still
/// waiting its turn asks nothing. Without the guard in `check_for_updates` a check starts that
/// may write to a profile being deleted or closed.
#[tokio::test]
async fn no_check_starts_while_delete_everything_or_quit_is_under_way() {
    let server = Server::start(vec![]);
    let scratch = Scratch::new("update-fenced");
    let mut brain = updating(&scratch, source(&server), Duration::ZERO);
    let (out, _frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);

    assert!(brain.coordinator.fence_erase(EraseKey {
        epoch: brain.epoch,
        request: 1,
        models: crate::erase::Models::Keep,
    }));
    change(&mut brain, &mut link, SettingsOp::CheckForUpdates).await;
    step(&mut brain, &mut link).await;
    assert!(brain.update.check.is_none(), "asked during an erase");
    brain.coordinator.release_erase();
    step(&mut brain, &mut link).await;
    let (asking, _) = brain
        .update
        .check
        .take()
        .expect("a check once it's refused");
    asking.abort();

    brain.settings_owed = Some(crate::runtime::settings::Owed::default());
    change(&mut brain, &mut link, SettingsOp::CheckForUpdates).await;
    assert!(brain.update.check.is_none(), "asked during shutdown");
    brain.close().await;
}

/// Delete everything ends a check that is asking as soon as it is fenced, not when the
/// answer's time runs out. Without the stop in `erase_profile` the check goes on while the
/// profile is being deleted.
#[cfg(windows)]
#[tokio::test]
async fn delete_everything_ends_a_check_that_is_asking() {
    let stalled = Reply {
        wire: Vec::new(),
        hold: true,
    };
    let mut server = Server::start(vec![stalled]);
    let scratch = Scratch::trusted("update-erased");
    let mut brain = updating(&scratch, source(&server), Duration::ZERO);
    brain.erase.roots = Some(crate::erase::Profile {
        settings: crate::erase::Settings::Local,
        claude: scratch.dir().to_owned(),
        home: Ok(None),
        keychain: None,
    });
    brain.account.assume_custody();
    let (out, _frames) = mpsc::channel(32);
    let queue = RefCell::new(DataQueue::new(crate::runtime::window()));
    let ready = Notify::new();
    let mut tap = crate::tap::Tap::from_env();
    let mut link = Link::new(&out, &queue, &ready, &mut tap);

    step(&mut brain, &mut link).await;
    timeout(BOUND, server.requests.recv())
        .await
        .expect("the daily check asked")
        .expect("a request");
    let (asking, _) = brain.update.check.as_ref().expect("a check");
    let asking = asking.abort_handle();
    let effects = brain.erase_profile(1, crate::erase::Models::Keep);
    assert!(
        matches!(
            effects.as_slice(),
            [
                ..,
                crate::runtime::Effect::Store(crate::runtime::StoreOp::EraseAdmits { .. }),
                crate::runtime::Effect::Control(ControlToShell::Update(_)),
            ]
        ),
        "the erase is fenced and the shell told, not {effects:?}"
    );
    assert!(brain.update.check.is_none());
    ended(&asking).await;
    brain.close().await;
}

/// The test's wall clock, which moves only when the test moves it.
struct Wall(AtomicU64);

impl Clock for Wall {
    fn unix_seconds(&self) -> Option<u64> {
        Some(self.0.load(Ordering::SeqCst))
    }
}

/// The day is counted on the wall clock too, asked at least every `NAP`: a computer that slept
/// through the day checks within a nap of waking, though its timer stood still. Without the
/// clock in `Updates::next` the check waits a day of time awake; without the nap it isn't asked.
#[tokio::test(start_paused = true)]
async fn a_day_that_passed_asleep_is_due_within_a_nap() {
    let scratch = Scratch::new("update-asleep");
    let config = scratch.config();
    let source = Source {
        answer: "https://127.0.0.1/update".parse().expect("address"),
        page: "https://example.test/get",
        hosts: &["127.0.0.1"],
        root: Vec::new(),
        space: None,
        place: || true,
    };
    let tuning = UpdateTuning {
        check_every: DAY,
        ..UpdateTuning::default()
    };
    let clock = Arc::new(Wall(AtomicU64::new(NOW)));
    let wall = Arc::clone(&clock);
    let mut updates = Updates::new(
        Some(source),
        tuning,
        kept(0, None),
        clock,
        scratch.dir(),
        &mut Connections::default(),
    );

    let awake = timeout(NAP * 3, updates.next(&config)).await;
    assert!(awake.is_err(), "due before the day is over");
    // The day passes on the wall clock while the wait is asleep on its timer.
    let asleep = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        wall.0.store(NOW + DAY.as_secs(), Ordering::SeqCst);
    };
    let woken = timeout(NAP + Duration::from_millis(1), async {
        tokio::join!(updates.next(&config), asleep).0
    })
    .await;
    assert!(matches!(woken, Ok(Event::Due)), "not due after the day");
}

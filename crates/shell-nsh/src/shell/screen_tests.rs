//! A hold that shows the screen, through this shell: its release is covered before anything is
//! sent, stamped after its last exclude, sent once, and its key-up waits for it; every end on the
//! way answers its ticket and sends nothing.

use std::cell::{Cell, RefCell};
use std::pin::pin;
use std::task::{Context, Waker};
use std::time::{Duration, Instant};

use async_channel::Receiver;
use kumochi_protocol::geometry::{PhysicalPoint, PhysicalRect, ReleasePointer};
use kumochi_protocol::message::{
    ChoiceRead, ChoiceRev, ConnectionKind, ControlToBrain, ControlToShell, DataToBrain,
    DataToShell, DockPosition, Effort, GestureId, HoldStatus, Incarnation, ModelChoice, ModelInfo,
    ModelName, ModelSlug, NoticeRevision, PageOf, PartState, SavedChoice, ScreenHolds, ScreenOff,
    SettingsOp, ThreadId, ThreadKind, ThreadOp, ThreadRow, VoiceView,
};
use kumochi_render::fixture::{self, Asked};
use kumochi_render::{HostId, Report as StageReport};
use kumochi_shell_core::input::TalkHeld;
use kumochi_shell_core::link::{LinkEvent, LinkState};
use kumochi_shell_core::platform::microphone::Finalization;
use kumochi_shell_core::runs::ScreenNotice;

use super::super::capture_tests::connected;
use super::super::tests::settings_at;
use super::super::*;
use super::tests::{joined, key, listening_at, recognize, stamp, warm};
use crate::drawing::tests::{staged, system_dark};
use crate::platform::capture::{Op, Reply, Stand};

const G1: GestureId = GestureId(1);
/// The lease's lifetime, written out so a change shows here.
const LIFETIME: Duration = Duration::from_secs(3);
/// Where the pointer is at recognition and at release, on the test's primary display.
const ORIGIN: PhysicalPoint = PhysicalPoint([640, 320]);
const ACROSS: PhysicalPoint = PhysicalPoint([900, 320]);
/// The input counter before the cover's first answer.
const BASE: i64 = 1_000;
/// The slots this shell has windows in.
const COVERED: [Slot; 3] = [Slot::Dock, Slot::Proxy, Slot::Text];

thread_local! {
    /// The input counter, which the test steps as the cover is answered.
    static COUNTER: Cell<i64> = const { Cell::new(BASE) };
}

fn counter() -> i64 {
    COUNTER.with(Cell::get)
}

fn step() {
    COUNTER.with(|counter| counter.set(counter.get() + 1));
}

fn luna() -> ModelInfo {
    ModelInfo {
        slug: ModelSlug::new("gpt-6-luna").expect("valid"),
        display_name: ModelName::new("GPT-6 Luna").expect("valid"),
        supported_efforts: None,
    }
}

/// Another model with Luna's name, as a second catalog entry can have.
fn twin() -> ModelInfo {
    ModelInfo {
        slug: ModelSlug::new("gpt-6-luna-twin").expect("valid"),
        ..luna()
    }
}

fn sol() -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new("gpt-6-sol").expect("valid"),
        effort: Effort::Low,
        connection: ConnectionKind::ChatGpt,
    }
}

fn on() -> ScreenHolds {
    let luna = luna();
    ScreenHolds::On {
        model: luna.display_name,
        connection: ConnectionKind::ChatGpt,
        slug: luna.slug,
        revision: NoticeRevision::FIRST,
    }
}

/// One link batch: its events, then the batch's end, as the pump runs it.
fn batch(shell: &mut Shell, events: impl IntoIterator<Item = LinkEvent>) {
    for event in events {
        shell.apply(event);
    }
    shell.hold_screen_changed();
}

/// A connected shell that draws, on a test display and input counter, with speech input ready,
/// the brain's screen notice `On` for the default model, and Kumo's chat answered as inheriting it.
fn screen_ready(now: Instant) -> (Shell, fixture::Stage, Receiver<ControlToBrain>) {
    let (mut shell, stage, heard) = unread(now);
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    assert!(
        shell.current_offer().is_some(),
        "a hold may show the screen"
    );
    shell.owed.clear();
    (shell, stage, heard)
}

/// [`screen_ready`] before Kumo's model choice is read.
fn unread(now: Instant) -> (Shell, fixture::Stage, Receiver<ControlToBrain>) {
    let (mut shell, heard) = connected(now);
    let (painter, stage) = fixture::painter();
    let mut drawings = Drawings::new(staged(), painter, Box::new(|_| {}), system_dark);
    drawings.cursor = || None;
    drawings.primary = || {
        let display = PhysicalRect {
            origin: [0, 0],
            size: [2560, 1440],
        };
        Some((display, 1.0))
    };
    shell.scenes = Scenes::Drawn(Box::new(drawings));
    shell.counter = Some(counter);
    shell.link.output().begin_quiet(1);
    let [voice, settings, models] = ready_on(1);
    let on = LinkEvent::ScreenHolds {
        generation: 1,
        state: on(),
    };
    batch(&mut shell, [voice, settings, models, on]);
    shell.owed.clear();
    (shell, stage, heard)
}

/// The pump's settle sends the target's owed read, and the brain answers it `choice` in a batch.
fn answer_choice(
    shell: &mut Shell,
    heard: &Receiver<ControlToBrain>,
    choice: SavedChoice,
    now: Instant,
) {
    shell.chat_settle(now);
    let read = std::iter::from_fn(|| heard.try_recv().ok()).find_map(|sent| match sent {
        ControlToBrain::ReadModel { request, thread } => Some((request, thread)),
        _ => None,
    });
    let (request, thread) = read.expect("the target's read");
    let generation = shell.session.as_ref().expect("connected").generation();
    let reply = ControlToShell::ThreadModelRead {
        request,
        thread,
        result: ChoiceRead::Found {
            choice,
            revision: ChoiceRev(1),
        },
    };
    batch(shell, [LinkEvent::ModelChoice { generation, reply }]);
}

/// Whether the notice for a hold on the current target is `notice`.
fn notice_is(shell: &Shell, notice: ScreenNotice<'_>) -> bool {
    let runs = shell.chat.runs();
    runs.screen_notice(runs.screen_target(&shell.prefs)) == notice
}

/// Pair `generation`'s speech input ready, its default model Luna, and Luna in its catalog.
fn ready_on(generation: u64) -> [LinkEvent; 3] {
    let voice = VoiceView {
        speech_input: PartState::Ready,
        spoken_replies: PartState::Ready,
    };
    let [settings, models] = defaulted(generation, &luna());
    [
        LinkEvent::Voice {
            generation,
            view: voice,
        },
        settings,
        models,
    ]
}

/// Pair `generation`'s default model `default`, with Luna and its twin in its catalog.
fn defaulted(generation: u64, default: &ModelInfo) -> [LinkEvent; 2] {
    let LinkEvent::Settings {
        mut view, answer, ..
    } = settings_at(generation, DockPosition::Center)
    else {
        unreachable!("settings_at gives settings");
    };
    view.default_model = Some(ModelChoice {
        model: default.slug.clone(),
        effort: Effort::Low,
        connection: ConnectionKind::ChatGpt,
    });
    let models = DataToShell::Models {
        connection: ConnectionKind::ChatGpt,
        models: vec![luna(), twin()],
    };
    [
        LinkEvent::Settings {
            generation,
            view,
            answer,
        },
        LinkEvent::Data {
            generation,
            message: models,
            bytes: 0,
        },
    ]
}

/// A screen hold listening with the pointer at `ORIGIN`, and the line's host open and shown,
/// as its first sample past the dead zone opens it.
fn screen_hold(shell: &mut Shell, stage: &fixture::Stage, now: Instant) -> (Join, HostId) {
    screen_hold_at(shell, stage, ORIGIN, now)
}

/// [`screen_hold`] with the pointer at `origin`.
fn screen_hold_at(
    shell: &mut Shell,
    stage: &fixture::Stage,
    origin: PhysicalPoint,
    now: Instant,
) -> (Join, HostId) {
    let join = listening_at(shell, G1, Some(ReleasePointer(origin)), now);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.open();
    let asked: Vec<_> = (stage.controls().into_iter())
        .filter(|asked| !matches!(asked, Asked::Tick))
        .collect();
    let [Asked::Open { host, request, .. }] = asked[..] else {
        panic!("one open: {asked:?}");
    };
    shell.exclusion_turn(now);
    shell.stage(stage.opened(host, request));
    shell.exclusion_turn(now);
    shell.owed.clear();
    (join, host)
}

/// The keys release the hold at `at`.
fn release(shell: &mut Shell, at: PhysicalPoint, now: Instant) {
    shell.link.microphone_gate().release(G1);
    key(shell, end(at), now);
}

/// The hold's end at `at`, read continuous.
fn end(at: PhysicalPoint) -> HoldKey {
    HoldKey::End {
        gesture: G1,
        cancelled: false,
        qpc: 3,
        pointer: Some(ReleasePointer(at)),
        held: TalkHeld::default(),
        continuous: true,
    }
}

/// The root joins the hold's microphone and tells its receipt.
fn receipt(shell: &mut Shell, join: Join, now: Instant) {
    let Join { mut mic, token, .. } = join;
    assert!(joined(&mut mic).is_ok(), "its device joined");
    shell.native(NativeEvent::Mic(MicEvent::Received(token)), now);
    let receipt = MicEvent::Receipt {
        gesture: G1,
        receipt: Ok(Finalization::Released { packets: 2 }),
        count: 2,
        stopped: None,
    };
    shell.native(NativeEvent::Mic(receipt), now);
}

type Out = (Ask, Option<Held>);

/// The window asks the pump owes the UI thread; anything else stays.
fn exclusions(shell: &mut Shell) -> Vec<Out> {
    let mut asks = Vec::new();
    shell.owed.retain(|owed| match owed {
        Owed::Next(Next::Exclusion(ask, held)) => {
            asks.push((*ask, *held));
            false
        }
        _ => true,
    });
    asks
}

fn answer(shell: &mut Shell, (ask, held): Out, reply: Reply, now: Instant) {
    shell.native(NativeEvent::Exclusion(Answer { ask, held, reply }), now);
}

/// Each window's snapshot read as a UI thread with a window in every covered slot reads it,
/// then its excludes handed back.
fn snapshots(shell: &mut Shell, now: Instant) -> Vec<Out> {
    let snapshots = exclusions(shell);
    assert!(!snapshots.is_empty(), "the release asked to cover presence");
    for (life, out) in (1..).zip(snapshots) {
        let held = COVERED.contains(&out.0.slot).then_some(Held { life });
        answer(shell, out, Reply::Read(held), now);
    }
    let excludes = exclusions(shell);
    let ops: Vec<_> = excludes.iter().map(|(ask, _)| (ask.op, ask.slot)).collect();
    assert_eq!(ops, COVERED.map(|slot| (Op::Exclude, slot)));
    excludes
}

/// Each window's exclude lands, the input counter stepping at each.
fn land(shell: &mut Shell, excludes: Vec<Out>, now: Instant) {
    for out in excludes {
        step();
        answer(shell, out, Reply::Done, now);
    }
}

/// The drawing's exclude, as the stage was asked it.
fn drawing_exclude(stage: &fixture::Stage) -> Asked {
    let asked: Vec<_> = (stage.controls().into_iter())
        .filter(|asked| matches!(asked, Asked::Exclude { .. }))
        .collect();
    let [exclude] = asked[..] else {
        panic!("one drawing exclude: {asked:?}");
    };
    exclude
}

/// The stage's receipt for the drawing's exclude, then the pump's end of turn.
fn drawing_excluded(shell: &mut Shell, stage: &fixture::Stage, asked: Asked, now: Instant) {
    let Asked::Exclude {
        host,
        request,
        lease,
    } = asked
    else {
        panic!("an exclude: {asked:?}");
    };
    step();
    shell.stage(stage.report(StageReport::Excluded {
        request,
        host,
        lease,
        ok: true,
    }));
    shell.exclusion_turn(now);
}

/// The lease the pump asked the UI thread to start the screen watch for, if it did.
fn start(shell: &mut Shell) -> Option<LeaseGeneration> {
    shell.owed.iter().find_map(|owed| match owed {
        Owed::Next(Next::Watch(WatchAsk::Start { lease, .. })) => Some(*lease),
        _ => None,
    })
}

/// Whether the pump asked the UI thread to stop the screen watch.
fn stopped(shell: &Shell) -> bool {
    (shell.owed.iter()).any(|owed| matches!(owed, Owed::Next(Next::Watch(WatchAsk::Stop))))
}

/// The hold's screen releases and key-ups the brain was told, in order; nothing else.
fn told(heard: &Receiver<ControlToBrain>) -> Vec<ControlToBrain> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|told| {
            matches!(
                told,
                ControlToBrain::ScreenRelease { .. } | ControlToBrain::KeyUp { .. }
            )
        })
        .collect()
}

/// P1 and P2. The release is covered first: the windows' excludes land, the microphone's receipt
/// joins while the drawing's is still out, and nothing goes. Its receipt then grants the cover
/// and the watch starts: one screen release, stamped after the last exclude, then one key-up.
/// Mutations: read the counter before the capture is asked; drop `releasing` from `key_up`.
#[test]
fn a_release_s_screen_goes_once_after_its_last_exclude_and_its_key_up_after_it() {
    let now = Instant::now();
    let (mut shell, stage, heard) = screen_ready(now);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    told(&heard);
    release(&mut shell, ACROSS, now);
    let excludes = snapshots(&mut shell, now);
    land(&mut shell, excludes, now);
    let exclude = drawing_exclude(&stage);
    receipt(&mut shell, join, now);
    assert_eq!(shell.capture.stand(), Stand::Acquiring);
    assert!(
        told(&heard).is_empty(),
        "nothing goes before the drawing is covered"
    );
    drawing_excluded(&mut shell, &stage, exclude, now);
    let lease = start(&mut shell).expect("the granted cover starts the watch");
    assert!(
        told(&heard).is_empty(),
        "nothing goes before the watch starts"
    );
    let started = NativeEvent::WatchStarted {
        lease,
        started: true,
    };
    shell.native(started, now);
    let told = told(&heard);
    let [
        ControlToBrain::ScreenRelease {
            gesture,
            lease: released,
            excluded_qpc,
            pointer,
            ..
        },
        ControlToBrain::KeyUp { gesture: up, .. },
    ] = &told[..]
    else {
        panic!("one screen release, then one key-up: {told:?}");
    };
    assert_eq!((*gesture, *released, *up), (G1, lease, G1));
    assert_eq!(*excluded_qpc, 1_004, "read once the fourth exclude landed");
    assert_eq!(*pointer, ReleasePointer(ACROSS));
}

/// A screen hold released and covering: its windows' excludes landed and the drawing's still out,
/// which the test answers. Returns the hold's microphone and the drawing's exclude.
fn covering(now: Instant) -> (Shell, fixture::Stage, Receiver<ControlToBrain>, Join, Asked) {
    let (mut shell, stage, heard) = screen_ready(now);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    release(&mut shell, ACROSS, now);
    let excludes = snapshots(&mut shell, now);
    land(&mut shell, excludes, now);
    let exclude = drawing_exclude(&stage);
    assert_eq!(shell.capture.stand(), Stand::Acquiring);
    told(&heard);
    (shell, stage, heard, join, exclude)
}

/// [`covering`], then the drawing covered: the watch is asked to start under the returned lease.
fn starting(now: Instant) -> (Shell, Receiver<ControlToBrain>, Join, LeaseGeneration) {
    let (mut shell, stage, heard, join, exclude) = covering(now);
    drawing_excluded(&mut shell, &stage, exclude, now);
    assert_eq!(shell.capture.stand(), Stand::Granted);
    let lease = start(&mut shell).expect("the granted cover starts the watch");
    shell.owed.clear();
    (shell, heard, join, lease)
}

/// The UI thread says the watch started; the pump's end of turn follows.
fn watch_started(shell: &mut Shell, lease: LeaseGeneration, now: Instant) {
    shell.native(
        NativeEvent::WatchStarted {
            lease,
            started: true,
        },
        now,
    );
    shell.exclusion_turn(now);
}

/// How many screen releases and key-ups the brain was told.
fn counts(told: &[ControlToBrain]) -> (usize, usize) {
    let releases = told
        .iter()
        .filter(|told| matches!(told, ControlToBrain::ScreenRelease { .. }));
    let key_ups = told
        .iter()
        .filter(|told| matches!(told, ControlToBrain::KeyUp { .. }));
    (releases.count(), key_ups.count())
}

/// The lease went back: the stand neither acquires nor holds one.
fn given_back(shell: &Shell) -> bool {
    !matches!(shell.capture.stand(), Stand::Acquiring | Stand::Granted)
}

/// The brain answers the last hold: it ends, and nothing it left holds a watch or a lease.
fn settled(shell: &mut Shell) {
    let answered = LinkEvent::VoiceHold {
        generation: 1,
        gesture: G1,
        status: HoldStatus::Empty,
    };
    shell.apply(answered);
    assert!(!shell.hold.state.live(G1), "the hold ended");
    assert!(shell.watch.is_none(), "no watch is left");
    assert!(given_back(shell));
}

/// P3a. Esc while the drawing is still being covered ends the hold: the lease goes back on that
/// turn, and the drawing's late receipt sends nothing. Mutation: drop the live trigger from the
/// watch's exit.
#[test]
fn an_esc_while_covering_sends_nothing_and_gives_the_lease_back() {
    let now = Instant::now();
    let (mut shell, stage, heard, join, exclude) = covering(now);
    shell.hold_cancel();
    shell.exclusion_turn(now);
    assert!(given_back(&shell), "{:?}", shell.capture.stand());
    drawing_excluded(&mut shell, &stage, exclude, now);
    receipt(&mut shell, join, now);
    assert_eq!(start(&mut shell), None, "no watch starts");
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
}

/// P3b. The keys' fence cancels the hold while its watch starts: the watch is stopped, and its
/// late start sends nothing. Mutation: drop the live trigger from the watch's exit.
#[test]
fn a_fenced_end_while_starting_stops_the_watch_and_sends_nothing() {
    let now = Instant::now();
    let (mut shell, heard, _join, lease) = starting(now);
    let fenced = HoldKey::End {
        gesture: G1,
        cancelled: true,
        qpc: 4,
        pointer: None,
        held: TalkHeld::default(),
        continuous: false,
    };
    key(&mut shell, fenced, now);
    shell.exclusion_turn(now);
    assert!(stopped(&shell), "the watch is stopped");
    assert!(given_back(&shell));
    watch_started(&mut shell, lease, now);
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
}

/// P3c. The brain is lost while the watch starts: the watch is stopped, the lease goes back, the
/// hold ends and nothing is sent. Mutation: drop the open check from `watch_current`.
#[test]
fn a_lost_brain_while_starting_stops_the_watch_and_wedges_nothing() {
    let now = Instant::now();
    let (mut shell, heard, _join, lease) = starting(now);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.exclusion_turn(now);
    assert!(stopped(&shell), "the watch is stopped");
    assert!(given_back(&shell));
    watch_started(&mut shell, lease, now);
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
    assert!(!shell.hold.state.live(G1), "the hold ended");
}

/// P3d. A key-down seen while the notice was off stays voice only though the notice is `On` by
/// its recognition. Mutation: begin under the current offer without the key-down's.
#[test]
fn a_hold_whose_key_down_saw_no_offer_is_voice_only() {
    let now = Instant::now();
    let (mut shell, _stage, heard) = screen_ready(now);
    let off = LinkEvent::ScreenHolds {
        generation: 1,
        state: ScreenHolds::Off(ScreenOff::TurnedOff),
    };
    batch(&mut shell, [off]);
    warm(&mut shell, G1, now);
    let on = LinkEvent::ScreenHolds {
        generation: 1,
        state: on(),
    };
    batch(&mut shell, [on]);
    assert!(shell.current_offer().is_some(), "the notice is back on");
    recognize(&mut shell, G1, Some(ReleasePointer(ORIGIN)), now);
    voice_only(&heard);
}

/// The brain was told of one hold, recognized voice only.
fn voice_only(heard: &Receiver<ControlToBrain>) {
    let recognized: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|told| {
            matches!(
                told,
                ControlToBrain::VoiceHoldRecognized { .. }
                    | ControlToBrain::ScreenHoldRecognized { .. }
            )
        })
        .collect();
    assert!(
        matches!(
            recognized[..],
            [ControlToBrain::VoiceHoldRecognized { gesture: G1, .. }]
        ),
        "voice only: {recognized:?}"
    );
}

/// P6a, the main chat's guard. Kumo's chat answered by id as on another model, a choice no path
/// of this shell makes, is honoured: nothing is offered, the notice names no model, a hold is
/// voice only, and nothing sent sets or clears that choice. Mutation: read the target as on the
/// default model.
#[test]
fn kumo_answered_on_another_model_takes_a_hold_voice_only_and_keeps_its_choice() {
    let now = Instant::now();
    let (mut shell, _stage, heard) = unread(now);
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(sol()), now);
    assert_eq!(shell.current_offer(), None, "no offer for another model");
    assert!(notice_is(&shell, ScreenNotice::OwnModel));
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, Some(ReleasePointer(ORIGIN)), now);
    let sent: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
    let voice = |sent: &ControlToBrain| {
        matches!(
            sent,
            ControlToBrain::VoiceHoldRecognized { gesture: G1, .. }
        )
    };
    let wrong = |sent: &ControlToBrain| {
        matches!(
            sent,
            ControlToBrain::ScreenHoldRecognized { .. }
                | ControlToBrain::ThreadOp(ThreadOp::SetModel { .. })
                | ControlToBrain::Settings(SettingsOp::SetDefaultModel(_))
        )
    };
    assert_eq!(sent.iter().filter(|sent| voice(sent)).count(), 1);
    assert!(!sent.iter().any(wrong), "{sent:?}");
}

/// Kumo's row in the thread list, read on this connection with `choice`.
fn listed(shell: &mut Shell, choice: Option<ModelChoice>) {
    shell.chat.fixture_update(|threads, _| {
        threads.connected();
        threads.show();
        let request = (threads.requests().into_iter())
            .find_map(|request| match request {
                DataToBrain::PageRequest {
                    request,
                    page: PageOf::Threads { .. },
                } => Some(request),
                _ => None,
            })
            .expect("a list request");
        let row = ThreadRow {
            id: ThreadId(1),
            title: String::new(),
            updated_ms: 0,
            kind: ThreadKind::Main,
            choice,
            task: None,
            last_line: String::new(),
        };
        let list = DataToShell::ThreadList {
            request,
            threads: vec![row],
            next: None,
        };
        threads.receive(list, 1);
    });
    batch(shell, []);
}

/// P6f. The thread list is not the authority in either direction: a row on another model with an
/// answer that inherits offers the screen, and a row that inherits with an answer on another
/// model offers nothing. Mutation: read the target from the list row, as before.
#[test]
fn the_thread_list_is_not_the_authority_for_the_screen() {
    let now = Instant::now();
    let (mut shell, _stage, heard) = unread(now);
    listed(&mut shell, Some(sol()));
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    assert!(shell.current_offer().is_some(), "the answer inherits");

    let (mut shell, _stage, heard) = unread(now);
    listed(&mut shell, None);
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(sol()), now);
    assert_eq!(shell.current_offer(), None, "the answer is another model");
}

/// P6c. A focused task with no row and no answer offers nothing, its notice names no model and a
/// hold on it is voice only. Its answer arriving offers the screen to the next hold only: the held
/// one saw no offer, and its release covers nothing and sends no screen. Mutation: `current_offer` reads an unsettled
/// target as on the default.
#[test]
fn an_unread_task_offers_nothing_and_its_answer_serves_only_the_next_hold() {
    let now = Instant::now();
    let (mut shell, _stage, heard) = screen_ready(now);
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    batch(&mut shell, []);
    assert_eq!(shell.current_offer(), None, "nothing is read for the task");
    assert!(notice_is(&shell, ScreenNotice::NotReady));
    let join = listening_at(&mut shell, G1, Some(ReleasePointer(ORIGIN)), now);
    voice_only(&heard);
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    assert!(shell.current_offer().is_some(), "the next hold may show it");
    assert!(shell.hold.gates.offer_of(G1).is_none(), "not this one");
    release(&mut shell, ACROSS, now);
    assert!(exclusions(&mut shell).is_empty(), "nothing is covered");
    receipt(&mut shell, join, now);
    assert_eq!(counts(&told(&heard)), (0, 1));
}

/// P6e. The default moving to another model with the same name and back, each in its own link
/// batch with the brain's notice and its revision unchanged, leaves a held screen hold voice only.
/// Mutation: match `On` by display name.
#[test]
fn a_default_moved_to_a_same_named_model_and_back_leaves_the_hold_voice_only() {
    let now = Instant::now();
    let (mut shell, stage, heard) = screen_ready(now);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    batch(&mut shell, defaulted(1, &twin()));
    assert!(notice_is(&shell, ScreenNotice::NotReady));
    batch(&mut shell, defaulted(1, &luna()));
    assert!(shell.current_offer().is_some(), "the notice is back on");
    release(&mut shell, ACROSS, now);
    assert!(exclusions(&mut shell).is_empty(), "nothing is covered");
    receipt(&mut shell, join, now);
    assert_eq!(counts(&told(&heard)), (0, 1));
}

/// P3e, a regression row. The keys are lost while covering: nothing is sent, the lease goes back
/// and the hold ends.
#[test]
fn lost_keys_while_covering_send_nothing_and_end_the_hold() {
    let now = Instant::now();
    let (mut shell, stage, heard, join, exclude) = covering(now);
    shell.native(NativeEvent::KeysLost, now);
    shell.exclusion_turn(now);
    assert!(given_back(&shell));
    assert!(!shell.hold.state.live(G1), "the hold ended");
    drawing_excluded(&mut shell, &stage, exclude, now);
    receipt(&mut shell, join, now);
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
}

/// P4. A notice that goes off and comes back while a screen hold listens, each in its own link
/// batch through the pump, leaves it voice only: its release covers nothing and sends no screen,
/// and its key-up goes. Mutation: skip `hold_screen_changed` at the pump's batch end.
#[test]
fn a_notice_that_goes_off_and_back_leaves_the_hold_voice_only() {
    let now = Instant::now();
    let (mut shell, stage, heard) = screen_ready(now);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    let shows = std::iter::from_fn(|| heard.try_recv().ok()).any(|told| {
        matches!(
            told,
            ControlToBrain::ScreenHoldRecognized { gesture: G1, .. }
        )
    });
    assert!(shows, "the hold shows the screen");
    let (link, at) = (shell.link.clone(), stamp(&shell.link));
    let (links, link_events) = async_channel::unbounded();
    let (natives, native_events) = async_channel::unbounded();
    let covered = RefCell::new(false);
    let post = |next| {
        if matches!(next, Next::Exclusion(..)) {
            *covered.borrow_mut() = true;
        }
    };
    let wired = Report::wired(&[Role::Surfaces, Role::Keys, Role::Pointer]);
    let none = None::<NoStage>;
    let mut running = pin!(run(
        shell,
        link_events,
        native_events,
        none,
        wired,
        drop,
        post
    ));
    let mut turn = || {
        let polled = running
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()));
        assert!(polled.is_pending(), "the pump waits for more");
    };
    let notice = |state| LinkEvent::ScreenHolds {
        generation: 1,
        state,
    };
    assert!(
        links
            .try_send(notice(ScreenHolds::Off(ScreenOff::TurnedOff)))
            .is_ok()
    );
    turn();
    assert!(links.try_send(notice(on())).is_ok());
    turn();
    link.microphone_gate().release(G1);
    let released = NativeEvent::Hold {
        stamp: at,
        key: end(ACROSS),
    };
    assert!(natives.try_send(released).is_ok());
    turn();
    let Join { mut mic, token, .. } = join;
    assert!(joined(&mut mic).is_ok(), "its device joined");
    let receipt = MicEvent::Receipt {
        gesture: G1,
        receipt: Ok(Finalization::Released { packets: 2 }),
        count: 2,
        stopped: None,
    };
    for event in [MicEvent::Received(token), receipt] {
        assert!(natives.try_send(NativeEvent::Mic(event)).is_ok());
    }
    turn();
    assert!(!*covered.borrow(), "nothing is covered");
    assert_eq!(counts(&told(&heard)), (0, 1));
}

/// P6b. A reconnect between the grant and the watch's start stops the watch, gives the lease back
/// and sends nothing on either session. Mutation: drop the lease check from `watch_current`.
#[test]
fn a_reconnect_while_starting_sends_nothing_on_either_session() {
    let now = Instant::now();
    let (mut shell, heard, _join, lease) = starting(now);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let session = Session::detached(2, Incarnation(1));
    assert!(shell.apply(LinkEvent::Connected(session)).is_some());
    shell.exclusion_turn(now);
    assert!(stopped(&shell), "the watch is stopped");
    assert!(given_back(&shell));
    watch_started(&mut shell, lease, now);
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
}

/// The thread's model changes, as the panel's picker sends it.
fn set_model(shell: &Shell) {
    let op = ThreadOp::SetModel {
        request: 1,
        thread: ThreadId(1),
        choice: None,
    };
    let session = shell.session.as_ref().expect("connected");
    assert!(
        shell
            .link
            .send_control(session, ControlToBrain::ThreadOp(op))
    );
}

/// M3a. A model change while the hold is held revokes its input: the release is voice only.
/// Mutation: drop `SetModel` from the link's input revokes.
#[test]
fn a_model_change_while_held_leaves_the_release_voice_only() {
    let now = Instant::now();
    let (mut shell, stage, heard) = screen_ready(now);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    set_model(&shell);
    release(&mut shell, ACROSS, now);
    assert!(exclusions(&mut shell).is_empty(), "nothing is covered");
    receipt(&mut shell, join, now);
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
}

/// M3b. A model change between the grant and the watch's start refuses the release: the lease
/// goes back and one key-up goes. Mutation: drop `SetModel` from the link's input revokes.
#[test]
fn a_model_change_while_starting_refuses_the_release() {
    let now = Instant::now();
    let (mut shell, heard, join, lease) = starting(now);
    set_model(&shell);
    receipt(&mut shell, join, now);
    watch_started(&mut shell, lease, now);
    assert!(given_back(&shell));
    assert_eq!(counts(&told(&heard)), (0, 1));
}

/// M3c and M3d. A quit while covering, and while starting: no watch starts, nothing is sent and
/// the lease goes back.
#[test]
fn a_quit_while_covering_or_starting_sends_nothing() {
    let now = Instant::now();
    let (mut shell, stage, heard, join, exclude) = covering(now);
    assert!(matches!(shell.end(Act::Quit), Some(Act::Quit)));
    drawing_excluded(&mut shell, &stage, exclude, now);
    receipt(&mut shell, join, now);
    assert_eq!(start(&mut shell), None, "no watch starts");
    assert!(given_back(&shell));
    assert_eq!(counts(&told(&heard)), (0, 0));

    let (mut shell, heard, join, lease) = starting(now);
    assert!(matches!(shell.end(Act::Quit), Some(Act::Quit)));
    shell.exclusion_turn(now);
    receipt(&mut shell, join, now);
    watch_started(&mut shell, lease, now);
    assert!(stopped(&shell), "the watch is stopped");
    assert!(given_back(&shell));
    assert_eq!(counts(&told(&heard)), (0, 0));
}

/// H1a and H1b. A display change, or the lease's lifetime, while the watch starts with the
/// microphone joined: one key-up before the watch says it started, no screen release, and the hold
/// settles once the brain answers. Mutations: the watch's exit leaves a starting ticket unanswered;
/// drop the lease check from `watch_current`.
#[test]
fn a_display_change_or_the_lease_s_end_while_starting_still_ends_the_hold() {
    for lapse in [false, true] {
        let now = Instant::now();
        let (mut shell, heard, join, lease) = starting(now);
        receipt(&mut shell, join, now);
        assert_eq!(
            counts(&told(&heard)),
            (0, 0),
            "the key-up waits for the release"
        );
        let at = if lapse {
            shell.native(NativeEvent::Tick, now + LIFETIME);
            now + LIFETIME
        } else {
            shell.native(NativeEvent::Display(Changed::default()), now);
            now
        };
        shell.exclusion_turn(at);
        assert_eq!(
            counts(&told(&heard)),
            (0, 1),
            "the exit answers the starting ticket on its own, lapse {lapse}"
        );
        watch_started(&mut shell, lease, at);
        assert_eq!(
            counts(&told(&heard)),
            (0, 0),
            "the late start sends nothing, lapse {lapse}"
        );
        settled(&mut shell);
    }
}

/// H1c. The session is lost while the watch starts with the microphone joined: the watch is
/// stopped, the lease goes back, the hold ends and nothing is sent. Mutation: the watch's exit
/// leaves a starting ticket unanswered.
#[test]
fn a_lost_session_while_starting_ends_the_hold() {
    let now = Instant::now();
    let (mut shell, heard, join, _lease) = starting(now);
    receipt(&mut shell, join, now);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.exclusion_turn(now);
    assert!(!shell.hold.state.live(G1), "the hold ended");
    assert!(stopped(&shell), "the watch is stopped");
    assert!(given_back(&shell));
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
}

/// C1. A hold whose keys read its end in another layout, or couldn't give the talk Esc back, is
/// released voice only: nothing is covered, no screen goes, and its key-up does. Mutation: drop the
/// end's continuity from the release's rechecks.
#[test]
fn a_release_the_keys_read_discontinuous_sends_no_screen() {
    let now = Instant::now();
    let (mut shell, stage, heard) = screen_ready(now);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    shell.link.microphone_gate().release(G1);
    let discontinuous = HoldKey::End {
        gesture: G1,
        cancelled: false,
        qpc: 3,
        pointer: Some(ReleasePointer(ACROSS)),
        held: TalkHeld::default(),
        continuous: false,
    };
    key(&mut shell, discontinuous, now);
    assert!(exclusions(&mut shell).is_empty(), "nothing is covered");
    receipt(&mut shell, join, now);
    assert_eq!(counts(&told(&heard)), (0, 1));
}

/// M1. The last pair's late `On` after a reconnect isn't the new pair's: nothing is offered until
/// the new pair's own. Mutation: drop the pair check from `ScreenHolds`.
#[test]
fn a_late_notice_from_the_last_pair_offers_nothing_on_the_next() {
    let now = Instant::now();
    let (mut shell, _stage, heard) = screen_ready(now);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let session = Session::detached(2, Incarnation(1));
    assert!(shell.apply(LinkEvent::Connected(session)).is_some());
    let [voice, settings, models] = ready_on(2);
    let late = LinkEvent::ScreenHolds {
        generation: 1,
        state: on(),
    };
    batch(&mut shell, [voice, settings, models, late]);
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    assert_eq!(shell.current_offer().map(|offer| offer.session), None);
    let own = LinkEvent::ScreenHolds {
        generation: 2,
        state: on(),
    };
    batch(&mut shell, [own]);
    assert_eq!(shell.current_offer().map(|offer| offer.session), Some(2));
}

/// P7, a released hold's part. Where the pointer was is the user's: the watch holding a covering
/// release, its sampler beside it, and then a starting one, print none of it as text or as its
/// bytes. Mutation: print the covering ticket's line in `WatchPhase`'s `Debug`.
#[test]
fn no_debug_output_carries_a_released_hold_s_pointer() {
    let now = Instant::now();
    let marked = PhysicalPoint([31_337, 4_242]);
    let (mut shell, stage, _heard) = screen_ready(now);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.primary = || {
        let display = PhysicalRect {
            origin: [0, 0],
            size: [40_000, 5_000],
        };
        Some((display, 1.0))
    };
    let (_join, _) = screen_hold_at(&mut shell, &stage, marked, now);
    release(&mut shell, marked, now);
    let excludes = snapshots(&mut shell, now);
    land(&mut shell, excludes, now);
    let phase = |shell: &Shell| {
        shell
            .watch
            .as_ref()
            .map(|watch| format!("{:?}", watch.phase))
    };
    assert_eq!(phase(&shell).as_deref(), Some("Covering { ticket: true }"));
    let covering = format!("{:?}", shell.watch);
    drawing_excluded(&mut shell, &stage, drawing_exclude(&stage), now);
    assert_eq!(phase(&shell).as_deref(), Some("Starting { ticket: true }"));
    let starting = format!("{:?}", shell.watch);
    for text in [covering, starting] {
        for marker in ["31337", "4242", "105, 122", "146, 16"] {
            assert!(!text.contains(marker), "{text} carries {marker}");
        }
    }
}

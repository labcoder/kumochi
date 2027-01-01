//! A hold that shows the screen, through this shell: its release is covered before anything is
//! sent, stamped after its last exclude, sent once, and its key-up waits for it; every end on the
//! way answers its ticket and sends nothing.

use std::cell::{Cell, RefCell};
use std::pin::pin;
use std::task::{Context, Waker};
use std::time::{Duration, Instant};

use async_channel::Receiver;
use kumochi_protocol::geometry::monitor::Monitor;
use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, PhysicalRect, ReleasePointer};
use kumochi_protocol::message::{
    CaptureFailure, ChoiceRead, ChoiceRev, ConnectionKind, ControlToBrain, ControlToShell,
    DataToBrain, DataToShell, DockPosition, Effort, EventId, GestureId, HoldStatus, Incarnation,
    ModelChoice, ModelInfo, ModelName, ModelSlug, NoticeRevision, PageEvent, PageEventKind, PageOf,
    PartState, Phase, RunId, RunOrigin, SavedChoice, SceneHeader, SceneId, ScreenChoice,
    ScreenClass, ScreenHolds, ScreenOff, SettingsOp, ThreadId, ThreadKind, ThreadOp, ThreadRow,
    TypedRelease, VoiceView,
};
use kumochi_render::fixture::{self, Asked};
use kumochi_render::{HostId, Report as StageReport};
use kumochi_scene::record::ScreenDisplay;
use kumochi_shell_core::input::{Edge, Event, Key, TalkHeld};
use kumochi_shell_core::link::output::{ActiveRun, PairForTests, TurnBlock};
use kumochi_shell_core::link::{LinkEvent, LinkState};
use kumochi_shell_core::platform::delivery::EventTime;
use kumochi_shell_core::platform::microphone::Finalization;
use kumochi_shell_core::presence::typing::ScreenCheck;
use kumochi_shell_core::runs::{MODEL_READ_RETRY, ScreenNotice, ScreenTarget};
use kumochi_shell_core::voice::barge::RECHECK;

use super::super::capture_tests::connected_on;
use super::super::tests::settings_at;
use super::super::*;
use super::tests::{
    G2, admit_pending, joined, key, listening_at, listening_from, recognize, stamp, warm,
};
use crate::drawing::tests::{staged, system_dark};
use crate::platform::capture::{Op, Reply, Stand};
use crate::platform::keys::Hold;
use crate::platform::keys::tests::{Fake, STAMP, chord, deliver, told as native_events};
use crate::platform::shell::chat::attach::Seen;

const G1: GestureId = GestureId(1);
/// The lease's lifetime, written out so a change shows here.
const LIFETIME: Duration = Duration::from_secs(3);
/// Where the pointer is at recognition and at release, on the test's primary display.
const ORIGIN: PhysicalPoint = PhysicalPoint([640, 320]);
const ACROSS: PhysicalPoint = PhysicalPoint([900, 320]);
const PRIMARY_BOUNDS: PhysicalRect = PhysicalRect {
    origin: [0, 0],
    size: [2560, 1440],
};
/// The display the pointer was read on.
const NAMED: Option<DisplayId> = DisplayId::new(5);
/// The input counter before the cover's first answer.
const BASE: i64 = 1_000;
/// The slots this shell has windows in.
const COVERED: [Slot; 3] = [Slot::Dock, Slot::Proxy, Slot::Text];

/// What a box's press reads of the pointer.
type Pointed = fn() -> Option<(ReleasePointer, Option<DisplayId>)>;

thread_local! {
    /// The input counter, which the test steps as the cover is answered.
    static COUNTER: Cell<i64> = const { Cell::new(BASE) };
    /// The pointer a box's press reads as it is posted: none until [`typed_ready`] puts it at
    /// [`ACROSS`], then as [`pointed_by`] says.
    static POINTED: Cell<Pointed> = const { Cell::new(|| None) };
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

fn task_offer_request(
    now: Instant,
) -> (Shell, fixture::Stage, Receiver<ControlToBrain>, LinkEvent) {
    let (mut shell, stage, heard) = unread(now);
    let default_cannot_see = LinkEvent::ScreenHolds {
        generation: 1,
        state: ScreenHolds::Off(ScreenOff::ModelCantSee),
    };
    batch(&mut shell, [default_cannot_see]);
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    let model = twin();
    let choice = ModelChoice {
        model: model.slug.clone(),
        ..sol()
    };
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice), now);
    settle(&mut shell, &mut drop, &mut drop);
    assert_eq!(
        std::iter::from_fn(|| heard.try_recv().ok())
            .filter(|sent| matches!(sent, ControlToBrain::ScreenOfferFor(_)))
            .collect::<Vec<_>>(),
        [ControlToBrain::ScreenOfferFor(Some(
            kumochi_protocol::message::ScreenRecipient {
                connection: ConnectionKind::ChatGpt,
                slug: model.slug.clone(),
            }
        ))]
    );
    (
        shell,
        stage,
        heard,
        LinkEvent::ScreenOfferAnswered {
            generation: 1,
            state: ScreenHolds::On {
                model: model.display_name,
                connection: ConnectionKind::ChatGpt,
                slug: model.slug,
                revision: NoticeRevision::FIRST.next(),
            },
        },
    )
}

#[test]
fn a_tasks_own_screen_offer_is_used_when_the_default_cannot_see() {
    let now = Instant::now();
    let (mut shell, stage, heard, answer) = task_offer_request(now);
    let _ = shell.apply(answer);
    settle(&mut shell, &mut drop, &mut drop);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    let recognized = std::iter::from_fn(|| heard.try_recv().ok()).find_map(|sent| match sent {
        ControlToBrain::ScreenHoldRecognized {
            gesture,
            thread,
            notice,
            ..
        } => Some((gesture, thread, notice)),
        _ => None,
    });
    let revision = NoticeRevision::FIRST.next();
    assert_eq!(recognized, Some((G1, Some(ThreadId(9)), Some(revision))));
    release(&mut shell, ACROSS, now);
    let excludes = snapshots(&mut shell, now);
    land(&mut shell, excludes, now);
    let exclude = drawing_exclude(&stage);
    receipt(&mut shell, join, now);
    drawing_excluded(&mut shell, &stage, exclude, now);
    let lease = start(&mut shell).expect("the offered hold starts its watch");
    watch_started(&mut shell, lease, now);
    let sent = told(&heard);
    assert_eq!(counts(&sent), (1, 1));
    assert!(matches!(
        sent.as_slice(),
        [ControlToBrain::ScreenReleaseVisible {
            gesture: G1, lease: used, notice: Some(offer), ink, ..
        }, ControlToBrain::KeyUp { gesture: G1, .. }]
            if *used == lease && *offer == revision && ink.path.points().is_empty()
    ));
}

/// A lost hold that was to show the screen gives its words back and says its picture is gone.
/// Mutation: keep the words as a voice hold's.
#[test]
fn a_lost_screen_holds_words_say_the_picture_wasnt_kept() {
    let now = Instant::now();
    let (mut shell, stage, _heard) = screen_ready(now);
    let _ = screen_hold(&mut shell, &stage, now);
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::HoldWords {
            gesture: G1,
            words: "held".into(),
        },
        bytes: 4,
    });
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let says = shell.hold.failed(now).map(|(_, text)| text);
    assert_eq!(says, Some(Text::HoldLostRestoredPictured));
}

#[test]
fn an_own_model_answer_after_key_down_cannot_upgrade_the_hold() {
    let now = Instant::now();
    let (mut shell, _stage, heard, answer) = task_offer_request(now);
    warm(&mut shell, G1, now);
    let _ = shell.apply(answer);
    settle(&mut shell, &mut drop, &mut drop);
    assert_eq!(
        shell.hold.gates.offer_now().map(|offer| offer.revision),
        Some(NoticeRevision::FIRST.next()),
        "the answer is usable by the next press"
    );
    recognize(&mut shell, G1, Some(ReleasePointer(ORIGIN)), now);
    voice_only(&heard);
    let running = admit_pending(&mut shell, G1, now);
    let join = listening_from(&mut shell, G1, &running, now);
    release(&mut shell, ACROSS, now);
    assert_eq!(exclusions(&mut shell).len(), 0);
    receipt(&mut shell, join, now);
    assert_eq!(counts(&told(&heard)), (0, 1));
}

#[test]
fn a_tasks_offer_lost_during_a_hold_sends_the_words_without_the_picture() {
    let now = Instant::now();
    let (mut shell, stage, heard, answer) = task_offer_request(now);
    batch(&mut shell, [answer]);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    batch(
        &mut shell,
        [LinkEvent::ScreenHolds {
            generation: 1,
            state: ScreenHolds::Off(ScreenOff::NotReady),
        }],
    );
    release(&mut shell, ACROSS, now);
    assert_eq!(exclusions(&mut shell).len(), 0);
    receipt(&mut shell, join, now);
    assert_eq!(counts(&told(&heard)), (0, 1));
}

/// The brain sends a catalog again when only its image answer changes: a hold keeps its screen
/// and nothing is asked twice. Mutation: withdraw the offer on every catalog.
#[test]
fn a_catalog_resent_for_its_image_answer_keeps_a_holds_screen() {
    let now = Instant::now();
    let (mut shell, stage, heard, answer) = task_offer_request(now);
    batch(&mut shell, [answer]);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    let offer = shell.hold.gates.offer_now();
    assert!(offer.is_some());
    while heard.try_recv().is_ok() {}
    let [_, resent] = defaulted(1, &luna());
    let LinkEvent::Data {
        generation,
        message: DataToShell::Models {
            connection, models, ..
        },
        bytes,
    } = resent
    else {
        unreachable!("defaulted gives the catalog")
    };
    batch(
        &mut shell,
        [LinkEvent::Data {
            generation,
            message: DataToShell::Models {
                connection,
                models,
                images: Some(vec![twin().slug]),
            },
            bytes,
        }],
    );
    shell.chat_settle(now);
    let takes = |model: ModelInfo| {
        shell.prefs.takes_images(&ModelChoice {
            model: model.slug,
            effort: Effort::Low,
            connection: ConnectionKind::ChatGpt,
        })
    };
    assert_eq!([takes(luna()), takes(twin())], [Some(false), Some(true)]);
    assert_eq!(shell.hold.gates.offer_now(), offer);
    assert!(heard.try_recv().is_err(), "nothing is asked again");
    release(&mut shell, ACROSS, now);
    let excludes = snapshots(&mut shell, now);
    land(&mut shell, excludes, now);
    let exclude = drawing_exclude(&stage);
    receipt(&mut shell, join, now);
    drawing_excluded(&mut shell, &stage, exclude, now);
    let lease = start(&mut shell).expect("the hold still starts its watch");
    watch_started(&mut shell, lease, now);
    assert_eq!(counts(&told(&heard)), (1, 1));
}

#[test]
fn look_again_keeps_the_next_key_downs_screen_without_a_new_ask() {
    use kumochi_protocol::message::{ClaudeCodeView, ConnectionOp, ConnectionsView, KeyView};
    use kumochi_shell_core::connections::{ActionKind, Provider};

    let now = Instant::now();
    let cuts = CutView::default();
    let (mut shell, _stage, heard) = unread_on(now, LinkHandle::detached(), cuts.clone());
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    super::super::tests::open(&mut shell);
    super::super::tests::active(&mut shell, 1);
    let reply = || LinkEvent::Connections {
        generation: 1,
        view: ConnectionsView {
            anthropic: KeyView::Missing,
            anthropic_revision: None,
            claude_code: ClaudeCodeView::NotFound,
        },
    };
    let _ = shell.apply(reply());
    let visit = connections::Visit::default();
    let host = connections::Host::Panel(1);
    let _ = shell.native(
        NativeEvent::Connections(host, connections::Input::Enter(visit.clone())),
        now,
    );
    let mut look_again = None;
    settle(&mut shell, &mut drop, &mut |next| {
        if let Next::Connections(view) = next {
            look_again = view
                .rows
                .into_iter()
                .find(|row| row.provider == Provider::ClaudePlan)
                .and_then(|row| {
                    row.actions
                        .into_iter()
                        .find(|action| action.kind() == ActionKind::Check)
                });
        }
    });
    drop(told(&heard));
    let before = shell.link.choice_revision();
    let old = cuts.at_down(1, before).1.expect("the first offer");
    let epoch = shell.chat.runs().screen_epoch();
    let _ = shell.native(
        NativeEvent::Connections(
            host,
            connections::Input::Press(visit, look_again.expect("Look again is available")),
        ),
        now,
    );
    settle(&mut shell, &mut drop, &mut drop);
    let _ = shell.apply(reply());
    settle(&mut shell, &mut drop, &mut drop);

    assert_eq!(
        std::iter::from_fn(|| heard.try_recv().ok()).collect::<Vec<_>>(),
        [ControlToBrain::Connection(ConnectionOp::FindClaudeCode)]
    );
    let choice = shell.link.choice_revision();
    assert_eq!(choice, before + 1);
    assert_eq!(
        shell.chat.runs().screen_epoch(),
        epoch,
        "no model or target moved"
    );
    let refreshed = cuts
        .at_down(1, choice)
        .1
        .expect("the next key-down can see");
    assert_eq!(cuts.at_down(1, before).1, None);
    assert_eq!(
        (refreshed.target, refreshed.revision),
        (old.target, old.revision)
    );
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

/// One link batch as the pump settles it: each event applied, its screen target observed before
/// exclusion could advance a release, and the offer published once it settled.
fn batch(shell: &mut Shell, events: impl IntoIterator<Item = LinkEvent>) {
    for event in events {
        shell.apply(event);
        shell.screen_moved();
        shell.screen_settled();
    }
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
    unread_on(now, LinkHandle::detached(), CutView::default())
}

/// [`unread`] on `link`.
fn unread_on(
    now: Instant,
    link: LinkHandle,
    cuts: CutView,
) -> (Shell, fixture::Stage, Receiver<ControlToBrain>) {
    unread_with(now, link, cuts, Box::new(|_| {}))
}

fn unread_with(
    now: Instant,
    link: LinkHandle,
    cuts: CutView,
    spawn: crate::drawing::Spawn,
) -> (Shell, fixture::Stage, Receiver<ControlToBrain>) {
    let (mut shell, heard) = connected_on(now, link, cuts);
    let (painter, stage) = fixture::painter();
    let mut drawings = Drawings::new(staged(), painter, spawn, system_dark);
    drawings.cursor = Box::new(|| None);
    drawings.lists_monitors = false;
    drawings.display_at = |_| None;
    drawings.primary = || Some((PRIMARY_BOUNDS, 1.0));
    shell.scenes = Scenes::Drawn(Box::new(drawings));
    // The host's display is placed once its drawings are in place, as the root reports it.
    shell.native(NativeEvent::Display(Changed::default()), now);
    shell.counter = Some(counter);
    shell.voice_models.speech_input = true;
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

/// Privacy names a model only while a hold would show it the screen. Mutation: ignore the switch in
/// `current_offer`.
#[test]
fn privacy_names_only_the_current_hold_recipient() {
    let now = Instant::now();
    let (mut shell, _stage, _heard) = screen_ready(now);
    let dock = DockGeometry::new(Position::Center, [0, 0, 2560, 1440], 1.0, None).unwrap();
    shell.native(NativeEvent::DockPlaced(Some(dock)), now);
    shell.native(NativeEvent::OpenTyping, now);
    let strings = crate::words::catalog();
    let help = |shell: &mut Shell| {
        shell.erase_screen();
        shell.screen.privacy.screen_help(&strings)
    };
    let can = strings.with_model(Text::ScreenNoteCan, "GPT-6 Luna");
    assert!(help(&mut shell).contains(&can));
    batch(&mut shell, defaulted(1, &twin()));
    let waiting = help(&mut shell);
    assert!(!waiting.contains("Luna"));
    assert!(waiting.contains(&strings.get(Text::ScreenNoteCant)));
    batch(&mut shell, defaulted(1, &luna()));
    assert!(help(&mut shell).contains(&can));
    let holds = |state| LinkEvent::ScreenHolds {
        generation: 1,
        state,
    };
    batch(&mut shell, [holds(ScreenHolds::Off(ScreenOff::TurnedOff))]);
    assert!(!help(&mut shell).contains("Luna"), "the offer is withdrawn");
    batch(&mut shell, [holds(on())]);
    assert!(help(&mut shell).contains(&can));
    let [mut off, _] = defaulted(1, &luna());
    let LinkEvent::Settings { view, .. } = &mut off else {
        unreachable!("a pair's settings");
    };
    view.show_screen = false;
    batch(&mut shell, [off]);
    assert!(!help(&mut shell).contains("Luna"), "the switch is off");
    batch(&mut shell, defaulted(1, &luna()));
    assert!(help(&mut shell).contains(&can));
    shell.counter = None;
    assert_eq!(help(&mut shell), strings.get(Text::ShowScreenSaveOnly));
    shell.counter = Some(counter);
    assert!(help(&mut shell).contains(&can));
    batch(&mut shell, [LinkEvent::State(LinkState::Reconnecting)]);
    assert!(!help(&mut shell).contains("Luna"), "the connection is lost");
}

/// Pair `generation`'s speech input ready, its default model Luna, and Luna in its catalog.
fn ready_on(generation: u64) -> [LinkEvent; 3] {
    let voice = VoiceView {
        speech_input: PartState::Ready,
        spoken_replies: PartState::Ready,
        multilingual: None,
        gpu: None,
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
        images: None,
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
    (join, open_line_host(shell, stage, now))
}

fn open_line_host(shell: &mut Shell, stage: &fixture::Stage, now: Instant) -> HostId {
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
    host
}

/// The keys release the hold at `at`.
fn release(shell: &mut Shell, at: PhysicalPoint, now: Instant) {
    shell.link.microphone_gate().release(G1);
    key(shell, end(at, now), now);
}

/// The hold's end at `at`, read continuous.
fn end(at: PhysicalPoint, released_at: Instant) -> HoldKey {
    HoldKey::End {
        gesture: G1,
        reason: HoldEnd::Released,
        released_at,
        qpc: 3,
        pointer: Some(ReleasePointer(at)),
        display: None,
        held: TalkHeld::default(),
        continuous: true,
    }
}

/// The root joins the hold's microphone and tells its receipt.
fn receipt(shell: &mut Shell, join: Join, now: Instant) {
    let Join { mut mic, token, .. } = join;
    let gesture = token.gesture();
    assert!(joined(&mut mic).is_ok(), "its device joined");
    shell.native(NativeEvent::Mic(MicEvent::Received(token)), now);
    let receipt = MicEvent::Receipt {
        gesture,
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
                ControlToBrain::ScreenRelease { .. }
                    | ControlToBrain::ScreenReleaseVisible { .. }
                    | ControlToBrain::KeyUp { .. }
            )
        })
        .collect()
}

/// A hold's start wakes the drawing stage, cold through its key-down; with no pointer it starts no
/// line, so the start alone wakes it. Mutation: drop the wake at a hold's start.
#[test]
fn a_hold_s_start_wakes_the_drawing_stage_and_its_key_down_does_not() {
    let now = Instant::now();
    let (mut shell, stage, _heard) = screen_ready(now);
    warm(&mut shell, G1, now);
    let down = stage.warm();
    recognize(&mut shell, G1, None, now);
    assert!(shell.hold.state.pending.is_some(), "the hold began");
    assert_eq!((down, stage.warm()), (false, true), "woken at its start");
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
        started: Ok(()),
    };
    shell.native(started, now);
    let told = told(&heard);
    let [
        ControlToBrain::ScreenReleaseVisible {
            gesture,
            lease: released,
            excluded_qpc,
            pointer,
            ink,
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
    assert_eq!(ink.display.0.size, [2560, 1440]);
    assert_eq!(
        ink.path,
        kumochi_protocol::geometry::VisiblePath::default(),
        "a hold with no drawn line releases no ink"
    );
}

#[test]
fn a_drawn_hold_waits_for_its_frozen_frame_and_releases_only_that_faded_ink() {
    use kumochi_protocol::geometry::VisiblePoint;

    let up = Instant::now();
    let down = up.checked_sub(Duration::from_millis(1250)).unwrap();
    let (mut shell, stage, heard) = screen_ready(down);
    let (join, _) = screen_hold(&mut shell, &stage, down);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.cursor = Box::new(move || Some((ACROSS, down)));
    shell.stage(stage.tick_at(down, Some(Duration::from_millis(8))));
    shell.drawn();
    told(&heard);
    release(&mut shell, PhysicalPoint([903, 321]), up);
    assert!(
        exclusions(&mut shell).is_empty(),
        "the first frame is still out"
    );
    shell.stage_at(stage.hold_answer(1251, None).expect("moving frame"), up);
    assert!(
        exclusions(&mut shell).is_empty(),
        "a moving frame is not the frozen one even if it drew after key-up"
    );
    shell.drawn();
    shell.stage_at(
        stage
            .hold_answer(1250, Some(up))
            .expect("a new frozen frame"),
        up + Duration::from_nanos(1),
    );
    let excludes = snapshots(&mut shell, up);
    assert_eq!(
        shell.capture.stand(),
        Stand::Acquiring,
        "the frozen frame opens the cover"
    );
    land(&mut shell, excludes, up);
    let exclude = drawing_exclude(&stage);
    drawing_excluded(&mut shell, &stage, exclude, up);
    let lease = start(&mut shell).expect("watch starts");
    receipt(&mut shell, join, up);
    watch_started(&mut shell, lease, up);
    let sent = told(&heard);
    let [
        ControlToBrain::ScreenReleaseVisible { ink, pointer, .. },
        ControlToBrain::KeyUp { .. },
    ] = &sent[..]
    else {
        panic!("one release precedes key-up: {sent:?}");
    };
    assert_eq!(*pointer, ReleasePointer(PhysicalPoint([903, 321])));
    assert_eq!(ink.display.0.size, [2560, 1440]);
    assert_eq!(
        ink.path.points(),
        [
            VisiblePoint {
                point: ORIGIN,
                alpha: std::num::NonZeroU8::new(128).unwrap()
            },
            VisiblePoint {
                point: ACROSS,
                alpha: std::num::NonZeroU8::MAX
            },
        ]
    );
    let line = |shell: &Shell| {
        let Scenes::Drawn(drawings) = &shell.scenes else {
            unreachable!("the shell draws");
        };
        let line = drawings.hold_line().expect("the trail still stands");
        (line.start, line.frozen_at, line.samples.len())
    };
    let still = up + Duration::from_millis(500);
    shell.stage_at(stage.tick_at(still, None), still);
    assert_eq!(line(&shell), (down, Some(up), 2));
    for (generation, capture_for) in [(2, CaptureFor::Gesture(G1)), (1, CaptureFor::Turn(1))] {
        shell.apply(LinkEvent::CaptureDone {
            generation,
            capture_for,
        });
        shell.exclusion_turn(still);
        assert_eq!(
            line(&shell),
            (down, Some(up), 2),
            "the wrong completion cannot thaw it"
        );
    }
    let before = Instant::now();
    shell.apply(LinkEvent::CaptureDone {
        generation: 1,
        capture_for: CaptureFor::Gesture(G1),
    });
    let after = Instant::now();
    let (resumed, frozen, points) = line(&shell);
    assert_eq!((frozen, points), (None, 2));
    let resumed_at = |at: Instant| down + at.saturating_duration_since(up);
    assert!((resumed_at(before)..=resumed_at(after)).contains(&resumed));
}

fn shown_drawing_with_screen_hold() -> (Shell, fixture::Stage, Receiver<ControlToBrain>) {
    use crate::drawing::tests::{Jobs, queued};

    let now = Instant::now();
    let jobs = Jobs::default();
    let (mut shell, stage, heard) = unread_with(
        now,
        LinkHandle::detached(),
        CutView::default(),
        queued(&jobs),
    );
    shell.drive(|driver| {
        driver.connected();
        driver.described(1, &Bounded::default());
    });
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    let dock = DockGeometry::new(Position::TopLeft, [0, 0, 2560, 1440], 1.0, None)
        .expect("the dock fits the test display");
    shell.native(NativeEvent::DockPlaced(Some(dock)), now);
    shell.native(NativeEvent::Front(u32::MAX - 1, now), now);
    super::super::drawing_tests::dismissible_drawing(&mut shell);
    super::super::drawing_tests::show_on(&mut shell, &jobs, &stage, |host, request| {
        stage.opened_on(
            host,
            request,
            kumochi_render::Opened {
                origin: PRIMARY_BOUNDS.origin,
                size: PRIMARY_BOUNDS.size,
                scale: 1.0,
                excluded: None,
            },
        )
    });
    assert!(matches!(&shell.scenes, Scenes::Drawn(drawings) if
        drawings.offer_dismissal(1).is_some()));
    (shell, stage, heard)
}

fn sample_over_a_drawing(shell: &mut Shell, stage: &fixture::Stage, down: Instant) -> Join {
    let join = listening_at(shell, G1, Some(ReleasePointer(ORIGIN)), down);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.cursor = Box::new(move || Some((ACROSS, down)));
    shell.stage_at(stage.tick_at(down, Some(Duration::from_millis(8))), down);
    shell.drawn();
    shell.stage_at(stage.hold_answer(0, None).expect("moving hold frame"), down);
    join
}

fn hold_over_a_drawing() -> (Shell, Receiver<ControlToBrain>, LeaseGeneration, Instant) {
    let (mut shell, stage, heard) = shown_drawing_with_screen_hold();
    let down = Instant::now();
    let up = down + Duration::from_millis(1);
    let join = sample_over_a_drawing(&mut shell, &stage, down);
    assert!(matches!(&shell.scenes, Scenes::Drawn(drawings) if
        drawings.offer_dismissal(1).is_none()));
    release(&mut shell, ACROSS, up);
    shell.drawn();
    shell.stage_at(
        stage.hold_answer(1, Some(up)).expect("frozen hold frame"),
        up,
    );

    let excludes = snapshots(&mut shell, up);
    land(&mut shell, excludes, up);
    let exclude = drawing_exclude(&stage);
    drawing_excluded(&mut shell, &stage, exclude, up);
    let lease = start(&mut shell).expect("the frozen frame admits the watch");
    receipt(&mut shell, join, up);
    assert_eq!(counts(&told(&heard)), (0, 0), "still waiting for the watch");
    (shell, heard, lease, up)
}

#[test]
fn a_sampling_hold_hides_dismiss_one() {
    use super::super::drawing_tests::dismissal_updates;

    let (mut shell, stage, _heard) = shown_drawing_with_screen_hold();
    let now = Instant::now();
    super::super::tests::open(&mut shell);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    assert_eq!(dismissal_updates(&mut shell), [true]);
    let _sampling = sample_over_a_drawing(&mut shell, &stage, now);
    assert_eq!(dismissal_updates(&mut shell), [false]);
}

#[test]
fn an_app_switch_with_a_drawing_up_refuses_the_frozen_capture() {
    let (mut shell, heard, lease, up) = hold_over_a_drawing();
    let switched = up + Duration::from_millis(1);
    shell.native(NativeEvent::Front(u32::MAX, switched), switched);
    shell.drawn();
    settle(&mut shell, &mut drop, &mut drop);
    watch_started(&mut shell, lease, switched);

    let sent: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
    assert!(sent.contains(&ControlToBrain::ClearScenes {
        scene_ids: vec![SceneId(1)],
    }));
    assert_eq!(counts(&sent), (0, 1), "the words go without a picture");
    assert!(!shell.ready_to_release(lease, switched));
}

#[test]
fn a_drawing_can_be_listed_while_the_released_trail_fades() {
    use kumochi_shell_core::presenter::DismissTarget;

    let (mut shell, heard, lease, up) = hold_over_a_drawing();
    let choices = |shell: &Shell| {
        let Scenes::Drawn(drawings) = &shell.scenes else {
            unreachable!("the shell draws");
        };
        drawings.offer_dismissal(1).map(|offer| offer.targets)
    };
    watch_started(&mut shell, lease, up);
    assert_eq!(counts(&told(&heard)), (1, 1));
    assert!(choices(&shell).is_none(), "still frozen during capture");
    shell.apply(LinkEvent::CaptureDone {
        generation: 1,
        capture_for: CaptureFor::Gesture(G1),
    });
    assert!(matches!(&shell.scenes, Scenes::Drawn(drawings) if
        drawings.hold_line().is_some_and(|line| line.frozen_at.is_none())));
    assert!(matches!(
        choices(&shell).as_deref(),
        Some([(DismissTarget::Card(SceneId(1)), _)])
    ));
}

#[test]
fn an_opaque_hold_clears_on_its_capture_done_without_starting_a_fade() {
    let up = Instant::now();
    let down = up.checked_sub(Duration::from_millis(1250)).unwrap();
    let (mut shell, stage, heard) = screen_ready(down);
    let (join, _) = screen_hold(&mut shell, &stage, down);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.cursor = Box::new(move || Some((ACROSS, down)));
    shell.stage(stage.tick_at(down, Some(Duration::from_millis(8))));
    shell.drawn();
    told(&heard);
    release(&mut shell, ACROSS, up);
    shell.stage_at(stage.hold_answer(1250, None).expect("moving frame"), up);
    shell.drawn();
    shell.stage_at(stage.opaque_hold_answer(up).expect("frozen frame"), up);
    let excludes = snapshots(&mut shell, up);
    land(&mut shell, excludes, up);
    let exclude = drawing_exclude(&stage);
    drawing_excluded(&mut shell, &stage, exclude, up);
    let lease = start(&mut shell).expect("watch starts");
    receipt(&mut shell, join, up);
    watch_started(&mut shell, lease, up);
    assert_eq!(counts(&told(&heard)), (1, 1));
    assert!(matches!(&shell.scenes, Scenes::Drawn(drawings) if
        drawings.hold_line().is_some_and(|line| line.frozen_at == Some(up))));

    shell.apply(LinkEvent::CaptureDone {
        generation: 1,
        capture_for: CaptureFor::Gesture(G1),
    });
    assert!(matches!(&shell.scenes, Scenes::Drawn(drawings) if drawings.hold_line().is_none()));
}

#[test]
fn a_drawn_hold_has_two_refresh_intervals_to_freeze_or_releases_voice_only() {
    let up = Instant::now();
    let down = up.checked_sub(Duration::from_millis(1499)).unwrap();
    let heard_up = up + Duration::from_millis(1);
    let (mut shell, stage, heard) = screen_ready(down);
    let (join, _) = screen_hold(&mut shell, &stage, down);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.cursor = Box::new(move || Some((ACROSS, down)));
    shell.stage(stage.tick_at(down, Some(Duration::from_millis(8))));
    shell.drawn();
    told(&heard);
    shell.link.microphone_gate().release(G1);
    key(&mut shell, end(ACROSS, up), heard_up);
    let bound = up + Duration::from_millis(16);
    assert_eq!(shell.picture_due(), Some(bound));
    assert!(shell.fine_drawing_wait(bound), "the freeze wait is fine");
    assert!(
        shell.fine_drawing_wait(heard_up),
        "an earlier wake keeps the fine period while the freeze is pending"
    );
    shell.stage_at(
        stage.hold_answer(1500, None).expect("moving frame"),
        heard_up,
    );
    shell.drawn();
    let frozen = stage.hold_answer(1499, Some(up)).expect("frozen frame");
    receipt(&mut shell, join, heard_up);
    shell.due(bound.checked_sub(Duration::from_nanos(1)).unwrap());
    assert_eq!(shell.picture_due(), Some(bound));
    assert_eq!(counts(&told(&heard)), (0, 0));
    shell.stage_at(frozen, bound);
    assert_eq!(shell.picture_due(), None);
    assert!(
        !shell.fine_drawing_wait(bound),
        "settling drops the fine period"
    );
    assert_eq!(exclusions(&mut shell), []);
    assert_eq!(counts(&told(&heard)), (0, 1));
    shell.due(bound);
    assert_eq!(counts(&told(&heard)), (0, 0));
}

#[cfg(windows)]
#[test]
fn an_earlier_pump_wake_keeps_the_frozen_receipt_wait_fine_during_dispatch() {
    use kumochi_shell_core::presenter::owner::{Port as _, WakeKind};

    use crate::platform::fine_held;

    thread_local! {
        static DURING_WAKE: Cell<Option<usize>> = const { Cell::new(None) };
    }

    let early = Instant::now();
    let down = early + Duration::from_secs(60);
    let up = down + Duration::from_millis(1);
    let (mut shell, stage, _heard) = screen_ready(down);
    let (_join, _) = screen_hold(&mut shell, &stage, down);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.cursor = Box::new(move || Some((ACROSS, down)));
    shell.stage_at(stage.tick_at(down, Some(Duration::from_millis(8))), down);
    shell.drawn();
    release(&mut shell, ACROSS, up);
    let bound = up + Duration::from_millis(16);
    assert_eq!(shell.picture_due(), Some(bound));
    shell.drive(|driver| driver.arm_watchdog(Some((early, WakeKind::AuthoredRest))));
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.primary = || {
        if DURING_WAKE.get().is_none() {
            DURING_WAKE.set(Some(fine_held()));
        }
        Some((PRIMARY_BOUNDS, 1.0))
    };

    let (links, input) = async_channel::unbounded();
    let (_natives, natives) = async_channel::unbounded();
    let (_sink, events) = crate::drawing::route();
    let fired = Cell::new(false);
    let mut cx = Context::from_waker(Waker::noop());
    let mut pumping = pin!(run(
        shell,
        input,
        natives,
        Some(Stage {
            events,
            timer: |at| {
                let fired = &fired;
                poll_fn(move |_| {
                    if at == early && fired.replace(false) {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
            },
        }),
        super::super::tests::WIRED,
        |_| {},
        |_| {},
    ));
    assert!(pumping.as_mut().poll(&mut cx).is_pending());
    assert_eq!(fine_held(), 1, "one guard before the earlier wake");

    DURING_WAKE.set(None);
    fired.set(true);
    assert!(pumping.as_mut().poll(&mut cx).is_pending());
    assert_eq!(DURING_WAKE.get(), Some(1), "still fine during the wake");
    assert_eq!(fine_held(), 1, "one guard for the remaining freeze wait");

    links.close();
    assert_eq!(pumping.as_mut().poll(&mut cx), Poll::Ready(()));
    assert_eq!(fine_held(), 0, "no guard when the pump exits");
}

#[test]
fn a_published_key_up_keeps_the_picture_and_only_the_earlier_trail() {
    assert_eq!(release_before_tick(G1, Some(ACROSS), 500, 0), Some(ACROSS));
}

#[test]
fn a_coarse_release_date_keeps_the_point_read_before_the_callback() {
    assert_eq!(release_before_tick(G1, Some(ACROSS), 500, 10), Some(ACROSS));
}

#[test]
fn a_second_hold_after_a_published_release_still_draws() {
    assert_eq!(release_before_tick(G2, Some(ACROSS), 500, 0), Some(ACROSS));
}

#[test]
fn a_move_after_key_up_cannot_start_a_trail() {
    assert_eq!(release_before_tick(G1, None, 500, 0), None);
}

#[test]
fn a_late_read_cannot_replace_a_faded_trail() {
    assert_eq!(release_before_tick(G1, Some(ACROSS), 1600, 0), None);
}

fn release_before_tick(
    gesture: GestureId,
    endpoint: Option<PhysicalPoint>,
    age_ms: u32,
    early_ms: u64,
) -> Option<PhysicalPoint> {
    let mut now = Instant::now();
    let cuts = CutView::default();
    let (mut shell, stage, heard) = unread_on(now, LinkHandle::recording().0, cuts.clone());
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    let (route, events) = async_channel::unbounded();
    let hold = Hold::new(shell.link.clone(), route, cuts, || {});
    let keys = Fake { refuse: false };
    if gesture == G2 {
        let first = chord(&hold, &keys, Edge::Down, now).unwrap();
        deliver(&hold, &keys, Event::Deadline, first);
        chord(&hold, &keys, Edge::Up, first);
        for event in native_events(&events) {
            shell.native(event, first);
        }
        settled(&mut shell);
        now = first + Duration::from_secs(1);
    }
    let down = chord(&hold, &keys, Edge::Down, now).expect("chord deadline");
    deliver(&hold, &keys, Event::Deadline, down);
    for event in native_events(&events) {
        shell.native(event, down);
    }
    let running = admit_pending(&mut shell, gesture, down);
    let join = listening_from(&mut shell, gesture, &running, down);
    open_line_host(&mut shell, &stage, down);
    let up = down + Duration::from_millis(age_ms.into());
    if let Some(point) = endpoint {
        let Scenes::Drawn(drawings) = &mut shell.scenes else {
            unreachable!()
        };
        let ms = if early_ms == 0 { 0 } else { age_ms - 5 };
        let sampled = down + Duration::from_millis(ms.into());
        drawings.cursor = Box::new(move || Some((point, sampled)));
        shell.stage_at(stage.tick_at(sampled, None), sampled);
        shell.drawn();
        shell.stage_at(stage.hold_answer(ms, None).expect("moving frame"), sampled);
    }
    told(&heard);

    let at = EventTime::new(up)
        .with_occurrence(up.checked_sub(Duration::from_millis(early_ms)).unwrap())
        .with_queued_press(2)
        .with_keyboard_read(Ok);
    for key in [Key::ChordFirst, Key::ChordSecond] {
        let event = Event::Key {
            key,
            edge: Edge::Up,
        };
        hold.deliver(1, &keys, event, at, || None);
    }
    let read = up + Duration::from_micros(50);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!()
    };
    drawings.cursor = Box::new(move || Some((PhysicalPoint([980, 400]), read)));
    let due = up.checked_sub(Duration::from_millis(1)).unwrap();
    shell.stage_at(stage.tick_at(due, None), read);
    for event in native_events(&events) {
        shell.native(event, read);
    }
    if endpoint.is_some() {
        shell.drawn();
        let frozen = stage.hold_answer(age_ms, Some(up)).expect("frozen frame");
        shell.stage_at(frozen, read);
    }
    let excludes = snapshots(&mut shell, read);
    land(&mut shell, excludes, read);
    drawing_excluded(&mut shell, &stage, drawing_exclude(&stage), read);
    let lease = start(&mut shell).expect("watch starts");
    receipt(&mut shell, join, read);
    watch_started(&mut shell, lease, read);
    let sent = told(&heard);
    let [
        ControlToBrain::ScreenReleaseVisible { ink, .. },
        ControlToBrain::KeyUp { .. },
    ] = &sent[..]
    else {
        panic!("one picture before key-up: {sent:?}");
    };
    ink.path.points().last().map(|sample| sample.point)
}

#[test]
fn a_tick_read_after_key_up_cannot_supply_release_ink() {
    let down = Instant::now();
    let up = down + Duration::from_millis(1499);
    let later = up + Duration::from_millis(1);
    let (mut shell, stage, heard) = screen_ready(down);
    let (join, _) = screen_hold(&mut shell, &stage, down);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.cursor = Box::new(move || Some((ACROSS, down)));
    shell.stage_at(stage.tick_at(down, Some(Duration::from_millis(8))), down);
    shell.drawn();
    shell.stage_at(stage.hold_answer(0, None).expect("moving frame"), down);
    told(&heard);

    shell.link.microphone_gate().release(G1);
    let queued_end = end(ACROSS, up);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.cursor = Box::new(move || Some((PhysicalPoint([903, 321]), later)));
    let due = up.checked_sub(Duration::from_millis(1)).unwrap();
    shell.stage_at(stage.tick_at(due, None), later);
    key(&mut shell, queued_end, later);
    receipt(&mut shell, join, later);

    assert_eq!(shell.picture_due(), None, "the read was after key-up");
    assert!(exclusions(&mut shell).is_empty(), "no cover was requested");
    assert_eq!(counts(&told(&heard)), (0, 1), "voice only");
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
            started: Ok(()),
        },
        now,
    );
    shell.exclusion_turn(now);
}

/// How many screen releases and key-ups the brain was told.
fn counts(told: &[ControlToBrain]) -> (usize, usize) {
    let releases = told.iter().filter(|told| {
        matches!(
            told,
            ControlToBrain::ScreenRelease { .. } | ControlToBrain::ScreenReleaseVisible { .. }
        )
    });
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
        reason: HoldEnd::Cancelled,
        released_at: now,
        qpc: 4,
        pointer: None,
        display: None,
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

/// The talk keys go down again while the last release is still being covered, before its watch
/// listens: nothing was captured yet, so the picture goes, read after that press. Mutation: a
/// key-down cancels the release under way.
#[test]
fn talk_keys_down_again_before_the_watch_leave_the_picture() {
    let now = Instant::now();
    let (mut shell, stage, heard, join, exclude) = covering(now);
    warm(&mut shell, GestureId(2), now);
    drawing_excluded(&mut shell, &stage, exclude, now);
    let lease = start(&mut shell).expect("the granted cover starts the watch");
    receipt(&mut shell, join, now);
    watch_started(&mut shell, lease, now);
    let told = told(&heard);
    let [
        ControlToBrain::ScreenReleaseVisible {
            gesture,
            excluded_qpc,
            ..
        },
        ControlToBrain::KeyUp { gesture: up, .. },
    ] = &told[..]
    else {
        panic!("one screen release, then one key-up: {told:?}");
    };
    assert_eq!((*gesture, *up), (G1, G1));
    assert_eq!(*excluded_qpc, 1_004, "read after the press");
}

/// The same once the watch listens, which counts a fresh press of a talk key as a change: the
/// picture is dropped and the words still go. Mutation: `screen_unchanged` reads only
/// `listening()`.
#[test]
fn talk_keys_down_again_once_the_watch_listens_drop_the_picture() {
    let now = Instant::now();
    let (mut shell, heard, join, asks) = marks_starting(now);
    let [WatchAsk::Start { lease, changed, .. }] = &asks[..] else {
        panic!("one start: {asks:?}");
    };
    changed.set();
    warm(&mut shell, GestureId(2), now);
    receipt(&mut shell, join, now);
    watch_started(&mut shell, *lease, now);
    assert_eq!(counts(&told(&heard)), (0, 1), "voice only");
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

#[derive(Clone, Copy)]
enum DuringChord {
    Answer,
    Steady,
    Rename,
    WithdrawAndRestore,
}

fn admissions(heard: &Receiver<ControlToBrain>) -> Vec<ControlToBrain> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|sent| {
            matches!(
                sent,
                ControlToBrain::KeyDown { .. }
                    | ControlToBrain::VoiceHoldRecognized { .. }
                    | ControlToBrain::ScreenHoldRecognized { .. }
                    | ControlToBrain::TaskHoldRecognized { .. }
            )
        })
        .collect()
}

/// The `Warm`s the keys told.
fn warms(told: &[NativeEvent]) -> usize {
    let warm = |event: &&NativeEvent| {
        let NativeEvent::Hold { key, .. } = event else {
            return false;
        };
        matches!(key, HoldKey::Warm { .. })
    };
    told.iter().filter(warm).count()
}

/// Let a link batch overtake the keys before the pump sees Warm or a cut is recognized.
fn delayed_chord(block: TurnBlock, change: DuringChord) {
    let now = Instant::now();
    let cuts = CutView::default();
    let (mut shell, _stage, heard) = unread_on(now, LinkHandle::recording().0, cuts.clone());
    let (route, events) = async_channel::unbounded();
    let hold = Hold::new(shell.link.clone(), route, cuts, || {});
    let keys = Fake { refuse: false };
    if matches!(change, DuringChord::Answer) {
        shell.chat_settle(now);
        assert_eq!(shell.hold.gates.offer_now(), None);
    } else {
        answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
        assert!(shell.hold.gates.offer_now().is_some());
    }
    speech_keeps_out(&shell, block, now);
    let due = chord(&hold, &keys, Edge::Down, now).expect("chord deadline");
    let cut = block == TurnBlock::Speech;
    let down = native_events(&events);
    assert_eq!(warms(&down), usize::from(!cut), "only ordinary chords warm");
    match change {
        DuringChord::Answer => answer_choice(&mut shell, &heard, SavedChoice::Inherit, now),
        DuringChord::Steady => {}
        DuringChord::Rename => {
            let mut state = on();
            let ScreenHolds::On { model, .. } = &mut state else {
                unreachable!()
            };
            *model = ModelName::new("Renamed").expect("valid");
            batch(
                &mut shell,
                [LinkEvent::ScreenHolds {
                    generation: 1,
                    state,
                }],
            );
        }
        DuringChord::WithdrawAndRestore => {
            batch(&mut shell, defaulted(1, &twin()));
            assert_eq!(shell.hold.gates.offer_now(), None);
            batch(&mut shell, defaulted(1, &luna()));
        }
    }
    assert!(shell.hold.gates.offer_now().is_some(), "ready by delivery");
    for event in down {
        shell.native(event, now);
    }
    deliver(&hold, &keys, Event::Deadline, due);
    for event in native_events(&events) {
        shell.native(event, due);
    }
    let resumed = due + RECHECK;
    if cut {
        assert!(
            admissions(&heard).is_empty(),
            "no KeyDown while speech drains"
        );
        speech_keeps_out(&shell, TurnBlock::Open, due);
        shell.native(NativeEvent::Tick, resumed);
        let stops = shell
            .link
            .output()
            .speech_for_tests(|speech| speech.stops.clone());
        assert_eq!(stops, [(RunId(7), true)]);
    }
    let controls = admissions(&heard);
    let [
        ControlToBrain::KeyDown {
            gesture: G1,
            t_qpc: STAMP,
        },
        recognized,
    ] = &controls[..]
    else {
        panic!("one key-down and recognition: {controls:?}");
    };
    match change {
        DuringChord::Steady | DuringChord::Rename => assert!(matches!(
            recognized,
            ControlToBrain::ScreenHoldRecognized {
                gesture: G1,
                notice: Some(NoticeRevision::FIRST),
                ..
            }
        )),
        DuringChord::Answer | DuringChord::WithdrawAndRestore => {
            assert!(matches!(
                recognized,
                ControlToBrain::VoiceHoldRecognized { gesture: G1, .. }
            ));
            let running = admit_pending(&mut shell, G1, resumed);
            let join = listening_from(&mut shell, G1, &running, resumed);
            release(&mut shell, ACROSS, resumed);
            assert_eq!(exclusions(&mut shell), []);
            receipt(&mut shell, join, resumed);
            assert_eq!(counts(&told(&heard)), (0, 1));
        }
    }
}

#[test]
fn an_answer_before_warm_delivery_cannot_give_the_chord_the_screen() {
    delayed_chord(TurnBlock::Open, DuringChord::Answer);
}

#[test]
fn an_answer_before_cut_recognition_cannot_give_the_chord_the_screen() {
    delayed_chord(TurnBlock::Speech, DuringChord::Answer);
}

#[test]
fn a_delayed_chord_keeps_a_renamed_offer_but_not_a_republished_one() {
    for block in [TurnBlock::Open, TurnBlock::Speech] {
        delayed_chord(block, DuringChord::Steady);
        delayed_chord(block, DuringChord::Rename);
        delayed_chord(block, DuringChord::WithdrawAndRestore);
    }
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

/// A listed own model is asked about by name, and until its answer comes a hold is voice only
/// under a notice that names no model. Mutation: skip the ask in `model_settle`.
#[test]
fn a_listed_own_model_is_asked_about_and_stays_voice_only_until_answered() {
    use kumochi_protocol::message::ScreenRecipient;

    let now = Instant::now();
    let (mut shell, _stage, heard) = unread(now);
    let own = ModelChoice {
        model: twin().slug,
        ..sol()
    };
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(own.clone()), now);
    shell.chat_settle(now);
    let asked: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|sent| matches!(sent, ControlToBrain::ScreenOfferFor(_)))
        .collect();
    assert_eq!(
        asked,
        [ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
            connection: own.connection,
            slug: own.model,
        }))],
        "the ask names the chat's own model"
    );
    assert_eq!(shell.current_offer(), None);
    assert_eq!(shell.hold.gates.offer_now(), None);
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, Some(ReleasePointer(ORIGIN)), now);
    let controls: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
    assert_eq!(
        controls,
        [
            ControlToBrain::KeyDown {
                gesture: G1,
                t_qpc: 1,
            },
            ControlToBrain::VoiceHoldRecognized {
                gesture: G1,
                thread: Some(ThreadId(1)),
                selection: 1,
            },
        ]
    );
    assert!(notice_is(&shell, ScreenNotice::NotReady));
}

/// Kumo's row in the list a stopped task's note asks for, with `choice`.
fn listed(shell: &mut Shell, choice: Option<ModelChoice>) {
    shell.chat.fixture_update(|threads, _| {
        threads.connected();
        threads.show();
        threads.events.push(PageEvent {
            id: EventId(1),
            created_ms: 0,
            run: None,
            kind: PageEventKind::TaskStopped {
                thread: ThreadId(2),
                run: RunId(1),
            },
            text: String::new(),
            cut: false,
            written: false,
        });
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
            app: None,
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
    shell.screen_moved();
    shell.screen_settled();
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
    shell.native(NativeEvent::KeysLost(KeysLoss::Failed), now);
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
        key: end(ACROSS, Instant::now()),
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

fn standing_change_while_starting(updates: impl IntoIterator<Item = ScreenHolds>) {
    let now = Instant::now();
    let (mut shell, heard, join, lease) = starting(now);
    for state in updates {
        let event = LinkEvent::ScreenHolds {
            generation: 1,
            state,
        };
        batch(&mut shell, [event]);
    }
    assert!(notice_is(&shell, ScreenNotice::On(&luna().display_name)));
    receipt(&mut shell, join, now);
    watch_started(&mut shell, lease, now);
    assert_eq!(counts(&told(&heard)), (0, 1));
    assert!(!shell.capture.has_published_capture(now));
    assert!(given_back(&shell));
    settled(&mut shell);
}

#[test]
fn a_new_standing_revision_while_starting_refuses_the_release() {
    standing_change_while_starting([ScreenHolds::On {
        model: luna().display_name,
        connection: ConnectionKind::ChatGpt,
        slug: luna().slug,
        revision: NoticeRevision::FIRST.next(),
    }]);
}

#[test]
fn a_standing_offer_restored_while_starting_cannot_revive_the_release() {
    standing_change_while_starting([ScreenHolds::Off(ScreenOff::NotReady), on()]);
}

#[test]
fn a_standing_label_change_while_starting_keeps_the_release() {
    let now = Instant::now();
    let (mut shell, heard, join, lease) = starting(now);
    let name = ModelName::new("Luna renamed").unwrap();
    let state = ScreenHolds::On {
        model: name.clone(),
        connection: ConnectionKind::ChatGpt,
        slug: luna().slug,
        revision: NoticeRevision::FIRST,
    };
    let event = LinkEvent::ScreenHolds {
        generation: 1,
        state,
    };
    batch(&mut shell, [event]);
    assert!(notice_is(&shell, ScreenNotice::On(&name)));
    receipt(&mut shell, join, now);
    watch_started(&mut shell, lease, now);
    let sent = told(&heard);
    let [
        ControlToBrain::ScreenReleaseVisible {
            gesture: G1,
            lease: held,
            notice,
            ..
        },
        ControlToBrain::KeyUp { gesture: G1, .. },
    ] = sent.as_slice()
    else {
        panic!("one release, then key-up: {sent:?}");
    };
    assert_eq!((*held, *notice), (lease, Some(NoticeRevision::FIRST)));
    assert!(shell.capture.has_published_capture(now));
}

/// A covered hold still needs its offer when the watch answers, even if a new ask has
/// restored the very same model and revision. The voice release goes on either way.
#[test]
fn a_correlated_offer_lost_while_starting_never_dispatches_the_release() {
    use kumochi_protocol::message::ScreenRecipient;

    for (lost, restored) in [(false, false), (true, false), (true, true)] {
        let now = Instant::now();
        let (mut shell, stage, heard) = unread(now);
        let model = twin();
        let choice = ModelChoice {
            model: model.slug.clone(),
            ..sol()
        };
        answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice), now);
        let revision = NoticeRevision::FIRST.next();
        let answer = |shell: &mut Shell| {
            let target = shell.chat.runs().screen_request_target(&shell.prefs);
            let mut runs = shell.chat.runs_mut();
            runs.screen_ask(target, now, |ask| {
                assert_eq!(
                    ask,
                    ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
                        connection: ConnectionKind::ChatGpt,
                        slug: model.slug.clone(),
                    }))
                );
                true
            });
            let reply = ScreenHolds::On {
                model: model.display_name.clone(),
                connection: ConnectionKind::ChatGpt,
                slug: model.slug.clone(),
                revision,
            };
            runs.screen_answered(1, target, reply, now);
            drop(runs);
            shell.hold_screen_changed();
            assert_eq!(
                shell.current_offer().map(|offer| offer.revision),
                Some(revision)
            );
        };
        answer(&mut shell);
        let (join, _) = screen_hold(&mut shell, &stage, now);
        release(&mut shell, ACROSS, now);
        let excludes = snapshots(&mut shell, now);
        land(&mut shell, excludes, now);
        let exclude = drawing_exclude(&stage);
        drawing_excluded(&mut shell, &stage, exclude, now);
        let lease = start(&mut shell).expect("watch starting");
        assert_eq!(counts(&told(&heard)), (0, 0));
        if lost {
            batch(
                &mut shell,
                [LinkEvent::ScreenHolds {
                    generation: 1,
                    state: ScreenHolds::Off(ScreenOff::NotReady),
                }],
            );
            assert_eq!(shell.current_offer(), None);
        }
        if restored {
            answer(&mut shell);
        }
        receipt(&mut shell, join, now);
        watch_started(&mut shell, lease, now);
        let sent = told(&heard);
        assert_eq!(counts(&sent), (usize::from(!lost), 1), "{lost} {restored}");
        assert_eq!(given_back(&shell), lost);
        if !lost {
            assert!(matches!(
                sent.as_slice(),
                [ControlToBrain::ScreenReleaseVisible { gesture: G1, lease: held, notice: Some(seen), .. },
                 ControlToBrain::KeyUp { gesture: G1, .. }] if *held == lease && *seen == revision
            ));
        }
    }
}

/// An offer invalidated while starting and then re-answered with the same model and revision,
/// with no gate publication in between: the final `Runs::screen_release` check still refuses
/// it. The gate holds the offer it held at the start, so a release kept from then and checked
/// only against `offer_now()` would go. Mutation: retain the prebuilt release.
#[test]
fn a_target_unsettled_while_starting_refuses_the_release_even_reanswered() {
    use kumochi_protocol::message::ScreenRecipient;

    let now = Instant::now();
    let (mut shell, stage, heard) = unread(now);
    let model = twin();
    let choice = ModelChoice {
        model: model.slug.clone(),
        ..sol()
    };
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice), now);
    let revision = NoticeRevision::FIRST.next();
    let answer = |shell: &mut Shell, publish: bool| {
        let target = shell.chat.runs().screen_request_target(&shell.prefs);
        let mut runs = shell.chat.runs_mut();
        runs.screen_ask(target, now, |ask| {
            assert_eq!(
                ask,
                ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
                    connection: ConnectionKind::ChatGpt,
                    slug: model.slug.clone(),
                }))
            );
            true
        });
        let reply = ScreenHolds::On {
            model: model.display_name.clone(),
            connection: ConnectionKind::ChatGpt,
            slug: model.slug.clone(),
            revision,
        };
        runs.screen_answered(1, target, reply, now);
        drop(runs);
        if publish {
            shell.hold_screen_changed();
            assert_eq!(
                shell.current_offer().map(|offer| offer.revision),
                Some(revision)
            );
        }
    };
    answer(&mut shell, true);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    release(&mut shell, ACROSS, now);
    let excludes = snapshots(&mut shell, now);
    land(&mut shell, excludes, now);
    let exclude = drawing_exclude(&stage);
    drawing_excluded(&mut shell, &stage, exclude, now);
    let lease = start(&mut shell).expect("watch starting");
    assert_eq!(counts(&told(&heard)), (0, 0));
    shell
        .chat
        .runs_mut()
        .observe_screen_target(ScreenTarget::Unsettled);
    answer(&mut shell, false);
    let target = shell.chat.runs().screen_target(&shell.prefs);
    assert!(
        matches!(shell.chat.runs().screen_notice(target), ScreenNotice::On(_)),
        "the re-answer reads On again"
    );
    receipt(&mut shell, join, now);
    assert_eq!(
        refusal(|| watch_started(&mut shell, lease, now)),
        "ScreenReleaseNotDue",
        "the latched release went with the offer, though the notice reads On again"
    );
    assert_eq!(counts(&told(&heard)), (0, 1), "no release, one key-up");
    assert!(!shell.capture.has_published_capture(now));
    assert!(given_back(&shell));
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

/// The reason the one release refusal `road` logs names.
fn refusal(road: impl FnOnce()) -> String {
    let log = kumochi_shell_core::presenter::fixture::logged(road);
    let failed: Vec<_> = (log.lines())
        .filter(|line| line.contains("voice::release: held speech input failed"))
        .collect();
    let [line] = failed[..] else {
        panic!("one release failure: {log}");
    };
    let (_, reason) = line
        .rsplit_once("reason=")
        .expect("the failure names a reason");
    reason.to_owned()
}

/// A refused screen release's warning names the guard that refused it, one per road: a watch the
/// UI thread couldn't start for now or for good, a quit, a lost session and lost keys while
/// starting, a display change and the lease's lifetime while starting, an offer republished while
/// starting, and a model change that took the hold's input. Mutation: log every refusal under one
/// reason.
#[test]
fn a_refused_release_names_its_guard() {
    type Road = fn(&mut Shell, LeaseGeneration, Instant);
    let roads: [(Road, &str); 9] = [
        (
            |shell, lease, now| {
                let started = NativeEvent::WatchStarted {
                    lease,
                    started: Err(Unstarted::NotNow),
                };
                shell.native(started, now);
            },
            "ScreenWatchNotReady",
        ),
        (
            |shell, lease, now| {
                assert!(matches!(shell.end(Act::Quit), Some(Act::Quit)));
                watch_started(shell, lease, now);
            },
            "ScreenQuit",
        ),
        (
            |shell, lease, now| {
                shell.session.as_ref().expect("connected").close();
                watch_started(shell, lease, now);
            },
            "ScreenSessionClosed",
        ),
        (
            |shell, lease, now| {
                // As the watch reads lost keys before their loss ends the hold.
                shell.keys.state = KeysState::Lost(KeysLoss::Failed);
                watch_started(shell, lease, now);
            },
            "ScreenKeysLost",
        ),
        (
            |shell, lease, now| {
                let started = NativeEvent::WatchStarted {
                    lease,
                    started: Err(Unstarted::Gone),
                };
                shell.native(started, now);
            },
            "ScreenWatchNotStarted",
        ),
        (
            |shell, _, now| {
                // As the UI thread places a display: the old one's bit, then the new one.
                shell.display.as_ref().expect("placed").set();
                shell.native(NativeEvent::Display(Changed::default()), now);
                shell.exclusion_turn(now);
            },
            "ScreenDisplayChanged",
        ),
        (
            |shell, _, now| {
                shell.native(NativeEvent::Tick, now + LIFETIME);
                shell.exclusion_turn(now + LIFETIME);
            },
            "ScreenLeaseLapsed",
        ),
        (
            |shell, lease, now| {
                let state = ScreenHolds::On {
                    model: luna().display_name,
                    connection: ConnectionKind::ChatGpt,
                    slug: luna().slug,
                    revision: NoticeRevision::FIRST.next(),
                };
                batch(
                    shell,
                    [LinkEvent::ScreenHolds {
                        generation: 1,
                        state,
                    }],
                );
                watch_started(shell, lease, now);
            },
            "ScreenOfferChanged",
        ),
        (
            |shell, lease, now| {
                set_model(shell);
                watch_started(shell, lease, now);
            },
            "ScreenInputMoved",
        ),
    ];
    for (road, reason) in roads {
        let now = Instant::now();
        let (mut shell, heard, join, lease) = starting(now);
        receipt(&mut shell, join, now);
        assert_eq!(refusal(|| road(&mut shell, lease, now)), reason);
        assert_eq!(counts(&told(&heard)).0, 0, "{reason}: no screen release");
    }
}

/// A release whose control write fails names the write. Mutation: log the write's failure under
/// any other reason.
#[test]
fn a_release_whose_write_fails_names_the_write() {
    let now = Instant::now();
    let (mut shell, heard, join, lease) = starting(now);
    receipt(&mut shell, join, now);
    drop(heard);
    assert_eq!(
        refusal(|| watch_started(&mut shell, lease, now)),
        "ScreenReleaseSend"
    );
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
        reason: HoldEnd::Released,
        released_at: now,
        qpc: 3,
        pointer: Some(ReleasePointer(ACROSS)),
        display: None,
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

/// The display `screen_ready`'s primary reads as, and one beside it.
const PRIMARY: ScreenDisplay = ScreenDisplay {
    origin: [0, 0],
    size: [2560, 1440],
    dpi: 96,
};
const BESIDE: ScreenDisplay = ScreenDisplay {
    origin: [2560, 0],
    size: [1920, 1080],
    dpi: 96,
};

/// The screen-watch asks the pump owes the UI thread; anything else stays.
fn watch_asks(shell: &mut Shell) -> Vec<WatchAsk> {
    let mut asks = Vec::new();
    for owed in std::mem::take(&mut shell.owed) {
        match owed {
            Owed::Next(Next::Watch(ask)) => asks.push(ask),
            owed => shell.owed.push(owed),
        }
    }
    asks
}

fn presenter(shell: &Shell) -> &kumochi_shell_core::presenter::Presenter {
    let Scenes::Drawn(drawings) = &shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.presenter()
}

/// [`covering`], then the drawing covered: the watch asks the pump owes the UI thread.
fn marks_starting(now: Instant) -> (Shell, Receiver<ControlToBrain>, Join, Vec<WatchAsk>) {
    let (mut shell, stage, heard, join, exclude) = covering(now);
    drawing_excluded(&mut shell, &stage, exclude, now);
    let asks = watch_asks(&mut shell);
    (shell, heard, join, asks)
}

/// A hold whose screen release went: the watch listens on the returned bit.
fn marks_released(now: Instant) -> (Shell, Receiver<ControlToBrain>, LeaseGeneration, Changed) {
    let (mut shell, heard, join, asks) = marks_starting(now);
    let [WatchAsk::Start { lease, changed, .. }] = &asks[..] else {
        panic!("one start: {asks:?}");
    };
    let (lease, bit) = (*lease, changed.clone());
    receipt(&mut shell, join, now);
    watch_started(&mut shell, lease, now);
    assert_eq!(counts(&told(&heard)), (1, 1), "the release went");
    (shell, heard, lease, bit)
}

/// A `RunState` of `run`, answering, from `origin`.
fn run_state(shell: &mut Shell, run: u64, origin: Option<RunOrigin>) {
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(1),
        phase: Phase::Answering,
        error: None,
        origin,
    });
}

fn scene_data(shell: &mut Shell, frame: DataToShell) {
    shell.apply(LinkEvent::SceneData {
        generation: 1,
        frame: kumochi_scene::deferred::Deferred::new(frame, 0),
        bytes: 0,
    });
}

/// A screen scene of `run` begins and commits its first mark; its picture is of `display`.
fn mark(shell: &mut Shell, scene: u64, run: u64, display: ScreenDisplay) {
    use kumochi_scene::{Record, parse_screen_draw_record, screen};
    let begin = br#"{"begin":{"scene":"marks","surface":"screen","alt":""}}"#;
    let Ok(Record::Begin(mut begin)) = parse_screen_draw_record(begin) else {
        panic!("a screen begin record");
    };
    screen::stamp(&mut begin, [1280, 720], display).expect("stamped");
    let step =
        br#"{"step":{"id":"s","put":[{"highlight":{"id":"h","target":{"box":[1,2,3,4]}}}]}}"#;
    let Ok(Record::Step(step)) = parse_screen_draw_record(step) else {
        panic!("a screen step record");
    };
    let scene = SceneId(scene);
    let layout_version = kumochi_shell_core::presenter::fixture::header().layout_version;
    let header = SceneHeader {
        begin,
        layout_version,
    };
    scene_data(shell, DataToShell::SceneBegin { scene, header });
    let commit = DataToShell::SceneStepCommit {
        run: RunId(run),
        scene,
        index: 0,
        step,
        speech: None,
    };
    scene_data(shell, commit);
}

/// The scenes the brain was told were skipped; everything else it was told is dropped.
fn skipped(heard: &Receiver<ControlToBrain>) -> Vec<SceneId> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter_map(|told| match told {
            ControlToBrain::SceneSkipped { scene } => Some(scene),
            _ => None,
        })
        .collect()
}

/// [`marks_released`], then the hold's run named and its first mark shown.
fn marks_shown(now: Instant) -> (Shell, Receiver<ControlToBrain>, Changed) {
    let (mut shell, heard, _, bit) = marks_released(now);
    run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
    mark(&mut shell, 10, 2, PRIMARY);
    assert_eq!(presenter(&shell).marks_shown(), Some(RunId(2)));
    assert_eq!(skipped(&heard), []);
    (shell, heard, bit)
}

/// A click while the capture is still live revokes its lease, though a data frame reads the
/// presenter's bit before the click's wake: the release watch reads the presenter's watch, which
/// keeps the change. Mutation: `screen_unchanged` reads only the bit.
#[test]
fn a_click_while_listening_revokes_the_lease_though_a_frame_reads_the_bit_first() {
    let now = Instant::now();
    let (mut shell, heard, lease, bit) = marks_released(now);
    assert!(shell.ready_to_release(lease, now));
    bit.set();
    let header = kumochi_shell_core::presenter::fixture::header();
    let scene = SceneId(3);
    scene_data(&mut shell, DataToShell::SceneBegin { scene, header });
    assert!(!bit.is_set(), "the frame read the bit");
    shell.native(NativeEvent::ScreenWoke, now);
    assert!(!shell.ready_to_release(lease, now));
    let lapsed = std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|told| *told == ControlToBrain::ExclusionLapsed { lease })
        .count();
    assert_eq!(lapsed, 1, "the published lease lapsed");
}

/// A drawing shell's release asks the UI thread to start once, through the presenter, and the
/// capture's end leaves the watch listening for the marks: no stop. Mutations: keep the release
/// watch's own start; stop at every exit.
#[test]
fn a_drawn_release_starts_once_and_its_capture_s_end_stops_nothing() {
    let now = Instant::now();
    let (_, _, _, asks) = marks_starting(now);
    assert!(
        matches!(asks[..], [WatchAsk::Start { .. }]),
        "one start: {asks:?}"
    );
    let (mut shell, _heard, _, _) = marks_released(now);
    shell.apply(LinkEvent::CaptureDone {
        generation: 1,
        capture_for: CaptureFor::Gesture(G1),
    });
    shell.exclusion_turn(now);
    assert!(shell.watch.is_none(), "the release watch ended");
    assert_eq!(watch_asks(&mut shell).len(), 0, "nothing stops");
    assert!(presenter(&shell).screen_unchanged());
}

/// A watch the UI thread couldn't start fails the release, and the hold's mark is then skipped.
/// Mutation: the exit leaves the presenter's watch as it is.
#[test]
fn a_watch_that_cannot_start_skips_the_hold_s_mark() {
    let now = Instant::now();
    let (mut shell, heard, join, asks) = marks_starting(now);
    let [WatchAsk::Start { lease, .. }] = &asks[..] else {
        panic!("one start: {asks:?}");
    };
    receipt(&mut shell, join, now);
    shell.native(
        NativeEvent::WatchStarted {
            lease: *lease,
            started: Err(Unstarted::Gone),
        },
        now,
    );
    assert!(given_back(&shell));
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
    assert!(!presenter(&shell).screen_unchanged());
    assert!(matches!(watch_asks(&mut shell)[..], [WatchAsk::Stop]));
    run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
    mark(&mut shell, 10, 2, PRIMARY);
    assert_eq!(presenter(&shell).marks_shown(), None);
}

/// The hold's marks show only once its first state names its run: an earlier run's mark, queued
/// before that, is skipped. Mutation: name the watch on any newer run.
#[test]
fn a_hold_s_marks_show_only_once_its_first_state_names_its_run() {
    let now = Instant::now();
    let (mut shell, heard, _, _) = marks_released(now);
    run_state(&mut shell, 1, None);
    mark(&mut shell, 9, 1, PRIMARY);
    assert_eq!(skipped(&heard), [SceneId(9)]);
    run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
    mark(&mut shell, 10, 2, PRIMARY);
    assert_eq!(presenter(&shell).marks_shown(), Some(RunId(2)));
    assert_eq!(skipped(&heard), []);
}

thread_local! {
    /// The window a scripted system reads in front of the others; none when it can't be read.
    static FRONT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(Some(7)) };
}

/// [`marks_starting`] on a system that tells of no window of the app in front coming forward by
/// itself, as the Mac: the release reads `FRONT`.
fn front_starting(now: Instant) -> (Shell, Receiver<ControlToBrain>, Join, Vec<WatchAsk>) {
    let (mut shell, stage, heard, join, exclude) = covering(now);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.front_window = Some(|| FRONT.get());
    drawing_excluded(&mut shell, &stage, exclude, now);
    let asks = watch_asks(&mut shell);
    (shell, heard, join, asks)
}

/// [`front_starting`], then the release gone with window 7 read in front.
fn front_released(now: Instant) -> (Shell, Receiver<ControlToBrain>) {
    FRONT.set(Some(7));
    let (mut shell, heard, join, asks) = front_starting(now);
    let [WatchAsk::Start { lease, .. }] = &asks[..] else {
        panic!("one start: {asks:?}");
    };
    let lease = *lease;
    receipt(&mut shell, join, now);
    watch_started(&mut shell, lease, now);
    assert_eq!(counts(&told(&heard)), (1, 1), "the release went");
    (shell, heard)
}

/// Another window in front since the release, or none that can be read, skips the hold's first
/// mark: it is read again before the step that would show it, and as the run is named, when a
/// step that came first is judged. The same window changes nothing. Mutations: don't read again
/// at the step; don't read again at the name, or only after the waiting step was judged; take an
/// unreadable window for the same one.
#[test]
fn another_window_in_front_before_the_first_mark_skips_it() {
    let hold = Some(RunOrigin::Hold { gesture: G1 });
    for at_mark in [Some(7), Some(8), None] {
        let same = at_mark == Some(7);
        let now = Instant::now();
        let (mut shell, heard) = front_released(now);
        run_state(&mut shell, 2, hold);
        FRONT.set(at_mark);
        mark(&mut shell, 10, 2, PRIMARY);
        let shown = presenter(&shell).marks_shown();
        assert_eq!(shown, same.then_some(RunId(2)), "{at_mark:?}");
        let skips = presenter(&shell).marks_skipped();
        assert_eq!(skips, (!same).then_some(RunId(2)), "{at_mark:?}");
        let told = if same { vec![] } else { vec![SceneId(10)] };
        assert_eq!(skipped(&heard), told, "{at_mark:?}");

        // A step that came before its run's name waits for it, and is judged as it is named.
        let (mut shell, heard) = front_released(now);
        shell.drive(|driver| driver.described(1, &Bounded::default()));
        mark(&mut shell, 10, 2, PRIMARY);
        FRONT.set(at_mark);
        run_state(&mut shell, 2, hold);
        let shown = presenter(&shell).marks_shown();
        assert_eq!(shown, same.then_some(RunId(2)), "named: {at_mark:?}");
        assert_eq!(skipped(&heard), told, "named: {at_mark:?}");
    }
    FRONT.set(Some(7));
}

/// A release that can't read the window in front can't see it stay: its watch counts as changed
/// before the release is written, so no picture goes. Mutation: keep no window as a window.
#[test]
fn a_front_window_that_cannot_be_read_sends_no_picture() {
    FRONT.set(None);
    let now = Instant::now();
    let (mut shell, heard, join, asks) = front_starting(now);
    assert!(
        matches!(asks[..], [WatchAsk::Start { .. }, WatchAsk::Stop]),
        "the sources are stopped again: {asks:?}"
    );
    assert!(!presenter(&shell).screen_unchanged());
    receipt(&mut shell, join, now);
    shell.exclusion_turn(now);
    assert!(given_back(&shell));
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
    FRONT.set(Some(7));
}

/// A `TurnedOff` reply that isn't this pair's ordered answer never clears the shown marks: only
/// an accepted answer speaks for the screen. Mutation: clear the marks on any `TurnedOff` reply.
#[test]
fn an_unaccepted_turned_off_reply_keeps_the_shown_marks() {
    let now = Instant::now();
    let (mut shell, _heard, _) = marks_shown(now);
    batch(
        &mut shell,
        [LinkEvent::ScreenOfferAnswered {
            generation: 1,
            state: ScreenHolds::Off(ScreenOff::TurnedOff),
        }],
    );
    assert_eq!(
        presenter(&shell).marks_shown(),
        Some(RunId(2)),
        "an unsolicited reply is not the answer"
    );
}

/// A mark is shown only on the display its picture was taken of, as the host's primary reads:
/// one of the display beside it is skipped, once. Mutation: the display read with a doubled DPI.
#[test]
fn a_mark_of_another_display_is_skipped_once() {
    for (display, shown, told) in [
        (PRIMARY, Some(RunId(2)), vec![]),
        (BESIDE, None, vec![SceneId(10)]),
    ] {
        let now = Instant::now();
        let (mut shell, heard, _, _) = marks_released(now);
        run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
        mark(&mut shell, 10, 2, display);
        assert_eq!(presenter(&shell).marks_shown(), shown);
        assert_eq!(skipped(&heard), told);
    }
}

/// Only the watched hold's drop ends the watch: another hold's changes nothing, and the watched
/// one's stops the sources, so its run's mark is then not shown. Mutation: ignore `MarksDropped`.
#[test]
fn only_the_watched_hold_s_drop_ends_the_watch() {
    let now = Instant::now();
    let (mut shell, _heard, _, _) = marks_released(now);
    shell.apply_hold(
        [kumochi_shell_core::voice::owner::Step::MarksDropped(
            GestureId(7),
        )],
        now,
    );
    assert_eq!(
        watch_asks(&mut shell).len(),
        0,
        "another hold's drop stops nothing"
    );
    shell.apply_hold(
        [kumochi_shell_core::voice::owner::Step::MarksDropped(G1)],
        now,
    );
    assert!(matches!(watch_asks(&mut shell)[..], [WatchAsk::Stop]));
    run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
    mark(&mut shell, 10, 2, PRIMARY);
    assert_eq!(presenter(&shell).marks_shown(), None);
}

/// The next hold's recognition clears the marks that are up. Mutation: drop `MarksChanged`.
#[test]
fn the_next_hold_s_recognition_clears_shown_marks() {
    let now = Instant::now();
    let (mut shell, _heard, _) = marks_shown(now);
    shell.apply_hold([kumochi_shell_core::voice::owner::Step::MarksChanged], now);
    assert_eq!(presenter(&shell).marks_shown(), None);
}

/// A wake left from the release before, whose bit is set, changes nothing for the next one.
/// Mutation: the presenter keeps one bit across releases.
#[test]
fn a_stale_wake_from_the_previous_release_changes_nothing() {
    let now = Instant::now();
    let (mut shell, _heard, old) = marks_shown(now);
    let held = TalkHeld::default();
    shell.drive(|driver| {
        driver.marks_released(
            Some(RunOrigin::Hold {
                gesture: GestureId(2),
            }),
            LeaseGeneration(9),
            RunId(2),
            held,
            now,
        );
    });
    old.set();
    shell.native(NativeEvent::ScreenWoke, now);
    assert!(presenter(&shell).screen_unchanged());
}

/// The watch ended: the screen no longer reads unchanged, and its sources stopped once.
fn ended(shell: &mut Shell) {
    assert!(!presenter(shell).screen_unchanged());
    assert!(
        matches!(watch_asks(shell)[..], [WatchAsk::Stop]),
        "one stop"
    );
}

/// A listening hold whose release wasn't sent, whose capture failed or whose answer went without
/// the screen's picture ends its watch; one with the picture keeps it. Mutation per road: the
/// failure leaves the presenter's watch as it is.
#[test]
fn a_failure_after_the_watch_listened_ends_it() {
    let now = Instant::now();
    let (mut shell, _heard, lease, _) = marks_released(now);
    shell.apply_hold(
        [kumochi_shell_core::voice::owner::Step::ReleaseFailed(
            G1, lease,
        )],
        now,
    );
    shell.exclusion_turn(now);
    ended(&mut shell);
    let failed = LinkEvent::CaptureFailed {
        generation: 1,
        capture_for: CaptureFor::Gesture(G1),
        reason: CaptureFailure::Unavailable,
    };
    let without = LinkEvent::HoldScreen {
        generation: 1,
        gesture: G1,
        outcome: HeldScreen::Attached,
    };
    let lapsed = LinkEvent::HoldScreen {
        generation: 1,
        gesture: G1,
        outcome: HeldScreen::NotIncluded(ScreenClass::Changed),
    };
    for event in [failed, without, lapsed] {
        let (mut shell, _heard, _, _) = marks_released(now);
        shell.apply(event);
        shell.exclusion_turn(now);
        ended(&mut shell);
    }
    let (mut shell, _heard, _, _) = marks_released(now);
    shell.apply(LinkEvent::HoldScreen {
        generation: 1,
        gesture: G1,
        outcome: HeldScreen::Screen,
    });
    assert!(presenter(&shell).screen_unchanged());
    assert_eq!(watch_asks(&mut shell).len(), 0, "the watch keeps listening");
}

/// An older hold's release that failed to go ends neither the watch nor the lease of the hold after
/// it. Mutations: drop the watch whichever hold failed; revoke whichever lease is held.
#[test]
fn an_older_hold_s_failed_release_leaves_the_next_hold_s_watch() {
    let now = Instant::now();
    let (mut shell, _heard, lease, _) = marks_released(now);
    let stand = shell.capture.stand();
    shell.apply_hold(
        [kumochi_shell_core::voice::owner::Step::ReleaseFailed(
            GestureId(7),
            LeaseGeneration(lease.0 - 1),
        )],
        now,
    );
    shell.exclusion_turn(now);
    assert!(presenter(&shell).screen_unchanged(), "still watching");
    assert_eq!(watch_asks(&mut shell).len(), 0, "its sources keep running");
    assert_eq!(shell.capture.stand(), stand, "its lease stands");
}

/// A state of the hold's named run that a stop fenced off ends the watch. Mutation: ignore the
/// state's visibility.
#[test]
fn a_fenced_state_of_the_hold_s_run_ends_the_watch() {
    let now = Instant::now();
    let (mut shell, _heard, _, _) = marks_released(now);
    run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
    assert_eq!(
        watch_asks(&mut shell).len(),
        0,
        "the named run keeps the watch"
    );
    let stop = shell.chat.runs_mut().fence_run(RunId(2));
    assert!(matches!(
        stop,
        Some(ControlToBrain::Stop { run: RunId(2), .. })
    ));
    run_state(&mut shell, 2, None);
    ended(&mut shell);
}

/// A change the sources saw between their start and its answer refuses the release, though
/// nothing read the presenter's bit yet. Mutation: `screen_unchanged` reads only `listening()`.
#[test]
fn a_change_before_the_start_s_answer_refuses_the_release() {
    let now = Instant::now();
    let (mut shell, heard, join, asks) = marks_starting(now);
    let [WatchAsk::Start { lease, changed, .. }] = &asks[..] else {
        panic!("one start: {asks:?}");
    };
    changed.set();
    assert_eq!(
        refusal(|| {
            receipt(&mut shell, join, now);
            watch_started(&mut shell, *lease, now);
        }),
        "ScreenWatchChanged"
    );
    assert!(given_back(&shell));
    assert_eq!(counts(&told(&heard)).0, 0, "no screen release");
}

/// The release rechecks its display after covering, even without a new placement event.
#[test]
fn a_release_reads_the_primary_display_again() {
    let now = Instant::now();
    let (mut shell, stage, heard, join, exclude) = covering(now);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.primary = || {
        let display = PhysicalRect {
            origin: [2560, 0],
            size: [1920, 1080],
        };
        Some((display, 1.0))
    };
    drawing_excluded(&mut shell, &stage, exclude, now);
    assert!(
        start(&mut shell).is_none(),
        "a different display cannot start the watch"
    );
    receipt(&mut shell, join, now);
    assert_eq!(counts(&told(&heard)), (0, 1), "voice only");
    assert!(given_back(&shell));
}

#[test]
fn a_stable_secondary_display_releases_without_the_primary_trail() {
    for pending in [false, true] {
        let now = Instant::now();
        let point = PhysicalPoint([-320, 180]);
        let second = PhysicalRect {
            origin: [-1920, 0],
            size: [1920, 1080],
        };
        let (mut shell, stage, heard) = screen_ready(now);
        let (join, _) = screen_hold(&mut shell, &stage, now);
        let Scenes::Drawn(drawings) = &mut shell.scenes else {
            unreachable!("the shell draws");
        };
        drawings.display_at = |_| {
            Some((
                PhysicalRect {
                    origin: [-1920, 0],
                    size: [1920, 1080],
                },
                1.25,
            ))
        };
        drawings.cursor = Box::new(move || Some((ACROSS, now)));
        shell.stage_at(stage.tick_at(now, None), now);
        let accepted = pending.then(|| {
            shell.drawn();
            stage.hold_answer(0, None).expect("a moving primary frame")
        });
        told(&heard);
        let now = now + Duration::from_nanos(1);
        release(&mut shell, point, now);
        if let Some(accepted) = accepted {
            assert!(exclusions(&mut shell).is_empty(), "wait for the mask");
            assert!(start(&mut shell).is_none(), "no watch while waiting");
            shell.stage_at(accepted, now);
        }
        let Scenes::Drawn(drawings) = &shell.scenes else {
            unreachable!("the shell draws");
        };
        assert!(
            drawings.hold_line().is_none(),
            "the primary trail ends when the secondary release can proceed"
        );
        let excludes = snapshots(&mut shell, now);
        land(&mut shell, excludes, now);
        let exclude = drawing_exclude(&stage);
        drawing_excluded(&mut shell, &stage, exclude, now);
        let lease = start(&mut shell).expect("watch starts on a known secondary");
        receipt(&mut shell, join, now);
        watch_started(&mut shell, lease, now);
        let sent = told(&heard);
        let [
            ControlToBrain::ScreenReleaseVisible { ink, pointer, .. },
            ControlToBrain::KeyUp { .. },
        ] = &sent[..]
        else {
            panic!("one screen release, then one key-up: {sent:?}");
        };
        assert_eq!(
            (*pointer, ink.display.0, ink.path.points()),
            (ReleasePointer(point), second, &[][..])
        );
    }
}

/// The release names the display its keys saw the pointer on, whether it goes at once or waits
/// for its frozen line. Mutations: drop the display as the release waits; name none.
#[test]
fn a_hold_s_release_names_the_display_its_keys_saw_the_pointer_on() {
    for pending in [false, true] {
        let now = Instant::now();
        let down = now.checked_sub(Duration::from_millis(1250)).unwrap();
        let (mut shell, stage, heard) = screen_ready(down);
        let (join, _) = screen_hold(&mut shell, &stage, down);
        if pending {
            let Scenes::Drawn(drawings) = &mut shell.scenes else {
                unreachable!("the shell draws");
            };
            drawings.cursor = Box::new(move || Some((ACROSS, down)));
            shell.stage(stage.tick_at(down, Some(Duration::from_millis(8))));
            shell.drawn();
        }
        told(&heard);
        shell.link.microphone_gate().release(G1);
        let mut up = end(ACROSS, now);
        if let HoldKey::End { display, .. } = &mut up {
            *display = NAMED;
        }
        key(&mut shell, up, now);
        assert_eq!(shell.picture_due().is_some(), pending);
        if pending {
            shell.stage_at(stage.hold_answer(1251, None).expect("moving frame"), now);
            shell.drawn();
            let frozen = stage.hold_answer(1250, Some(now)).expect("frozen frame");
            shell.stage_at(frozen, now + Duration::from_nanos(1));
        }
        let excludes = snapshots(&mut shell, now);
        land(&mut shell, excludes, now);
        let exclude = drawing_exclude(&stage);
        drawing_excluded(&mut shell, &stage, exclude, now);
        let lease = start(&mut shell).expect("the watch starts");
        receipt(&mut shell, join, now);
        watch_started(&mut shell, lease, now);
        let sent = told(&heard);
        let [
            ControlToBrain::ScreenReleaseVisible {
                pointer, display, ..
            },
            ControlToBrain::KeyUp { .. },
        ] = &sent[..]
        else {
            panic!("one screen release, then one key-up: {sent:?}");
        };
        assert_eq!(
            (*pointer, *display),
            (ReleasePointer(ACROSS), NAMED),
            "pending: {pending}"
        );
    }
}

/// A hold that lists its monitors as it starts, its pictured release ready to be covered as soon
/// as it has them.
struct Listing {
    shell: Shell,
    stage: fixture::Stage,
    heard: Receiver<ControlToBrain>,
    join: Join,
}

/// How a release's words went: alone, or with a picture of the display named.
#[derive(Debug, PartialEq, Eq)]
enum Went {
    Alone,
    Pictured(Option<DisplayId>),
}

fn listing(now: Instant) -> Listing {
    let (mut shell, stage, heard) = screen_ready(now);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.lists_monitors = true;
    let (join, _) = screen_hold(&mut shell, &stage, now);
    told(&heard);
    Listing {
        shell,
        stage,
        heard,
        join,
    }
}

impl Listing {
    fn list(&mut self, monitors: Option<Vec<Monitor>>, now: Instant) {
        self.shell.native(NativeEvent::Monitors(G1, monitors), now);
    }

    /// What went once its cover lands.
    fn sent(mut self, now: Instant) -> Went {
        let excludes = exclusions(&mut self.shell);
        if excludes.is_empty() {
            receipt(&mut self.shell, self.join, now);
            assert_eq!(counts(&told(&self.heard)), (0, 1), "the words go alone");
            return Went::Alone;
        }
        self.shell.owed.extend(
            excludes
                .into_iter()
                .map(|(ask, held)| Owed::Next(Next::Exclusion(ask, held))),
        );
        let excludes = snapshots(&mut self.shell, now);
        land(&mut self.shell, excludes, now);
        let exclude = drawing_exclude(&self.stage);
        drawing_excluded(&mut self.shell, &self.stage, exclude, now);
        let lease = start(&mut self.shell).expect("the watch starts");
        receipt(&mut self.shell, self.join, now);
        watch_started(&mut self.shell, lease, now);
        let sent = told(&self.heard);
        let [
            ControlToBrain::ScreenReleaseVisible {
                pointer, display, ..
            },
            ControlToBrain::KeyUp { .. },
        ] = &sent[..]
        else {
            panic!("one screen release, then one key-up: {sent:?}");
        };
        assert_eq!(*pointer, ReleasePointer(ACROSS));
        Went::Pictured(*display)
    }
}

/// Another monitor beside the primary one, which `name` names.
fn beside(name: Option<DisplayId>) -> Vec<Monitor> {
    let other = PhysicalRect {
        origin: [2560, 0],
        size: [1920, 1080],
    };
    vec![
        Monitor {
            bounds: other,
            name: DisplayId::new(6),
        },
        Monitor {
            bounds: PRIMARY_BOUNDS,
            name,
        },
    ]
}

/// Mutation: list the monitors as the keys come up.
#[test]
fn a_screen_hold_lists_the_monitors_once_as_it_starts() {
    for lists in [false, true] {
        let now = Instant::now();
        let (mut shell, _stage, _heard) = screen_ready(now);
        let Scenes::Drawn(drawings) = &mut shell.scenes else {
            unreachable!("the shell draws");
        };
        drawings.lists_monitors = lists;
        let _join = listening_at(&mut shell, G1, Some(ReleasePointer(ORIGIN)), now);
        let asked = (shell.owed.iter())
            .filter(|owed| matches!(owed, Owed::Next(Next::Monitors(G1))))
            .count();
        assert_eq!(asked, usize::from(lists));
    }
}

/// A release names the monitor under its pointer, waiting for the list if the keys come up first.
/// Mutations: go on without the list; name the first one listed.
#[test]
fn a_release_waits_for_its_monitors_and_names_the_one_under_its_pointer() {
    for late in [false, true] {
        let now = Instant::now();
        let mut hold = listing(now);
        if !late {
            hold.list(Some(beside(NAMED)), now);
        }
        release(&mut hold.shell, ACROSS, now);
        if late {
            assert_eq!(exclusions(&mut hold.shell), [], "nothing is covered yet");
            assert_eq!(counts(&told(&hold.heard)), (0, 0), "nor sent");
            hold.list(Some(beside(NAMED)), now);
        }
        assert_eq!(hold.shell.picture_due(), None);
        assert_eq!(hold.sent(now), Went::Pictured(NAMED), "late: {late}");
    }
}

/// The hold's own line, frozen as the keys came up, still goes with a release that waited.
/// Mutation: drop the picture as the release waits.
#[test]
fn a_frozen_line_goes_with_a_release_that_waited_for_its_monitors() {
    let now = Instant::now();
    let down = now.checked_sub(Duration::from_millis(1250)).unwrap();
    let mut hold = listing(down);
    let Scenes::Drawn(drawings) = &mut hold.shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.cursor = Box::new(move || Some((ACROSS, down)));
    let tick = hold.stage.tick_at(down, Some(Duration::from_millis(8)));
    hold.shell.stage(tick);
    hold.shell.drawn();
    release(&mut hold.shell, ACROSS, now);
    let moving = hold.stage.hold_answer(1251, None).expect("moving frame");
    hold.shell.stage_at(moving, now);
    hold.shell.drawn();
    let frozen = (hold.stage)
        .hold_answer(1250, Some(now))
        .expect("frozen frame");
    hold.shell.stage_at(frozen, now + Duration::from_nanos(1));
    assert_eq!(exclusions(&mut hold.shell), [], "it waits for its monitors");
    let later = now + Duration::from_millis(100);
    hold.list(Some(beside(NAMED)), later);
    assert_eq!(hold.sent(later), Went::Pictured(NAMED));
}

/// Monitors or a name that can't be read, or a list that doesn't come, leave the release without a
/// name, and the shell still asks: the screen worker refuses it and says why. Mutations: refuse a release with no list, or with no name;
/// wait with no end.
#[test]
fn a_release_whose_monitors_cannot_be_read_still_sends_its_picture() {
    let now = Instant::now();
    for monitors in [None, Some(beside(None))] {
        for late in [false, true] {
            let mut hold = listing(now);
            if !late {
                hold.list(monitors.clone(), now);
            }
            release(&mut hold.shell, ACROSS, now);
            if late {
                hold.list(monitors.clone(), now);
            }
            assert_eq!(
                hold.sent(now),
                Went::Pictured(None),
                "{monitors:?}, late: {late}"
            );
        }
    }
    let mut hold = listing(now);
    release(&mut hold.shell, ACROSS, now);
    let due = now + Duration::from_millis(250);
    assert_eq!(hold.shell.picture_due(), Some(due));
    hold.shell
        .due(due.checked_sub(Duration::from_nanos(1)).unwrap());
    assert_eq!(exclusions(&mut hold.shell), [], "it waits to the end");
    hold.shell.due(due);
    assert_eq!(hold.shell.picture_due(), None);
    hold.list(Some(beside(NAMED)), due);
    assert_eq!(
        hold.sent(due),
        Went::Pictured(None),
        "a list after the wait is too late"
    );
}

/// Once the layout changes, the pointer and the list may be of two layouts, so the words go alone:
/// whether it changed before the keys came up or while the release waited, and before the pump
/// heard of the change. So does a pointer on no listed monitor. Mutations: ignore the change; take
/// the marker as the keys come up; name none for a point on no monitor.
#[test]
fn a_layout_that_changes_during_the_hold_leaves_its_picture_out() {
    #[derive(Clone, Copy, Debug)]
    enum When {
        Held,
        Replaced,
        Waiting,
        Elsewhere,
    }
    for when in [When::Held, When::Replaced, When::Waiting, When::Elsewhere] {
        let now = Instant::now();
        let mut hold = listing(now);
        let layout = hold.shell.display.clone().expect("a display");
        if !matches!(when, When::Waiting) {
            let mut monitors = beside(NAMED);
            if matches!(when, When::Elsewhere) {
                monitors.pop();
            }
            hold.list(Some(monitors), now);
        }
        match when {
            When::Held => {
                layout.set();
            }
            When::Replaced => {
                layout.set();
                hold.shell.display = Some(Changed::default());
            }
            When::Waiting | When::Elsewhere => {}
        }
        release(&mut hold.shell, ACROSS, now);
        if matches!(when, When::Waiting) {
            layout.set();
            hold.shell.display = Some(Changed::default());
            hold.list(Some(beside(NAMED)), now);
        }
        assert_eq!(hold.sent(now), Went::Alone, "{when:?}");
    }
}

/// A hold that ends while its release waits for its monitors sends nothing more. Mutation: go on
/// with an ended hold.
#[test]
fn a_hold_cancelled_while_its_release_waits_for_its_monitors_covers_nothing() {
    let now = Instant::now();
    let mut hold = listing(now);
    release(&mut hold.shell, ACROSS, now);
    hold.shell.hold_cancel();
    hold.list(Some(beside(NAMED)), now);
    assert_eq!(hold.shell.picture_due(), None);
    assert_eq!(exclusions(&mut hold.shell), []);
    assert_eq!(counts(&told(&hold.heard)).0, 0);
}

#[test]
fn a_refused_primary_stroke_cannot_release_on_a_stable_secondary_display() {
    for (key_first, cut) in [(false, false), (true, false), (false, true)] {
        let now = Instant::now();
        let point = PhysicalPoint([-320, 180]);
        let (mut shell, stage, heard) = screen_ready(now);
        let (join, _) = screen_hold(&mut shell, &stage, now);
        let Scenes::Drawn(drawings) = &mut shell.scenes else {
            unreachable!("the shell draws");
        };
        drawings.display_at = |_| {
            Some((
                PhysicalRect {
                    origin: [-1920, 0],
                    size: [1920, 1080],
                },
                1.25,
            ))
        };
        drawings.cursor = Box::new(move || Some((ACROSS, now)));
        shell.stage_at(stage.tick_at(now, None), now);
        shell.drawn();
        let refused = stage.hold_refused().expect("the primary was refused");
        told(&heard);
        let now = now + Duration::from_nanos(1);
        if cut {
            shell.drive(|driver| kumochi_shell_core::presenter::owner::Port::cut(driver));
            shell.drawn();
        }
        if key_first {
            release(&mut shell, point, now);
            assert!(
                exclusions(&mut shell).is_empty(),
                "unanswered primary ink cannot cover a secondary display"
            );
            assert!(start(&mut shell).is_none(), "no watch before refusal");
        }
        shell.stage_at(refused, now);
        if !key_first {
            release(&mut shell, point, now);
        }
        receipt(&mut shell, join, now);

        assert!(exclusions(&mut shell).is_empty(), "no cover was requested");
        assert!(start(&mut shell).is_none(), "no capture watch started");
        assert_eq!(counts(&told(&heard)), (0, 1), "voice only");
    }
}

#[test]
fn a_fenced_primary_success_cannot_admit_a_pending_secondary_release() {
    let now = Instant::now();
    let (mut shell, stage, heard) = screen_ready(now);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.display_at = |_| {
        Some((
            PhysicalRect {
                origin: [-1920, 0],
                size: [1920, 1080],
            },
            1.25,
        ))
    };
    drawings.cursor = Box::new(move || Some((ACROSS, now)));
    shell.stage_at(stage.tick_at(now, None), now);
    shell.drawn();
    let accepted = stage.hold_answer(0, None).expect("a moving primary frame");
    told(&heard);

    let up = now + Duration::from_nanos(1);
    release(&mut shell, PhysicalPoint([-320, 180]), up);
    assert_eq!(shell.picture_due(), Some(up + Duration::from_millis(34)));
    shell.drive(|driver| kumochi_shell_core::presenter::owner::Port::cut(driver));
    shell.drawn();
    receipt(&mut shell, join, up);
    assert_eq!(counts(&told(&heard)), (0, 0), "still waiting for the mask");

    shell.stage_at(accepted, up);
    assert_eq!(shell.picture_due(), None);
    assert!(exclusions(&mut shell).is_empty(), "no cover without proof");
    assert!(start(&mut shell).is_none(), "no capture watch started");
    assert_eq!(counts(&told(&heard)), (0, 1), "voice only");
}

#[test]
fn a_secondary_release_does_not_wait_past_the_primary_mask_deadline() {
    let now = Instant::now();
    let point = PhysicalPoint([-320, 180]);
    let (mut shell, stage, heard) = screen_ready(now);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.display_at = |_| {
        Some((
            PhysicalRect {
                origin: [-1920, 0],
                size: [1920, 1080],
            },
            1.25,
        ))
    };
    drawings.cursor = Box::new(move || Some((ACROSS, now)));
    let interval = Duration::from_millis(8);
    shell.stage_at(stage.tick_at(now, Some(interval)), now);
    shell.drawn();
    let accepted = stage.hold_answer(0, None).expect("a moving primary frame");
    told(&heard);
    let released_at = now + Duration::from_nanos(1);
    release(&mut shell, point, released_at);
    let deadline = released_at + 2 * interval;
    assert_eq!(shell.picture_due(), Some(deadline));
    assert!(!shell.fine_drawing_wait(deadline), "no frozen primary ink");
    assert!(exclusions(&mut shell).is_empty(), "no cover while waiting");
    receipt(&mut shell, join, released_at);
    assert_eq!(counts(&told(&heard)), (0, 0), "no early release");

    shell.due(deadline);
    assert_eq!(shell.picture_due(), None);
    assert_eq!(counts(&told(&heard)), (0, 1), "voice only at the cutoff");
    shell.stage_at(accepted, deadline);
    assert!(
        exclusions(&mut shell).is_empty(),
        "late receipt cannot cover"
    );
    assert!(
        start(&mut shell).is_none(),
        "late receipt cannot start a watch"
    );
    assert_eq!(counts(&told(&heard)), (0, 0), "settled once");
}

#[test]
fn a_display_or_scale_change_after_cover_refuses_the_release() {
    for scale_only in [false, true] {
        let now = Instant::now();
        let (mut shell, heard, join, lease) = starting(now);
        let Scenes::Drawn(drawings) = &mut shell.scenes else {
            unreachable!("the shell draws");
        };
        drawings.primary = if scale_only {
            || {
                Some((
                    PhysicalRect {
                        origin: [0, 0],
                        size: [2560, 1440],
                    },
                    1.25,
                ))
            }
        } else {
            || {
                Some((
                    PhysicalRect {
                        origin: [0, 0],
                        size: [2400, 1440],
                    },
                    1.0,
                ))
            }
        };
        receipt(&mut shell, join, now);
        watch_started(&mut shell, lease, now);
        assert_eq!(counts(&told(&heard)), (0, 1), "voice only after a change");
        assert!(given_back(&shell));
    }
}

#[test]
fn replacing_the_display_notification_before_key_up_refuses_even_at_the_same_bounds() {
    let now = Instant::now();
    let (mut shell, stage, heard) = screen_ready(now);
    let (join, _) = screen_hold(&mut shell, &stage, now);
    told(&heard);
    shell.native(NativeEvent::Display(Changed::default()), now);
    release(&mut shell, ACROSS, now);
    receipt(&mut shell, join, now);
    assert_eq!(counts(&told(&heard)), (0, 1), "voice only");
    assert!(given_back(&shell));
}

/// A press of Esc takes the marks first, whatever else it goes to. Mutation: Esc without
/// `marks_changed`.
#[test]
fn a_press_of_esc_takes_the_marks() {
    let now = Instant::now();
    let (mut shell, _heard, _) = marks_shown(now);
    assert!(!shell.escape(Panel::Closed, now));
    assert_eq!(presenter(&shell).marks_shown(), None);
}

/// The Esc that ends a pull takes the marks once, with no view mounted; a stale one takes none.
/// Mutations: tell a pull's Esc as a plain one; let a stale stamp through.
#[test]
fn the_esc_that_ends_a_pull_takes_the_marks_and_a_stale_one_does_not() {
    use pointer::PullInput::Escaped;

    let now = Instant::now();
    let (mut shell, _heard, _) = marks_shown(now);
    // The answer's capture is over, and its windows are back.
    shell.capture = Capture::default();
    shell.pulls = pull::KumoPull::enabled();
    let g = DockGeometry::new(
        Position::TopCenter,
        [0, 0, 800, 600],
        1.0,
        Some(Visibility::Open),
    );
    shell.pulls.placed(g, now);
    let press = Arc::new(7);
    shell.native(
        NativeEvent::GrabKumo(Arc::downgrade(&press), pull::Origin::Dock, [400, 60]),
        now,
    );
    shell.native(NativeEvent::Pull(6, Escaped), now);
    assert_eq!(presenter(&shell).marks_shown(), Some(RunId(2)));
    shell.native(NativeEvent::Pull(7, Escaped), now);
    assert_eq!(presenter(&shell).marks_shown(), None);
}

/// The drawing's armed deadline.
fn watchdog(shell: &Shell) -> Option<Instant> {
    let Scenes::Drawn(drawings) = &shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.watchdog().map(|watchdog| watchdog.deadline)
}

/// An answer's marks stay until 60 seconds after its run ended and go at that deadline, through
/// the drawing's timer. Mutations: the limit read with `>`; the run's end arms no watchdog.
#[test]
fn an_ended_run_s_marks_go_sixty_seconds_later_not_a_tick_before() {
    let now = Instant::now();
    let (mut shell, _heard, _) = marks_shown(now);
    shell.drive(|driver| driver.marks_ended(RunId(2), now));
    let limit = now + Duration::from_secs(60);
    assert_eq!(watchdog(&shell), Some(limit));
    shell.due(now + Duration::from_millis(59_999));
    assert_eq!(presenter(&shell).marks_shown(), Some(RunId(2)));
    shell.due(limit);
    assert_eq!(presenter(&shell).marks_shown(), None);
}

/// The pump tells the watch of a run's end once its terminal state and `RunEnd` are both in.
/// Mutation: the pump never takes the ended run.
#[test]
fn a_run_s_terminal_state_and_end_arm_its_marks_limit() {
    let now = Instant::now();
    let (mut shell, _heard, _) = marks_shown(now);
    let before = Instant::now();
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(2),
        thread: ThreadId(1),
        phase: Phase::Done,
        error: None,
        origin: None,
    });
    assert_eq!(
        watchdog(&shell),
        None,
        "the run hasn't ended on the data pipe"
    );
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::RunEnd { run: RunId(2) },
        bytes: 0,
    });
    let after = Instant::now();
    let armed = watchdog(&shell).expect("the limit is armed");
    let kept = Duration::from_secs(60);
    assert!(
        before + kept <= armed && armed <= after + kept,
        "60 s from the end"
    );
}

/// A new hold released 59 seconds after the last answer ended cancels that answer's limit: the
/// watchdog waits for the new release's 30 seconds instead. Mutation: a release keeps a shown
/// watch.
#[test]
fn a_new_release_cancels_the_last_answer_s_limit() {
    let now = Instant::now();
    let (mut shell, _heard, _) = marks_shown(now);
    shell.drive(|driver| driver.marks_ended(RunId(2), now));
    let held = TalkHeld::default();
    let released = now + Duration::from_secs(59);
    shell.drive(|driver| {
        driver.marks_released(
            Some(RunOrigin::Hold {
                gesture: GestureId(2),
            }),
            LeaseGeneration(9),
            RunId(2),
            held,
            released,
        );
    });
    assert_eq!(watchdog(&shell), Some(now + Duration::from_secs(89)));
    assert_eq!(presenter(&shell).marks_shown(), None);
}

/// The brain saying screen holds are off clears the marks, and a later scene of the same answer
/// is skipped; a model that can't see leaves them up. Mutations: the pump ignores the setting
/// going off; it clears on any `Off`.
#[test]
fn screen_holds_turned_off_clear_the_marks_and_skip_later_ones() {
    let now = Instant::now();
    let (mut shell, heard, _) = marks_shown(now);
    shell.apply(LinkEvent::ScreenHolds {
        generation: 1,
        state: ScreenHolds::Off(ScreenOff::ModelCantSee),
    });
    assert_eq!(presenter(&shell).marks_shown(), Some(RunId(2)));
    shell.apply(LinkEvent::ScreenHolds {
        generation: 1,
        state: ScreenHolds::Off(ScreenOff::TurnedOff),
    });
    assert_eq!(presenter(&shell).marks_shown(), None);
    mark(&mut shell, 11, 2, PRIMARY);
    assert_eq!(skipped(&heard), [SceneId(11)]);
}

/// The switch going off clears the marks when typed messages keep the offer too; a later typed-only
/// offer isn't the switch going off, so it leaves marks up. Mutations: clear only on `Off`; clear
/// on every typed-only state.
#[test]
fn only_the_switch_going_off_clears_the_marks_under_a_typed_only_offer() {
    let typed_only = || {
        let ScreenHolds::On {
            model,
            connection,
            slug,
            revision,
        } = on()
        else {
            unreachable!();
        };
        LinkEvent::ScreenHolds {
            generation: 1,
            state: ScreenHolds::TypedOnly {
                model,
                connection,
                slug,
                revision,
            },
        }
    };
    let now = Instant::now();
    let (mut shell, _heard, _) = marks_shown(now);
    shell.apply(typed_only());
    assert_eq!(presenter(&shell).marks_shown(), None);
    let (mut shell, _heard, _) = marks_shown(now);
    shell
        .chat
        .runs_mut()
        .set_screen_holds(ScreenHolds::Off(ScreenOff::TurnedOff));
    shell.apply(typed_only());
    assert_eq!(presenter(&shell).marks_shown(), Some(RunId(2)));
}

/// The answer of run 2, still answering, whose marks were skipped because the screen changed.
fn answer_skipped(now: Instant) -> Shell {
    let (mut shell, heard, _, bit) = marks_released(now);
    bit.set();
    shell.native(NativeEvent::ScreenWoke, now);
    run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::AssistantText {
            run: RunId(2),
            delta: "Here.".into(),
        },
        bytes: 0,
    });
    mark(&mut shell, 10, 2, PRIMARY);
    assert_eq!(skipped(&heard), [SceneId(10)]);
    shell
}

fn run_ended(shell: &mut Shell, phase: Phase) {
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(2),
        thread: ThreadId(1),
        phase,
        error: None,
        origin: None,
    });
    shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::RunEnd { run: RunId(2) },
        bytes: 0,
    });
}

/// The peek's last posted second line, its action and whether it reads as a failure.
fn peek_second(
    shell: &mut Shell,
) -> Option<(
    String,
    Option<kumochi_shell_core::presence::geometry::peek::Action>,
    bool,
)> {
    (shell.owed.drain(..))
        .filter_map(|owed| match owed {
            Owed::Next(Next::PeekCopy(copy)) => Some((copy.second, copy.action, copy.destructive)),
            _ => None,
        })
        .next_back()
}

/// Plain Esc held, so the peek offers no Stop or Clear of its own.
fn esc_held(shell: &mut Shell) {
    shell.plain_escape.refused = false;
    shell.plain_escape.failed = false;
}

const SKIPPED: &str = "Marks skipped: your screen may have changed";

/// The answer on screen whose marks were skipped says so on the peek's second line. Mutation:
/// the peek never reads the skip.
#[test]
fn a_skipped_answer_says_so_on_the_peek() {
    let mut shell = answer_skipped(Instant::now());
    esc_held(&mut shell);
    run_ended(&mut shell, Phase::Done);
    assert_eq!(peek_second(&mut shell), Some((SKIPPED.into(), None, false)));
}

/// Talk keys down while a task runs on another thread warn that it is running, not that the
/// answer on screen lost its marks. Mutation: `marks` drops its task-running guard.
#[test]
fn a_hold_s_task_running_warning_outranks_the_skipped_line() {
    let now = Instant::now();
    let mut shell = answer_skipped(now);
    esc_held(&mut shell);
    run_ended(&mut shell, Phase::Done);
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(7),
        thread: ThreadId(2),
        phase: Phase::Thinking,
        error: None,
        origin: None,
    });
    assert_eq!(peek_second(&mut shell), Some((SKIPPED.into(), None, false)));
    let stamp = shell.keys.stamp;
    let recognized = KeyEffect::Recognized(GestureId(9));
    shell.native(
        NativeEvent::Keys {
            stamp,
            effect: recognized,
        },
        now,
    );
    assert_eq!(
        peek_second(&mut shell),
        Some(("Task still running".into(), None, false))
    );
}

/// A failed answer keeps its failure's line, not the skipped marks'. Mutation: `marks` drops its
/// failure guard.
#[test]
fn a_failure_keeps_its_line_over_the_skipped_answer_s() {
    let now = Instant::now();
    let mut shell = answer_skipped(now);
    esc_held(&mut shell);
    run_ended(&mut shell, Phase::Failed);
    assert_eq!(peek_second(&mut shell), Some((String::new(), None, true)));
}

/// Esc's control, while plain Esc isn't held, keeps the second line over the skipped answer's.
/// Mutation: the pump applies `marks` after `escape`.
#[test]
fn esc_s_control_keeps_its_line_over_the_skipped_answer_s() {
    let mut shell = answer_skipped(Instant::now());
    shell.plain_escape.refused = true;
    run_ended(&mut shell, Phase::Done);
    let Some((
        second,
        Some(kumochi_shell_core::presence::geometry::peek::Action::Escape(control, _)),
        false,
    )) = peek_second(&mut shell)
    else {
        panic!("an Esc control on the peek");
    };
    let word = match control {
        Escape::Stop => "Stop",
        Escape::Clear => "Clear",
        other => panic!("not a peek control: {other:?}"),
    };
    assert_eq!(second, word);
}

/// A display placed again after the first clears the marks, though it reads as before.
/// Mutation: a later placement isn't a change.
#[test]
fn a_later_display_placement_clears_the_marks() {
    let now = Instant::now();
    let (mut shell, _heard, _) = marks_shown(now);
    shell.native(NativeEvent::Display(Changed::default()), now);
    assert_eq!(presenter(&shell).marks_shown(), None);
}

/// A typed send's box over [`screen_ready`]: Kumo's chat open on panel opening 1, on a link that
/// records its data, with the drawing host open and the pointer at [`ACROSS`].
struct Typed {
    shell: Shell,
    stage: fixture::Stage,
    sent: Receiver<DataToBrain>,
    heard: Receiver<ControlToBrain>,
    visit: chat::Visit,
    /// The box on Kumo's slot once [`Typed::field`] mounted it, at its latest source.
    at: Option<kumochi_shell_core::custody::Source>,
}

const WORDS: &str = "what is this";

fn typed_ready(now: Instant) -> Typed {
    let (link, sent) = LinkHandle::recording();
    let (mut shell, stage, heard) = unread_on(now, link, CutView::default());
    super::super::tests::open(&mut shell);
    super::super::tests::active(&mut shell, 1);
    let visit = chat::Visit::new(chat::Host::Panel(1));
    let enter = NativeEvent::Chat(visit.clone(), chat::Input::Enter);
    assert!(shell.native(enter, now).is_none());
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    let Scenes::Drawn(drawings) = &mut shell.scenes else {
        unreachable!("the shell draws");
    };
    drawings.cursor = Box::new(move || Some((ACROSS, now)));
    pointed_by(|| Some((ReleasePointer(ACROSS), NAMED)));
    drawings.open();
    let asked: Vec<_> = (stage.controls().into_iter())
        .filter(|asked| !matches!(asked, Asked::Tick))
        .collect();
    let [Asked::Open { host, request, .. }] = asked[..] else {
        panic!("one open: {asked:?}");
    };
    shell.stage(stage.opened(host, request));
    shell.exclusion_turn(now);
    assert!(shell.current_offer().is_some(), "the screen is offered");
    shell.offer_typed_screen_for_tests(true);
    shell.owed.clear();
    while sent.try_recv().is_ok() {}
    Typed {
        shell,
        stage,
        sent,
        heard,
        visit,
        at: None,
    }
}

impl Typed {
    /// `input` posted as the box's mount posts it, then taken by the pump.
    fn ask(&mut self, input: chat::compose::Input, now: Instant) {
        let input = posted(&self.shell, input);
        self.take(input, now);
    }

    /// The pump takes `input` from its queue.
    fn take(&mut self, input: chat::compose::Input, now: Instant) {
        let next = (self.shell).native(NativeEvent::Compose(self.visit.clone(), input), now);
        assert!(next.is_none());
    }

    /// The box on the slot shown, entered and answered on first use, at its latest source.
    fn field(&mut self, now: Instant) -> kumochi_shell_core::custody::Source {
        use chat::boxed::{BoxInput, BoxTold};
        use kumochi_shell_core::custody::{Answer, EditorId, Entered, Source};

        if let Some(at) = self.at {
            return at;
        }
        let editor = EditorId(1);
        self.shell.chat_settle(now);
        let (slot, pane) = self.shell.box_slot_for_tests().expect("a box shows");
        let enter = BoxInput::Enter { editor, slot, pane };
        self.ask(chat::compose::Input::Box(enter), now);
        let told = self.told_box(now);
        let [
            chat::compose::Told::Box(BoxTold::Entered {
                entered: Entered::Took { write, .. },
                ..
            }),
        ] = told.as_slice()
        else {
            panic!("the box takes its slot: {told:?}");
        };
        let at = Source {
            editor,
            basis: write.generation,
            edits: 0,
        };
        let answer = Answer::Applied(at);
        let id = write.id;
        self.ask(
            chat::compose::Input::Box(BoxInput::Answered { id, answer }),
            now,
        );
        self.at = Some(at);
        at
    }

    /// `words` typed into the box and Enter pressed, on the picture it would show now.
    fn press(&mut self, words: &str, now: Instant) {
        let _ = self.field(now);
        self.press_on(words, self.shell.seen_for_tests(), now);
    }

    /// The same Enter, on the picture `seen` the box still showed.
    fn press_on(&mut self, words: &str, seen: Seen, now: Instant) {
        let at = self.field(now);
        let source = kumochi_shell_core::custody::Source {
            edits: at.edits + 1,
            ..at
        };
        self.at = Some(source);
        let words = words.into();
        let press = chat::boxed::BoxInput::Press {
            seen,
            source,
            words,
        };
        self.ask(chat::compose::Input::Box(press), now);
    }

    /// The screen button pressed under the offer it would be drawn for now, if any.
    fn tick(&mut self, now: Instant) {
        if let Some(check) = self.shell.screen_now_for_tests() {
            let include = chat::screen_send::ScreenInput::Include(check);
            self.ask(chat::compose::Input::Screen(include), now);
        }
    }

    fn untick(&mut self, now: Instant) {
        let remove = chat::screen_send::ScreenInput::Remove;
        self.ask(chat::compose::Input::Screen(remove), now);
    }

    /// What the settled box shows of the screen.
    fn screen(&mut self, now: Instant) -> Option<chat::screen_send::ScreenShown> {
        drop(self.told_box(now));
        self.shell.screen_shown_for_tests().0
    }

    /// The check ticked, then `words` sent.
    fn send_pictured(&mut self, words: &str, now: Instant) {
        let _ = self.field(now);
        self.tick(now);
        self.press(words, now);
    }

    /// The typed turns written so far.
    fn turns(&self) -> Vec<DataToBrain> {
        std::iter::from_fn(|| self.sent.try_recv().ok())
            .filter(|frame| matches!(frame, DataToBrain::TextSubmit { .. }))
            .collect()
    }

    /// What the box was told once the pump settles; every other owed entry stays.
    fn told_box(&mut self, now: Instant) -> Vec<chat::compose::Told> {
        self.shell.chat_settle(now);
        let (told, kept) = std::mem::take(&mut self.shell.owed)
            .into_iter()
            .partition::<Vec<_>, _>(|owed| matches!(owed, Owed::Next(Next::Compose(_))));
        self.shell.owed = kept;
        let told: Vec<_> = (told.into_iter())
            .filter_map(|owed| match owed {
                Owed::Next(Next::Compose(told)) => Some(told),
                _ => None,
            })
            .collect();
        for told in &told {
            if let chat::compose::Told::Box(chat::boxed::BoxTold::Clear { write, .. }) = told {
                self.apply(write, now);
            }
        }
        told
    }

    /// The box applies `write`, as an editor does, and stands at its fresh source.
    fn apply(&mut self, write: &kumochi_shell_core::custody::Write, now: Instant) {
        use kumochi_shell_core::custody::{Answer, Source};

        let at = Source {
            editor: write.editor,
            basis: write.generation,
            edits: 0,
        };
        let (id, answer) = (write.id, Answer::Applied(at));
        let answered = chat::boxed::BoxInput::Answered { id, answer };
        self.ask(chat::compose::Input::Box(answered), now);
        self.at = Some(at);
    }

    /// The windows' excludes land and the drawing's is answered: the cover is granted, and the
    /// lease the pump asked the watch to start under comes back.
    fn covered(&mut self, now: Instant) -> LeaseGeneration {
        let excludes = snapshots(&mut self.shell, now);
        land(&mut self.shell, excludes, now);
        let exclude = drawing_exclude(&self.stage);
        drawing_excluded(&mut self.shell, &self.stage, exclude, now);
        start(&mut self.shell).expect("the granted cover starts the watch")
    }

    fn checked(&self) -> bool {
        self.shell.chat.screen_checked_for_tests()
    }
}

/// Whether `told` is the one refusal a pictured send gives: the box keeps its words, as custody
/// writes nothing to a field that still holds them, and shows `text`.
fn refused_with(told: &[chat::compose::Told], text: Text) -> bool {
    matches!(
        told,
        [chat::compose::Told::Box(chat::boxed::BoxTold::Kept { text: said, .. })] if *said == text
    )
}

/// A pictured send is covered first: nothing is written while the windows and the drawing are
/// excluded, nor until the watch starts; then exactly one `TextSubmit { Screen }` goes, stamped
/// at the press and after the last exclude, at the pointer, and custody clears just the field it
/// was pressed at. A second Enter while it is covered sends nothing. Mutations: stamp the exclude
/// with the press's count; drop the covering guard from Enter; claim nothing at the write.
#[test]
fn a_pictured_send_goes_once_after_its_last_exclude_and_the_watch_start() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let notice = typed.shell.current_offer().expect("offered").revision;
    typed.send_pictured(WORDS, now);
    let pressed = typed.at;
    typed.press(WORDS, now);
    assert_eq!(typed.turns(), [], "nothing goes before the cover");
    let lease = typed.covered(now);
    assert_eq!(typed.turns(), [], "nothing goes before the watch starts");
    assert!(typed.told_box(now).is_empty(), "the box still waits");
    watch_started(&mut typed.shell, lease, now);
    let release = TypedRelease {
        lease,
        t_qpc: u64::try_from(BASE).expect("positive"),
        excluded_qpc: 1_004,
        pointer: ReleasePointer(ACROSS),
        display: NAMED,
        notice,
    };
    assert_eq!(
        typed.turns(),
        [DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::Screen(Box::new(release)),
            thread: Some(ThreadId(1)),
            text: WORDS.into(),
        }]
    );
    let told = typed.told_box(now);
    let [chat::compose::Told::Box(chat::boxed::BoxTold::Clear { write, sent })] = &told[..] else {
        panic!("custody clears the pressed field: {told:?}");
    };
    assert_eq!((write.if_at, sent.as_str()), (pressed, WORDS));
    assert!(!typed.checked(), "the check was used");
}

/// A linked new task's pictured message carries the app too. Mutation: write it without.
#[test]
fn a_pictured_new_task_says_the_app_it_is_linked_to() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    let app = kumochi_protocol::message::AppName::new("Notes").expect("a name");
    typed.shell.chat.link_new(app.clone());
    typed.shell.chat_settle(now);
    typed.shell.exclusion_turn(now);
    typed.send_pictured(WORDS, now);
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    let sent: Vec<_> = std::iter::from_fn(|| typed.sent.try_recv().ok())
        .filter(|frame| {
            matches!(
                frame,
                DataToBrain::TextSubmit { .. } | DataToBrain::TaskApp { .. }
            )
        })
        .collect();
    let [
        name,
        DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::Screen(_),
            thread: None,
            ..
        },
    ] = &sent[..]
    else {
        panic!("{sent:?}");
    };
    assert_eq!(*name, DataToBrain::TaskApp { turn: 1, app });
}

/// The same from the box itself: its screen button includes the screen, and its Send carries both the
/// screen and the app the box shows. Mutations: let Send say it saw no screen; write the turn without
/// the app.
#[test]
fn the_boxes_own_send_carries_the_screen_and_the_linked_app() {
    use crate::platform::attach_view::tests::Mounted;

    let now = Instant::now();
    let strings = crate::words::catalog();
    let mut typed = typed_ready(now);
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    let app = kumochi_protocol::message::AppName::new("Notes").expect("a name");
    typed.shell.chat.link_new(app.clone());
    typed.shell.chat_settle(now);
    typed.shell.exclusion_turn(now);
    let field = typed.field(now);
    let source = kumochi_shell_core::custody::Source { edits: 1, ..field };
    typed.at = Some(source);
    drop(typed.told_box(now));
    let shows = |typed: &Typed| typed.shell.composer_for_tests().expect("the box shows");
    let mut mounted = Mounted::writing(shows(&typed), WORDS, source);
    assert!(mounted.reads(&strings.linked_app("Notes")));
    for (button, chip) in [(Text::TypedScreenInclude, true), (Text::MessageSend, false)] {
        let asked = mounted.asks(&strings.get(button));
        assert_eq!(asked.len(), 1, "{asked:?}");
        for input in asked {
            typed.ask(input, now);
        }
        if chip {
            drop(typed.told_box(now));
            mounted.project(shows(&typed));
            assert!(mounted.reads(&strings.get(Text::TypedScreenChip)));
        }
    }
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    let sent: Vec<_> = std::iter::from_fn(|| typed.sent.try_recv().ok())
        .filter(|frame| {
            matches!(
                frame,
                DataToBrain::TextSubmit { .. } | DataToBrain::TaskApp { .. }
            )
        })
        .collect();
    let [
        name,
        DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::Screen(_),
            thread: None,
            text,
        },
    ] = &sent[..]
    else {
        panic!("{sent:?}");
    };
    assert_eq!(*name, DataToBrain::TaskApp { turn: 1, app });
    assert_eq!(text.as_str(), WORDS);
}

/// A link that changes while a new task's pictured message is covered. A second app takes the message
/// back, with its words and its check, and the next press sends the screen and that app. Removing the
/// link lets the message go on, with the screen alone. Mutations: leave the cover standing under a new
/// link; take the message back at a removal.
#[test]
fn a_link_changed_while_a_pictured_new_task_is_covered_keeps_its_screen() {
    let now = Instant::now();
    for second in [Some("Mail"), None] {
        let mut typed = typed_ready(now);
        assert!(typed.shell.chat.runs_mut().select_thread(None));
        let app = |name| kumochi_protocol::message::AppName::new(name).expect("a name");
        typed.shell.chat.link_new(app("Notes"));
        typed.shell.chat_settle(now);
        typed.shell.exclusion_turn(now);
        typed.send_pictured(WORDS, now);
        if let Some(name) = second {
            typed.shell.chat.link_new(app(name));
            drop(typed.told_box(now));
            assert!(typed.checked(), "the check stays");
            assert!(given_back(&typed.shell), "nothing is covered");
            typed.shell.exclusion_turn(now);
            typed.press(WORDS, now);
        } else {
            let (slot, _) = typed.shell.box_slot_for_tests().expect("a box");
            typed.ask(chat::compose::Input::Unlink(slot), now);
            assert!(typed.told_box(now).is_empty(), "the box still waits");
        }
        let lease = typed.covered(now);
        watch_started(&mut typed.shell, lease, now);
        let sent: Vec<_> = std::iter::from_fn(|| typed.sent.try_recv().ok())
            .filter_map(|frame| match frame {
                DataToBrain::TaskApp { app, .. } => Some(app.as_str().to_owned()),
                DataToBrain::TextSubmit {
                    screen: ScreenChoice::Screen(_),
                    thread: None,
                    ..
                } => Some("the screen".to_owned()),
                DataToBrain::TextSubmit { screen, .. } => Some(format!("{screen:?}")),
                _ => None,
            })
            .collect();
        let expected: Vec<_> = second.into_iter().chain(["the screen"]).collect();
        assert_eq!(sent, expected);
    }
}

/// With "Kumo can see what you see" off, holds have no offer, a message without the tick goes as
/// words alone, and a ticked one asks for its one picture. Mutations: offer the screen to holds
/// under a typed-only state; ask for the screen without the tick; gate the tick by the switch.
#[test]
fn a_switched_off_screen_goes_only_with_a_ticked_message() {
    let now = Instant::now();
    // The brain's offer and the saved choice each refuse a hold on their own.
    let switched_off = |saved: bool| {
        let mut typed = typed_ready(now);
        let [mut off, _] = defaulted(1, &luna());
        let LinkEvent::Settings { view, .. } = &mut off else {
            unreachable!("a pair's settings");
        };
        view.show_screen = !saved;
        typed.shell.apply(off);
        assert_eq!(typed.shell.current_offer().is_none(), saved);
        let ScreenHolds::On {
            model,
            connection,
            slug,
            revision,
        } = on()
        else {
            unreachable!();
        };
        typed.shell.apply(LinkEvent::ScreenHolds {
            generation: 1,
            state: ScreenHolds::TypedOnly {
                model,
                connection,
                slug,
                revision: revision.next(),
            },
        });
        typed
    };
    assert!(switched_off(false).shell.current_offer().is_none());
    let mut typed = switched_off(true);
    assert!(
        typed.shell.current_offer().is_none(),
        "a hold is voice only"
    );
    typed.press("plain words", now);
    assert!(matches!(
        &typed.turns()[..],
        [DataToBrain::TextSubmit { screen: ScreenChoice::None, text, .. }] if text == "plain words"
    ));
    let mut typed = switched_off(true);
    typed.send_pictured(WORDS, now);
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    let turns = typed.turns();
    let [
        DataToBrain::TextSubmit {
            screen: ScreenChoice::Screen(release),
            ..
        },
    ] = &turns[..]
    else {
        panic!("one pictured turn: {turns:?}");
    };
    assert_eq!(release.notice, NoticeRevision::FIRST.next());
}

/// Esc while a pictured send is covered writes nothing, even once the cover answers; the watch
/// never starts, the lease goes back and the box keeps its words and its check, quietly, whether
/// the box's Stop or the panel's Esc stops it; the slot is free, so the words go plain once the
/// check is unticked.
/// Mutations: drop the cover's cancel from the stop; drop the cover from Esc's `working`; keep
/// the permit after Esc.
#[test]
fn esc_while_a_pictured_send_is_covered_writes_nothing_and_keeps_its_words_and_check() {
    let now = Instant::now();
    for panel in [false, true] {
        let mut typed = typed_ready(now);
        typed.send_pictured(WORDS, now);
        let excludes = snapshots(&mut typed.shell, now);
        land(&mut typed.shell, excludes, now);
        let exclude = drawing_exclude(&typed.stage);
        if panel {
            assert!(!typed.shell.escape(Panel::Open, now));
        } else {
            typed.ask(typed.shell.stop_for_tests(), now);
        }
        typed.shell.exclusion_turn(now);
        drawing_excluded(&mut typed.shell, &typed.stage, exclude, now);
        assert_eq!(start(&mut typed.shell), None, "panel: {panel}");
        assert_eq!(typed.turns(), [], "panel: {panel}");
        assert!(
            given_back(&typed.shell),
            "{:?}",
            typed.shell.capture.stand()
        );
        let told = typed.told_box(now);
        assert!(told.is_empty(), "panel: {panel}: {told:?}");
        assert!(typed.checked(), "the check stays");
        typed.untick(now);
        typed.press(WORDS, now);
        let turns = typed.turns();
        assert!(
            matches!(
                &turns[..],
                [DataToBrain::TextSubmit { screen: ScreenChoice::None, text, .. }] if text == WORDS
            ),
            "panel: {panel}: the slot is free for a plain send: {turns:?}"
        );
    }
}

/// A pictured send whose target moved while it was covered is refused at the write: nothing goes
/// to the new target, the lease goes back and the marks its watch was told of go. Mutations: drop
/// the check's re-check before the write; keep the marks of a refused write.
#[test]
fn a_pictured_send_whose_target_moved_while_covered_is_refused() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    let lease = typed.covered(now);
    watch_asks(&mut typed.shell);
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    watch_started(&mut typed.shell, lease, now);
    assert_eq!(typed.turns(), []);
    assert!(refused_with(&typed.told_box(now), Text::TypedScreenFailed));
    assert!(
        given_back(&typed.shell),
        "{:?}",
        typed.shell.capture.stand()
    );
    ended(&mut typed.shell);
}

/// How a pictured send fails before it is written.
#[derive(Clone, Copy, Debug)]
enum Unsent {
    /// The lease is refused at the press.
    Refused,
    /// The drawing's exclude fails.
    Uncovered,
    /// The input counter can't be read once covered.
    Unstamped,
    /// The screen watch doesn't start.
    Unwatched,
    /// The screen watch starts once the lease's deadline has passed.
    Unready,
}

/// A pictured send that can't be covered, stamped or watched is refused once and frees the box:
/// one notice, no lease, nothing written, and the next send goes. Mutation per road: drop its
/// refusal (the refused request's, the watch exit's, the unread counter's; write when unready);
/// keep the permit of an uncovered or a refused send.
#[test]
fn a_pictured_send_that_fails_before_its_write_is_refused_once_and_frees_the_box() {
    let now = Instant::now();
    for unsent in [
        Unsent::Refused,
        Unsent::Uncovered,
        Unsent::Unstamped,
        Unsent::Unwatched,
        Unsent::Unready,
    ] {
        let mut typed = typed_ready(now);
        if let Unsent::Refused = unsent {
            typed.shell.page = Page::Refused;
        }
        typed.send_pictured(WORDS, now);
        match unsent {
            Unsent::Refused => typed.shell.page = Page::Hidden,
            Unsent::Uncovered => {
                let excludes = snapshots(&mut typed.shell, now);
                land(&mut typed.shell, excludes, now);
                let Asked::Exclude {
                    host,
                    request,
                    lease,
                } = drawing_exclude(&typed.stage)
                else {
                    unreachable!("an exclude");
                };
                step();
                let report = StageReport::Excluded {
                    request,
                    host,
                    lease,
                    ok: false,
                };
                typed.shell.stage(typed.stage.report(report));
                typed.shell.exclusion_turn(now);
            }
            Unsent::Unstamped => {
                typed.shell.counter = None;
                let excludes = snapshots(&mut typed.shell, now);
                land(&mut typed.shell, excludes, now);
                let exclude = drawing_exclude(&typed.stage);
                drawing_excluded(&mut typed.shell, &typed.stage, exclude, now);
            }
            Unsent::Unwatched => {
                let lease = typed.covered(now);
                let event = NativeEvent::WatchStarted {
                    lease,
                    started: Err(Unstarted::Gone),
                };
                typed.shell.native(event, now);
                typed.shell.exclusion_turn(now);
            }
            Unsent::Unready => {
                let lease = typed.covered(now);
                watch_started(&mut typed.shell, lease, now + Duration::from_secs(60));
            }
        }
        assert_eq!(typed.turns(), [], "{unsent:?}");
        assert!(
            refused_with(&typed.told_box(now), Text::TypedScreenFailed),
            "{unsent:?}"
        );
        assert!(given_back(&typed.shell), "{unsent:?}");
        typed.press(WORDS, now);
        assert_eq!(typed.turns().len(), 1, "{unsent:?}: the next send goes");
    }
}

/// A turn sent while the pictured one was covered moves its number: it is refused at the write,
/// and the lease goes back. Mutation: drop the turn check before the write.
#[test]
fn a_pictured_send_whose_turn_moved_while_covered_is_refused() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    let lease = typed.covered(now);
    let link = typed.shell.link.clone();
    let session = typed.shell.open_session().expect("open");
    (typed.shell.chat.runs_mut())
        .submit("in between", |turn| link.send_data(&session, turn).is_ok())
        .expect("sent");
    drop(typed.turns());
    watch_started(&mut typed.shell, lease, now);
    assert_eq!(typed.turns(), []);
    assert!(refused_with(&typed.told_box(now), Text::TypedScreenFailed));
    assert!(
        given_back(&typed.shell),
        "{:?}",
        typed.shell.capture.stand()
    );
}

fn images_ready(now: Instant) -> Typed {
    use kumochi_protocol::message::{AccountView, PlanState};

    let mut typed = typed_ready(now);
    typed.shell.offer_images_for_tests();
    let [_, mut catalog] = defaulted(1, &luna());
    let LinkEvent::Data {
        message: DataToShell::Models { images, .. },
        ..
    } = &mut catalog
    else {
        unreachable!("defaulted gives the catalog");
    };
    *images = Some(vec![luna().slug]);
    let account = LinkEvent::Account {
        generation: 1,
        view: AccountView::SignedIn {
            email: None,
            plan: PlanState::Enabled,
            recovery: None,
        },
    };
    batch(&mut typed.shell, [catalog, account]);
    let _ = typed.field(now);
    typed.shell.chat_settle(now);
    let image = typed
        .shell
        .composer_for_tests()
        .and_then(|box_| box_.image)
        .expect("image offered");
    assert_eq!(image.off, None);
    typed
}

fn ask_image_sheet(typed: &mut Typed, now: Instant) -> bool {
    let input = chat::attach::AttachInput::Choose {
        slot: kumochi_shell_core::custody::SlotKey::Kumo,
        over: None,
    };
    typed.ask(chat::compose::Input::Attach(input), now);
    typed.shell.picking_image()
}

fn open_image_sheet(typed: &mut Typed, now: Instant) -> kumochi_shell_core::attach::AttachId {
    assert!(ask_image_sheet(typed, now));
    typed
        .shell
        .owed
        .iter()
        .rev()
        .find_map(|owed| match owed {
            Owed::Next(Next::PickImage { id, .. }) => Some(*id),
            _ => None,
        })
        .expect("the open sheet")
}

#[test]
fn an_image_sheet_blocks_a_hold_capture_until_its_answer() {
    let now = Instant::now();
    let mut typed = images_ready(now);
    let stale = open_image_sheet(&mut typed, now);
    typed
        .shell
        .image_picked(stale, chat::attach::FilePicked::Cancelled);
    let id = open_image_sheet(&mut typed, now);
    typed
        .shell
        .image_picked(stale, chat::attach::FilePicked::Cancelled);
    let held = Admission::Screen(TalkHeld::default(), None);
    let input = CaptureFor::Gesture(G1);
    assert_eq!(
        typed.shell.request_capture(input, held, now),
        Err(Refusal::Busy)
    );
    typed
        .shell
        .image_picked(id, chat::attach::FilePicked::Cancelled);
    assert_eq!(typed.shell.request_capture(input, held, now), Ok(()));
}

#[test]
fn an_unretired_image_sheet_ends_capture_but_not_chat() {
    let now = Instant::now();
    let mut typed = images_ready(now);
    let id = open_image_sheet(&mut typed, now);
    typed.shell.image_picked(id, chat::attach::FilePicked::Lost);
    assert!(!typed.shell.picking_image());
    typed
        .shell
        .remove_attached_for_tests(kumochi_shell_core::custody::SlotKey::Kumo);
    let held = Admission::Screen(TalkHeld::default(), None);
    assert_eq!(
        typed
            .shell
            .request_capture(CaptureFor::Gesture(G1), held, now),
        Err(Refusal::RouteLost)
    );
    typed.press(WORDS, now);
    assert_eq!(typed.turns().len(), 1);
}

#[test]
fn an_image_sheet_waits_for_pending_and_revoked_but_published_capture() {
    let now = Instant::now();
    let mut typed = images_ready(now);
    let input = CaptureFor::Gesture(G1);
    let held = Admission::Screen(TalkHeld::default(), None);
    typed
        .shell
        .request_capture(input, held, now)
        .expect("acquire");
    typed.shell.chat_settle(now);
    assert_eq!(
        typed.shell.composer_for_tests().unwrap().image.unwrap().off,
        Some(kumochi_shell_core::attach::NoPick::Capturing)
    );
    assert!(!ask_image_sheet(&mut typed, now));
    let lease = typed.covered(now);
    assert!(!ask_image_sheet(&mut typed, now));
    typed.shell.capture.publish(lease, 1, input);
    typed.shell.capture.revoke();
    assert!(!ask_image_sheet(&mut typed, now));
    typed.shell.capture.finished(1, input);
    assert!(ask_image_sheet(&mut typed, now));
}

/// A pictured send's capture holds the one lease until the brain answers it; once its
/// `CaptureFailed` comes, the marks its watch was told of go and a hold's release may cover.
/// Mutations: publish the lease for another turn; release the marks for no origin; drop the
/// typed `CaptureFailed`'s marks.
#[test]
fn a_hold_after_a_typed_capture_covers_once_capture_failed_arrives() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    watch_asks(&mut typed.shell);
    assert_eq!(typed.turns().len(), 1);
    assert!(typed.shell.capture.has_published_capture(now));
    typed.shell.apply(LinkEvent::CaptureFailed {
        generation: 1,
        capture_for: CaptureFor::Turn(1),
        reason: CaptureFailure::Cancelled,
    });
    assert!(!typed.shell.capture.has_published_capture(now));
    ended(&mut typed.shell);
    restored(&mut typed, now);
    let held = Admission::Screen(TalkHeld::default(), None);
    assert_eq!(
        (typed.shell).request_capture(CaptureFor::Gesture(G1), held, now),
        Ok(())
    );
}

/// The windows' and the drawing's restores of a revoked lease land, each answered.
fn restored(typed: &mut Typed, now: Instant) {
    typed.shell.exclusion_turn(now);
    let restores = exclusions(&mut typed.shell);
    land(&mut typed.shell, restores, now);
    let asked = typed.stage.controls();
    let [
        Asked::Restore {
            host,
            request,
            lease,
        },
    ] = asked[..]
    else {
        panic!("the drawing is put back: {asked:?}");
    };
    step();
    let report = StageReport::Restored {
        request,
        host,
        lease,
        ok: true,
    };
    typed.shell.stage(typed.stage.report(report));
    typed.shell.exclusion_turn(now);
}

/// With the check ticked, a send that would stop a working task is refused locally: no lease is
/// taken and the words and the check stay. With no offer left it is refused the same way, never
/// asked plain. Mutations: let a ticked press that custody would ask ask as a plain one does; drop
/// the check with the refusal.
#[test]
fn a_ticked_send_that_would_stop_a_task_is_refused_without_a_lease() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.tick(now);
    (typed.shell.chat.runs_mut()).apply_state(RunId(9), ThreadId(8), Phase::Thinking, None);
    typed.press(WORDS, now);
    assert!(refused_with(&typed.told_box(now), Text::TypedScreenWorking));
    assert!(given_back(&typed.shell));
    assert_eq!(exclusions(&mut typed.shell), []);
    assert!(typed.checked(), "nothing was captured, so the check stays");
    typed.shell.counter = None;
    typed.press(WORDS, now);
    assert!(refused_with(&typed.told_box(now), Text::TypedScreenWorking));
    assert!(!typed.shell.asking(), "never asked plain");
}

/// A custody box on Kumo's slot, entered and answered, with the check ticked; and the source a
/// press after one edit comes from.
fn ticked_box(now: Instant) -> (Typed, kumochi_shell_core::custody::Source) {
    let mut typed = typed_ready(now);
    let at = typed.field(now);
    typed.tick(now);
    assert!(typed.checked());
    let edited = kumochi_shell_core::custody::Source { edits: 1, ..at };
    (typed, edited)
}

/// C1, F3: custody decides a ticked box press first, so one that would stop a working task is
/// refused, never asked plain. Mutation: refuse it before custody reads the press.
#[test]
fn a_ticked_box_press_that_would_stop_a_task_is_refused() {
    let now = Instant::now();
    let (mut typed, source) = ticked_box(now);
    (typed.shell.chat.runs_mut()).apply_state(RunId(9), ThreadId(8), Phase::Thinking, None);
    let words = WORDS.into();
    let press = chat::boxed::BoxInput::Press {
        seen: typed.shell.seen_for_tests(),
        source,
        words,
    };
    typed.ask(chat::compose::Input::Box(press), now);
    assert!(refused_with(&typed.told_box(now), Text::TypedScreenWorking));
    assert!(!typed.shell.asking(), "custody never asked");
}

/// F3: a ticked press custody sends goes pictured, covered first, as one screen turn. Mutation:
/// press custody plain whatever the check.
#[test]
fn a_ticked_box_press_custody_sends_goes_pictured() {
    let now = Instant::now();
    let (mut typed, source) = ticked_box(now);
    let words = WORDS.into();
    let press = chat::boxed::BoxInput::Press {
        seen: typed.shell.seen_for_tests(),
        source,
        words,
    };
    typed.ask(chat::compose::Input::Box(press), now);
    assert_eq!(typed.turns(), [], "nothing goes before the cover");
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    assert!(
        matches!(
            typed.turns().as_slice(),
            [DataToBrain::TextSubmit { screen: ScreenChoice::Screen(_), text, .. }] if text == WORDS
        ),
        "one pictured turn"
    );
    assert!(!typed.checked(), "the check was used");
}

/// A build that can't hear says no hold can send a screenshot, and still sends a typed message's.
/// Mutation: ask for speech input in `screen_hold_wired`.
#[test]
fn a_build_that_cant_hear_still_sends_a_typed_screenshot() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.shell.voice_models.speech_input = false;
    typed.shell.erase_screen();
    let strings = crate::words::catalog();
    let help = typed.shell.screen.privacy.screen_help(&strings);
    assert_eq!(help, strings.get(Text::ShowScreenSaveOnly));
    typed.send_pictured(WORDS, now);
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    assert!(
        matches!(
            typed.turns().as_slice(),
            [DataToBrain::TextSubmit { screen: ScreenChoice::Screen(_), text, .. }] if text == WORDS
        ),
        "one pictured turn"
    );
}

/// An image that comes while a pictured send waits for its cover takes that send back, as Esc
/// does: nothing goes, and the words and the image stay. Mutation: let only Esc end a cover.
#[test]
fn an_image_attached_while_a_pictured_send_is_covered_takes_it_back() {
    use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient};
    use kumochi_shell_core::attach::{Press, sealed_for_tests};
    use kumochi_shell_core::custody::SlotKey;

    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    assert!(typed.shell.covering());
    let to = ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("gpt-a").expect("slug"),
    };
    let image = Some(Ok(sealed_for_tests()));
    typed.shell.attach_for_tests(SlotKey::Kumo, &to, image);
    assert!(
        typed.told_box(now).is_empty(),
        "the words stay in the field"
    );
    assert!(!typed.shell.covering(), "the cover ends");
    assert_eq!(typed.turns(), []);
    assert_ne!(typed.shell.attached_for_tests(SlotKey::Kumo), Press::Plain);
}

/// A press sends only the picture its box showed: one made on a check that was dropped since, or
/// on a box that showed none before the tick landed, is refused, and the next press goes as the
/// box then shows. Mutations: compare images only; let a press on a dropped check go plain.
#[test]
fn a_press_sends_only_the_screen_its_box_showed() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    let unticked = typed.shell.seen_for_tests();
    typed.tick(now);
    typed.press_on(WORDS, unticked, now);
    assert!(refused_with(&typed.told_box(now), Text::TypedScreenOther));
    assert!(typed.checked(), "the check stays, for the box to show");
    let ticked = typed.shell.seen_for_tests();
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    assert!(typed.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    drop(typed.told_box(now));
    assert!(!typed.checked(), "a settle dropped it");
    typed.press_on(WORDS, ticked, now);
    assert!(refused_with(&typed.told_box(now), Text::TypedScreenOther));
    assert_eq!(typed.turns(), []);
    assert!(given_back(&typed.shell));
    typed.press(WORDS, now);
    assert!(matches!(
        &typed.turns()[..],
        [DataToBrain::TextSubmit {
            screen: ScreenChoice::None,
            ..
        }]
    ));
}

/// Privacy says a hold could send a screenshot to a named model only while Screen Recording's
/// row didn't read off; the hold itself still asks, so its own line can name the permission.
/// Mutation: name the recipient whatever the row read.
#[test]
fn privacy_names_no_screen_recipient_while_screen_recording_reads_off() {
    use kumochi_shell_core::grants::{Access, Effect, Grant, Grants, Offer, Seen};

    use crate::platform::GrantReport;

    let now = Instant::now();
    let (mut shell, _stage, _heard) = screen_ready(now);
    let dock = DockGeometry::new(Position::Center, [0, 0, 2560, 1440], 1.0, None).unwrap();
    shell.native(NativeEvent::DockPlaced(Some(dock)), now);
    shell.native(NativeEvent::OpenTyping, now);
    shell.grants = Grants::new(&[Grant::Screen]);
    let strings = crate::words::catalog();
    for (access, named) in [(Access::Off, false), (Access::On, true)] {
        let [Effect::Read(_, read)] = shell.grants.refresh(&[Grant::Screen])[..] else {
            panic!("one read");
        };
        let offer = Offer::Prompt;
        let seen = Some(Seen { access, offer });
        shell.grant_told(GrantReport::Read(Grant::Screen, read, seen));
        shell.erase_screen();
        let help = shell.screen.privacy.screen_help(&strings);
        assert_eq!(help.contains("Luna"), named, "{access:?}: {help}");
        assert!(shell.current_offer().is_some(), "the hold still asks");
    }
}

/// The button ticks only the offer it was drawn for, and is off with its reason otherwise; with
/// typed screen switched off there is no button and a tick does nothing. Mutations: tick whatever
/// is offered now; offer the screen over an image, or while Chat is a window; ignore the switch.
#[test]
fn the_screen_button_ticks_only_the_offer_it_was_drawn_for() {
    use chat::screen_send::{ScreenInput, ScreenWhy};
    use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient};
    use kumochi_shell_core::custody::SlotKey;

    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    let offer = |typed: &mut Typed| typed.screen(now).map(|shown| shown.offer);
    let check = typed.shell.screen_now_for_tests().expect("an offer");
    assert_eq!(offer(&mut typed), Some(Ok(check)));
    let stale = ScreenCheck {
        notice: check.notice.next(),
        ..check
    };
    let include = |check| chat::compose::Input::Screen(ScreenInput::Include(check));
    typed.ask(include(stale), now);
    assert!(!typed.checked(), "another offer's button");

    let counter = typed.shell.counter.take();
    assert_eq!(offer(&mut typed), Some(Err(ScreenWhy::NotReady)));
    typed.shell.counter = counter;

    let to = ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("gpt-a").expect("slug"),
    };
    typed.shell.attach_for_tests(SlotKey::Kumo, &to, None);
    assert_eq!(offer(&mut typed), Some(Err(ScreenWhy::Image)));
    typed.ask(include(check), now);
    assert!(!typed.checked(), "one picture a message");
    typed.shell.remove_attached_for_tests(SlotKey::Kumo);

    typed
        .shell
        .surface(SurfaceEvent::OpenWindow(Tab::Chat), now);
    assert_eq!(typed.shell.screen_offered(), Some(Err(ScreenWhy::Window)));

    let mut off = typed_ready(now);
    let _ = off.field(now);
    off.shell.offer_typed_screen_for_tests(false);
    let check = off.shell.screen_now_for_tests().expect("an offer");
    off.ask(include(check), now);
    assert!(!off.checked());
    assert_eq!(off.screen(now), None);
}

/// A box as shipped offers the screen on a system that can capture one, connected or not. Elsewhere,
/// as on a Mac today, there is never a button, even before the brain says so. Mutations:
/// `TYPED_SCREEN` is off; leave the system to the brain's answer.
#[test]
fn a_shipped_box_offers_the_screen_only_where_one_can_be_captured() {
    use kumochi_shell_core::platform::CAPTURES_DISPLAYS;
    let now = Instant::now();
    let (shell, _stage, _heard) = screen_ready(now);
    assert_eq!(shell.screen_offered().is_some(), CAPTURES_DISPLAYS);
    let (link, _sent) = LinkHandle::recording();
    let (offline, _) = super::super::tests::placed(link, now);
    assert_eq!(offline.screen_offered().is_some(), CAPTURES_DISPLAYS);
}

/// A brain that finds it can't capture takes the button away. Mutation: give that a reason.
#[test]
fn a_brain_that_cannot_capture_leaves_no_screen_button() {
    let now = Instant::now();
    let (mut shell, _stage, _heard) = screen_ready(now);
    shell.offer_typed_screen_for_tests(true);
    assert!(matches!(shell.screen_offered(), Some(Ok(_))));
    let state = ScreenHolds::Off(ScreenOff::Unsupported);
    let generation = 1;
    batch(&mut shell, [LinkEvent::ScreenHolds { generation, state }]);
    assert_eq!(shell.screen_offered(), None);
}

impl Shell {
    /// A pump whose box offers the screen and has no chat visit, for a view's own route to enter
    /// on `Host::Panel(1)`. The second value keeps its link and stage open.
    pub(crate) fn screen_unvisited() -> (Self, impl Sized) {
        use kumochi_shell_core::grants::{Grant, Grants};

        let now = Instant::now();
        let Typed {
            mut shell,
            stage,
            sent,
            heard,
            visit,
            ..
        } = typed_ready(now);
        shell.grants = Grants::new(&[Grant::Keys, Grant::Screen]);
        let left = NativeEvent::Chat(visit, chat::Input::Leave);
        assert!(shell.native(left, now).is_none());
        assert_eq!(shell.settled_grant_asks(), []);
        (shell, (stage, sent, heard))
    }

    /// Settles the box; what the pump then asked of the system's permissions.
    pub(crate) fn settled_grant_asks(&mut self) -> Vec<kumochi_shell_core::grants::Effect> {
        self.chat_settle(Instant::now());
        (std::mem::take(&mut self.owed).into_iter())
            .filter_map(|owed| match owed {
                Owed::Next(Next::Grant(effect)) => Some(effect),
                _ => None,
            })
            .collect()
    }
}

/// The pump reads Screen Recording once as the box starts to show the screen button, with its
/// visit or as the offer appears in one, and not while it goes on showing it. Mutations: read at
/// every settle; read only as a visit starts.
#[test]
fn the_pump_reads_screen_recording_once_as_the_box_starts_to_show_the_button() {
    use kumochi_shell_core::grants::{Access, Effect, Grant, Offer, Seen};

    use crate::platform::GrantReport;

    let now = Instant::now();
    let (mut shell, _kept) = Shell::screen_unvisited();
    let visit = chat::Visit::new(chat::Host::Panel(1));
    let read = |shell: &mut Shell| {
        let [Effect::Read(Grant::Screen, read)] = shell.settled_grant_asks()[..] else {
            panic!("one read of Screen Recording, and nothing asked");
        };
        let seen = Seen {
            access: Access::On,
            offer: Offer::Prompt,
        };
        shell.grant_told(GrantReport::Read(Grant::Screen, read, Some(seen)));
    };
    let enter = NativeEvent::Chat(visit.clone(), chat::Input::Enter);
    assert!(shell.native(enter, now).is_none());
    read(&mut shell);
    let edited = NativeEvent::Compose(visit, chat::compose::Input::Edited);
    assert!(shell.native(edited, now).is_none());
    assert_eq!(shell.settled_grant_asks(), [], "it shows still");
    shell.offer_typed_screen_for_tests(false);
    assert_eq!(shell.settled_grant_asks(), [], "no button");
    shell.offer_typed_screen_for_tests(true);
    read(&mut shell);
}

/// The box's look reads Screen Recording without asking, and only a read that says off turns the
/// button off with its line; Input Monitoring's line comes second, and neither is said while the
/// model or the setting keeps the screen out. While the keys are lost for want of Input
/// Monitoring the same look reads that too, after Screen Recording, so a grant made in System
/// Settings changes the line to the reopen one without its row ever being drawn. Mutations: read
/// while nothing is offered; turn the button off on a failed read; name Input Monitoring first;
/// name a permission whatever the model and the setting say; read Screen Recording alone; read
/// Input Monitoring whatever the keys.
#[test]
fn a_look_reads_screen_recording_and_the_button_says_which_permission_is_missing() {
    use chat::compose::Input;
    use chat::screen_send::ScreenWhy;
    use kumochi_shell_core::grants::{Access, Effect, Grant, Grants, Offer, Seen};

    use crate::platform::GrantReport;

    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.shell.grants = Grants::new(&[Grant::Keys, Grant::Screen]);
    let looked = |typed: &mut Typed| -> Vec<Effect> {
        typed.shell.owed.clear();
        let visit = typed.visit.clone();
        typed.shell.compose(&visit, Input::Looked, now);
        (typed.shell.owed.drain(..))
            .filter_map(|owed| match owed {
                Owed::Next(Next::Grant(effect)) => Some(effect),
                _ => None,
            })
            .collect()
    };
    // A look's reads, answered: Screen Recording as `access`, and Input Monitoring as `keys`
    // where the keys are lost for want of it.
    let read = |typed: &mut Typed, access: Option<Access>, keys: Access| {
        let lost = typed.shell.keys.state == KeysState::Lost(KeysLoss::NotGranted);
        let asked = looked(typed);
        let (screen, input) = match asked[..] {
            [Effect::Read(Grant::Screen, screen)] if !lost => (screen, None),
            [
                Effect::Read(Grant::Screen, screen),
                Effect::Read(Grant::Keys, input),
            ] if lost => (screen, Some(input)),
            _ => panic!("Screen Recording, then Input Monitoring if the keys want it: {asked:?}"),
        };
        let offer = Offer::Prompt;
        let seen = access.map(|access| Seen { access, offer });
        (typed.shell).grant_told(GrantReport::Read(Grant::Screen, screen, seen));
        if let Some(input) = input {
            let seen = Some(Seen {
                access: keys,
                offer,
            });
            (typed.shell).grant_told(GrantReport::Read(Grant::Keys, input, seen));
        }
    };
    let offer = |typed: &mut Typed| typed.screen(now).map(|shown| shown.offer);

    assert!(matches!(offer(&mut typed), Some(Ok(_))), "unread");
    read(&mut typed, Some(Access::Off), Access::Off);
    assert_eq!(offer(&mut typed), Some(Err(ScreenWhy::Recording)));
    typed.shell.keys.state = KeysState::Lost(KeysLoss::NotGranted);
    assert_eq!(offer(&mut typed), Some(Err(ScreenWhy::Recording)));
    read(&mut typed, None, Access::Off);
    assert_eq!(
        offer(&mut typed),
        Some(Err(ScreenWhy::Keys)),
        "a failed read leaves the worker to decide"
    );
    read(&mut typed, Some(Access::Off), Access::Off);
    typed.shell.keys.state = KeysState::Armed;
    read(&mut typed, Some(Access::On), Access::Off);
    assert!(matches!(offer(&mut typed), Some(Ok(_))));
    typed.shell.keys.state = KeysState::Lost(KeysLoss::NotGranted);
    assert_eq!(offer(&mut typed), Some(Err(ScreenWhy::Keys)));
    // Input Monitoring was allowed in System Settings since: the next look reads it on, and only
    // a reopen brings the keys back.
    read(&mut typed, Some(Access::On), Access::On);
    assert_eq!(offer(&mut typed), Some(Err(ScreenWhy::Reopen)));

    // Granting a permission wouldn't help while the model or the setting keeps the screen out.
    read(&mut typed, Some(Access::Off), Access::On);
    for (state, why) in [
        (
            ScreenHolds::TypedOff(ScreenOff::ModelCantSee),
            ScreenWhy::Model,
        ),
        (ScreenHolds::Off(ScreenOff::TurnedOff), ScreenWhy::Setting),
    ] {
        let generation = 1;
        (typed.shell).apply(LinkEvent::ScreenHolds { generation, state });
        assert_eq!(offer(&mut typed), Some(Err(why)));
    }

    typed.shell.offer_typed_screen_for_tests(false);
    assert_eq!(looked(&mut typed), [], "no button, no read");
}

/// With "Kumo can see what you see" off, the button says what stops this message, never that the
/// switch is off, and a switch not known to be saved off says so. Mutations: give the model as the
/// reason for the switch; give the switch as the reason for the model.
#[test]
fn a_switched_off_screens_button_says_what_stops_this_message() {
    use chat::screen_send::ScreenWhy;

    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    for (state, why) in [
        (
            ScreenHolds::TypedOff(ScreenOff::ModelCantSee),
            ScreenWhy::Model,
        ),
        (
            ScreenHolds::TypedOff(ScreenOff::NotReady),
            ScreenWhy::NotReady,
        ),
        (ScreenHolds::Off(ScreenOff::TurnedOff), ScreenWhy::Setting),
    ] {
        typed.shell.apply(LinkEvent::ScreenHolds {
            generation: 1,
            state,
        });
        let offer = typed.screen(now).map(|shown| shown.offer);
        assert_eq!(offer, Some(Err(why)));
        assert!(typed.shell.current_offer().is_none(), "{why:?}");
    }
}

/// Clearing Kumo's chat drops the check on the message being written there, says so, and takes
/// back a send being covered: nothing is written and the words stay. A Clear that failed leaves
/// both. A button drawn before the clear ticks nothing after it, though the visit is the same, and
/// one drawn since does. Mutations: let a check stand through a clear; leave the cover; count a
/// clear on any answer.
#[test]
fn clearing_the_chat_drops_the_screen_from_the_message_being_written() {
    use kumochi_protocol::message::ClearChatOutcome;

    let now = Instant::now();
    for covering in [false, true] {
        let mut typed = typed_ready(now);
        let _ = typed.field(now);
        let drawn = typed.shell.screen_now_for_tests().expect("an offer");
        typed.tick(now);
        if covering {
            typed.press(WORDS, now);
        }
        assert_eq!(typed.shell.covering(), covering);
        for (request, outcome, kept) in [
            (1, ClearChatOutcome::Failed, true),
            (
                2,
                ClearChatOutcome::CleanupPending { last_run: None },
                false,
            ),
        ] {
            let sent = typed
                .shell
                .chat
                .runs_mut()
                .confirm_clear_main_chat(|_| true);
            assert_eq!(sent, Ok(()));
            typed.shell.apply(LinkEvent::MainChatCleared {
                generation: 1,
                request,
                thread: ThreadId(1),
                outcome,
            });
            assert_eq!(typed.shell.covering(), covering && kept);
            let shown = typed.screen(now).expect("a button");
            let gone = (!kept).then_some(Text::TypedScreenRemoved);
            assert_eq!((shown.included.is_some(), shown.gone), (kept, gone));
        }
        assert_eq!(typed.turns(), []);
        let late = chat::screen_send::ScreenInput::Include(drawn);
        typed.ask(chat::compose::Input::Screen(late), now);
        assert!(!typed.checked(), "the button from before the clear");
        typed.tick(now);
        assert!(typed.checked(), "the button drawn since");
        typed.untick(now);
        typed.press(WORDS, now);
        assert!(matches!(
            &typed.turns()[..],
            [DataToBrain::TextSubmit {
                screen: ScreenChoice::None,
                ..
            }]
        ));
    }
}

/// Clearing Kumo's chat leaves the check on a message for another chat. Mutation: drop it wherever
/// it was ticked.
#[test]
fn clearing_the_chat_keeps_the_screen_on_a_message_for_another() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    typed.tick(now);
    assert!(typed.checked(), "the other chat has an offer");
    let sent = typed
        .shell
        .chat
        .runs_mut()
        .confirm_clear_main_chat(|_| true);
    assert_eq!(sent, Ok(()));
    typed.shell.apply(LinkEvent::MainChatCleared {
        generation: 1,
        request: 1,
        thread: ThreadId(1),
        outcome: kumochi_protocol::message::ClearChatOutcome::CleanupPending { last_run: None },
    });
    let shown = typed.screen(now).expect("a button");
    assert!(shown.included.is_some());
    assert_eq!(shown.gone, None);
}

/// A dropped check says why until the box sends, and that send goes as words alone. Mutations:
/// drop it silently; keep the line after a send; blame a change for a lost connection.
#[test]
fn a_dropped_check_says_why_until_the_next_send() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.tick(now);
    let check = typed.shell.screen_now_for_tests();
    let shown = typed.screen(now).expect("a button");
    assert_eq!((shown.included, shown.gone), (check, None));
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    assert!(typed.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    let shown = typed.screen(now).expect("a button");
    let changed = Some(Text::TypedScreenRemoved);
    assert_eq!((shown.included, shown.gone), (None, changed));
    assert_eq!(typed.screen(now).and_then(|shown| shown.gone), changed);
    typed.press(WORDS, now);
    assert_eq!(typed.screen(now).and_then(|shown| shown.gone), None);
    assert!(matches!(
        &typed.turns()[..],
        [DataToBrain::TextSubmit {
            screen: ScreenChoice::None,
            ..
        }]
    ));

    // Whatever drops it, an offer restamped for the same model too.
    let causes: [fn(&mut Typed); 3] = [
        |typed| typed.shell.session = None,
        |typed| typed.shell.watch_failed = true,
        |typed| {
            let mut state = on();
            if let ScreenHolds::On { revision, .. } = &mut state {
                *revision = revision.next();
            }
            typed.shell.apply(LinkEvent::ScreenHolds {
                generation: 1,
                state,
            });
        },
    ];
    for cause in causes {
        let mut typed = typed_ready(now);
        let _ = typed.field(now);
        typed.tick(now);
        cause(&mut typed);
        let shown = typed.screen(now).expect("a button");
        assert_eq!((shown.included, shown.gone), (None, changed));
    }
}

/// A press that sends nothing leaves the line with its draft: one too long to go, and one that asks
/// about a working task and is declined. The replacement that then goes takes it. Mutations: drop
/// the line as the press is read; keep it once the replacement went.
#[test]
fn a_dropped_checks_line_outlasts_a_press_that_sends_nothing() {
    use chat::boxed::BoxInput;
    use chat::compose::Input;
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.tick(now);
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    assert!(typed.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    let gone = Some(Text::TypedScreenRemoved);
    assert_eq!(typed.screen(now).expect("a button").gone, gone);
    let sent = |typed: &Typed| -> Vec<DataToBrain> {
        (std::iter::from_fn(|| typed.sent.try_recv().ok()))
            .filter(|frame| !matches!(frame, DataToBrain::PageRequest { .. }))
            .collect()
    };
    drop(sent(&typed));

    let long = "x".repeat(kumochi_protocol::frame::Pipe::Data.max_payload());
    typed.press(&long, now);
    assert_eq!(typed.screen(now).expect("a button").gone, gone, "too long");

    typed.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(2),
        thread: ThreadId(8),
        phase: Phase::Thinking,
        error: None,
        origin: None,
    });
    typed.press(WORDS, now);
    assert!(typed.shell.asking(), "task 8 works, so the box asks");
    let source = typed.at.expect("pressed");
    let offer = typed.shell.asking_offer_for_tests();
    typed.ask(Input::Box(BoxInput::NotNow { source, offer }), now);
    assert!(!typed.shell.asking());
    assert_eq!(typed.screen(now).expect("a button").gone, gone, "declined");
    assert_eq!(sent(&typed), [], "neither press sent anything");

    typed.press(WORDS, now);
    let source = typed.at.expect("pressed");
    let offer = typed.shell.asking_offer_for_tests();
    let words = WORDS.into();
    let confirm = BoxInput::Confirm {
        source,
        words,
        offer,
    };
    typed.ask(Input::Box(confirm), now);
    assert_eq!(typed.screen(now).expect("a button").gone, None, "sent");
    let sent = sent(&typed);
    assert!(
        matches!(&sent[..], [DataToBrain::ReplaceTask { text, .. }] if text.as_str() == WORDS),
        "{sent:?}"
    );
}

/// A check dropped while no box shows, as in Settings, still says so once the person is back.
/// Mutation: forget the line while nothing shows.
#[test]
fn a_check_dropped_away_from_the_chat_says_so_on_return() {
    use kumochi_protocol::message::ClearChatOutcome;

    let now = Instant::now();
    let causes: [fn(&mut Typed, Instant); 3] = [
        |typed, _| {
            let sent = typed
                .shell
                .chat
                .runs_mut()
                .confirm_clear_main_chat(|_| true);
            assert_eq!(sent, Ok(()));
            typed.shell.apply(LinkEvent::MainChatCleared {
                generation: 1,
                request: 1,
                thread: ThreadId(1),
                outcome: ClearChatOutcome::CleanupPending { last_run: None },
            });
        },
        |typed, now| {
            let session = typed.shell.session.take();
            drop(typed.told_box(now));
            typed.shell.session = session;
        },
        |typed, now| {
            assert!(typed.shell.chat.runs_mut().select_thread(None));
            drop(typed.told_box(now));
            assert!(typed.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
        },
    ];
    for (n, cause) in causes.into_iter().enumerate() {
        let mut typed = typed_ready(now);
        let _ = typed.field(now);
        typed.tick(now);
        let visit = typed.visit.clone();
        let go = |typed: &mut Typed, input| {
            let event = NativeEvent::Chat(visit.clone(), input);
            assert!(typed.shell.native(event, now).is_none());
            drop(typed.told_box(now));
        };
        go(&mut typed, chat::Input::Leave);
        assert!(typed.checked(), "{n}: leaving alone keeps it");
        cause(&mut typed, now);
        drop(typed.told_box(now));
        assert!(!typed.checked(), "{n}");
        go(&mut typed, chat::Input::Enter);
        let shown = typed.screen(now).expect("a button");
        let gone = Some(Text::TypedScreenRemoved);
        assert_eq!((shown.included, shown.gone), (None, gone), "{n}");
    }
}

/// The line stays with the message that lost its screen: another chat never shows it, and
/// including the screen there leaves it. Mutations: show it in any chat; clear it from any chat.
#[test]
fn a_dropped_checks_line_stays_with_its_own_chat() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.tick(now);
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    assert_eq!(typed.screen(now).expect("a button").gone, None);
    typed.tick(now);
    assert!(typed.checked(), "the other chat includes it");
    assert!(typed.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    let shown = typed.screen(now).expect("a button");
    let gone = Some(Text::TypedScreenRemoved);
    assert_eq!((shown.included, shown.gone), (None, gone));
}

/// Taking the screen off a message that is being covered, or that waits for Kumo's speech, takes
/// the send back too: nothing is captured or written and the words stay. The chip shows until
/// then, and no image can be chosen over it. Mutations: untick only the check; leave a waiting send
/// to go without its picture; let an image be chosen while it is covered.
#[test]
fn removing_the_screen_takes_back_the_send_it_was_for() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.shell.offer_images_for_tests();
    typed.send_pictured(WORDS, now);
    assert!(typed.shell.covering());
    let shown = typed.screen(now).expect("a button");
    assert!(shown.included.is_some(), "it is still going");
    let (_, no_image) = typed.shell.screen_shown_for_tests();
    assert_eq!(no_image, Some(kumochi_shell_core::attach::NoPick::Screen));
    typed.untick(now);
    assert!(!typed.shell.covering());
    assert!(!typed.checked());
    assert!(typed.told_box(now).is_empty(), "the words stay, quietly");

    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.tick(now);
    speech_keeps_out(&typed.shell, TurnBlock::Speech, now);
    typed.press(WORDS, now);
    typed.untick(now);
    speech_keeps_out(&typed.shell, TurnBlock::Open, now);
    let tick = typed.shell.native(NativeEvent::Tick, now + RECHECK);
    assert!(tick.is_none());
    let told = typed.told_box(now);
    assert!(told.is_empty(), "taken back, not refused later: {told:?}");
    assert_eq!(typed.turns(), []);
}

/// F3: a ticked press from a box that already left is stale to custody and sends nothing.
/// Mutation: take the pictured path before custody.
#[test]
fn a_ticked_press_from_a_box_that_left_sends_nothing() {
    use chat::boxed::BoxInput;
    let now = Instant::now();
    let (mut typed, source) = ticked_box(now);
    let leave = BoxInput::Leave {
        source,
        words: WORDS.into(),
    };
    typed.ask(chat::compose::Input::Box(leave), now);
    let words = WORDS.into();
    typed.ask(
        chat::compose::Input::Box(BoxInput::Press {
            seen: typed.shell.seen_for_tests(),
            source,
            words,
        }),
        now,
    );
    assert!(!typed.shell.covering(), "nothing is covered");
    assert_eq!(typed.turns(), []);
    assert!(typed.checked(), "the check stands");
}

/// F3: a ticked press over Kumo's speech waits on the drain with its check standing and nothing
/// covered. Mutation: take the pictured path before custody.
#[test]
fn a_ticked_box_press_over_speech_keeps_its_check_while_it_drains() {
    let now = Instant::now();
    let (mut typed, source) = ticked_box(now);
    speech_keeps_out(&typed.shell, TurnBlock::Speech, now);
    let words = WORDS.into();
    let press = chat::boxed::BoxInput::Press {
        seen: typed.shell.seen_for_tests(),
        source,
        words,
    };
    typed.ask(chat::compose::Input::Box(press), now);
    assert!(typed.checked(), "the check waits with the press");
    assert!(!typed.shell.covering(), "nothing is covered");
    assert_eq!(typed.turns(), []);
}

/// What happens to the pointer and the displays around a pictured press that waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meanwhile {
    /// The pointer moves to another display.
    Moved,
    /// The press couldn't read the pointer, and the send could.
    ReadLate,
    /// The displays change, and the new ones are told before the send goes on.
    Rearranged,
    /// The displays change, and the pump hasn't heard of the new ones.
    Unplugged,
}

/// A pictured press that waits, for speech to end or for its pair's registration, is still for
/// the display it was pressed on, stamped as it goes on. One whose press couldn't read the
/// pointer, or whose displays changed since, is refused and keeps its words. Mutations: read the
/// pointer as the send goes on, for either wait; keep the press's stamp; ignore the display marker.
#[test]
fn a_pictured_press_that_waits_keeps_the_display_it_was_pressed_on() {
    use Meanwhile::{Moved, ReadLate, Rearranged, Unplugged};
    use chat::boxed::{BoxInput, BoxTold};

    for (speech, meanwhile) in [true, false]
        .into_iter()
        .flat_map(|speech| [Moved, ReadLate, Rearranged, Unplugged].map(|then| (speech, then)))
    {
        let state = format!("speech {speech}, {meanwhile:?}");
        COUNTER.set(BASE);
        let now = Instant::now();
        let mut typed = typed_ready(now);
        let displays = Changed::default();
        typed
            .shell
            .native(NativeEvent::Display(displays.clone()), now);
        typed.shell.exclusion_turn(now);
        let _ = typed.field(now);
        typed.tick(now);
        let registering = |shell: &Shell, pair| {
            (shell.link.output()).speech_for_tests(|speech| speech.registering = pair);
        };
        if speech {
            speech_keeps_out(&typed.shell, TurnBlock::Speech, now);
        } else {
            registering(&typed.shell, Some(1));
        }
        if meanwhile == ReadLate {
            pointed_by(|| None);
        }
        typed.press(WORDS, now);
        assert!(typed.told_box(now).is_empty(), "{state}: the press waits");
        COUNTER.set(BASE + 500);
        if meanwhile == Moved || meanwhile == ReadLate {
            pointed_by(|| Some((ReleasePointer(PhysicalPoint([5, 6])), DisplayId::new(6))));
        } else {
            displays.set();
        }
        if meanwhile == Rearranged {
            let next = NativeEvent::Display(Changed::default());
            typed.shell.native(next, now);
        }
        let later = now + RECHECK;
        if speech {
            speech_keeps_out(&typed.shell, TurnBlock::Open, now);
            assert!(typed.shell.native(NativeEvent::Tick, later).is_none());
        } else {
            registering(&typed.shell, None);
            let _ = typed.shell.apply(LinkEvent::TextReady { generation: 1 });
            let mut told = typed.told_box(now);
            let (Some(chat::compose::Told::Box(BoxTold::Resume(ticket))), []) =
                (told.pop(), &told[..])
            else {
                panic!("{state}: the pressing box resumes");
            };
            let resume = BoxInput::Resume {
                source: typed.at.expect("the press's source"),
                ticket,
                words: WORDS.into(),
            };
            typed.ask(chat::compose::Input::Box(resume), later);
        }
        if meanwhile != Moved {
            assert!(!typed.shell.covering(), "{state}: nothing is covered");
            let told = typed.told_box(later);
            assert!(
                refused_with(&told, Text::TypedScreenFailed),
                "{state}: {told:?}"
            );
            assert_eq!(typed.turns(), [], "{state}");
            continue;
        }
        let lease = typed.covered(later);
        watch_started(&mut typed.shell, lease, later);
        let turns = typed.turns();
        let [
            DataToBrain::TextSubmit {
                screen: ScreenChoice::Screen(release),
                ..
            },
        ] = &turns[..]
        else {
            panic!("{state}: one pictured turn: {turns:?}");
        };
        assert_eq!(
            (release.pointer, release.display, release.t_qpc),
            (ReleasePointer(ACROSS), NAMED, 1_500),
            "{state}"
        );
    }
}

/// A pictured press that doesn't wait is stamped before its pointer is read, however long that
/// takes, so the brain still refuses a late one. Mutation: stamp it after the pointer.
#[test]
fn a_pictured_press_is_stamped_before_its_pointer_is_read() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    pointed_by(|| {
        COUNTER.set(COUNTER.get() + 1_000);
        Some((ReleasePointer(ACROSS), NAMED))
    });
    typed.send_pictured(WORDS, now);
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    let turns = typed.turns();
    let [
        DataToBrain::TextSubmit {
            screen: ScreenChoice::Screen(release),
            ..
        },
    ] = &turns[..]
    else {
        panic!("one pictured turn: {turns:?}");
    };
    assert_eq!(release.t_qpc, u64::try_from(BASE).expect("positive"));
}

/// H1: a pictured press is stamped and aimed as its box posts it, on the engine's thread, so one
/// that waits in the pump's queue while the pointer moves to another display still names the
/// display it was posted on, at the time it was posted, and the brain can refuse it for its age.
/// Nothing it carries prints where the pointer was. Mutations: stamp it as the pump takes it; aim an unticked press.
#[test]
fn a_pictured_press_names_the_display_it_was_made_on_however_long_it_queues() {
    use chat::boxed::BoxInput;
    use kumochi_shell_core::custody::Source;

    const MADE: PhysicalPoint = PhysicalPoint([73_519, 73_523]);
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let at = typed.field(now);
    let source = Source {
        edits: at.edits + 1,
        ..at
    };
    typed.at = Some(source);
    pointed_by(|| Some((ReleasePointer(MADE), NAMED)));
    let press = |shell: &Shell| {
        let press = BoxInput::Press {
            seen: shell.seen_for_tests(),
            source,
            words: WORDS.into(),
        };
        posted(shell, chat::compose::Input::Box(press))
    };
    let plain = format!("{:?}", press(&typed.shell));
    assert!(
        plain.contains("aim: None"),
        "an unticked press reads nothing"
    );
    typed.tick(now);
    let press = press(&typed.shell);
    let printed = format!("{press:?}");
    assert!(printed.contains("aim: Some"), "{printed}");
    assert!(!printed.contains("73519") && !printed.contains("73523"));

    pointed_by(|| Some((ReleasePointer(PhysicalPoint([5, 6])), DisplayId::new(6))));
    COUNTER.set(BASE + 500);
    typed.take(press, now);
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    let turns = typed.turns();
    let [
        DataToBrain::TextSubmit {
            screen: ScreenChoice::Screen(release),
            ..
        },
    ] = &turns[..]
    else {
        panic!("one pictured turn: {turns:?}");
    };
    assert_eq!(
        (release.pointer, release.display, release.t_qpc),
        (
            ReleasePointer(MADE),
            NAMED,
            u64::try_from(BASE).expect("positive")
        ),
    );
}

/// `input` as the box's mount posts it: a ticked press reads the test's counter and pointer.
fn posted(shell: &Shell, input: chat::compose::Input) -> chat::compose::Input {
    match input {
        chat::compose::Input::Box(input) => {
            chat::compose::Input::Box(input.aimed(shell.counter, POINTED.get()))
        }
        input => input,
    }
}

/// A box's press reads the pointer as `read` from now on.
fn pointed_by(read: Pointed) {
    POINTED.set(read);
}

/// Words too long for a pictured frame are refused before anything is covered. Mutation: read
/// the plain limit before the cover.
#[test]
fn a_pictured_draft_over_its_limit_is_refused_before_any_cover() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let over = "x".repeat(kumochi_protocol::frame::Pipe::Data.max_payload() - 65);
    typed.send_pictured(&over, now);
    assert!(refused_with(&typed.told_box(now), Text::TurnTooLong));
    assert_eq!(exclusions(&mut typed.shell), []);
    assert_eq!(typed.turns(), []);
}

/// The check stands only in the context it was ticked in: a send in the same turn as a target
/// move is refused at the box's permit, never sent plain, and a settle after a move clears the
/// check. Mutation: send a pictured permit whose thread input no longer targets.
#[test]
fn a_moved_target_refuses_a_send_that_saw_the_check_and_a_settle_clears_it() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.tick(now);
    assert!(typed.checked());
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    typed.press(WORDS, now);
    assert!(matches!(
        typed.told_box(now).as_slice(),
        [chat::compose::Told::Box(chat::boxed::BoxTold::Kept {
            text: Text::TurnNotSent,
            ..
        })]
    ));
    assert_eq!(typed.turns(), []);
    typed.tick(now);
    assert!(typed.checked());
    assert!(typed.shell.chat.runs_mut().select_thread(None));
    typed.told_box(now);
    assert!(!typed.checked(), "a settle clears it");
}

/// The brain refusing a pictured turn brings its words home once, through custody, into the field
/// its clear emptied, with the one notice. Mutations: drop the notice; let `Runs` give a claimed
/// turn's words back too.
/// A pictured turn the brain turned down for a reason says that reason beside its words, not that the
/// screen couldn't be included: so too when the reason is that macOS didn't allow the screenshot,
/// and the words are back in the field. Mutation: tell the box the screen's notice whatever the
/// reason.
#[test]
fn a_pictured_turn_refused_for_a_reason_says_the_reason_alone() {
    use chat::boxed::BoxTold;
    use chat::compose::{Said, Told};
    use kumochi_protocol::message::ErrorKey;

    for key in [ErrorKey::ScreenUnavailable, ErrorKey::ScreenNotPermitted] {
        let now = Instant::now();
        let mut typed = typed_ready(now);
        typed.send_pictured(WORDS, now);
        let lease = typed.covered(now);
        watch_started(&mut typed.shell, lease, now);
        drop(typed.told_box(now));
        typed.shell.apply(LinkEvent::TurnRefused {
            generation: 1,
            turn: 1,
            thread: Some(ThreadId(1)),
            reason: Some(key.into()),
        });
        let told = typed.told_box(now);
        let [Told::Box(BoxTold::Write(write))] = &told[..] else {
            panic!("{key:?}: the words alone: {told:?}");
        };
        assert_eq!(write.words.as_str(), WORDS, "{key:?}");
        typed.apply(write, now);
        drop(typed.told_box(now));
        let said = typed.shell.box_says_for_tests().0;
        assert_eq!(said, Some(Said::Error(key)));
    }
}

#[test]
fn a_refused_pictured_turn_gives_its_words_back_with_its_notice() {
    use chat::boxed::BoxTold;

    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    let told = typed.told_box(now);
    assert!(
        matches!(&told[..], [chat::compose::Told::Box(BoxTold::Clear { .. })]),
        "the field is cleared: {told:?}"
    );
    let at = typed.at.expect("the clear applied");
    typed.shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 1,
        thread: Some(ThreadId(1)),
        reason: None,
    });
    let told = typed.told_box(now);
    let [
        chat::compose::Told::Box(BoxTold::Write(refill)),
        chat::compose::Told::Box(BoxTold::Kept {
            text: Text::TypedScreenFailed,
            ..
        }),
    ] = &told[..]
    else {
        panic!("the words back, then the notice: {told:?}");
    };
    assert_eq!((refill.words.as_str(), refill.if_at), (WORDS, Some(at)));
}

/// How the box's field, or the chat it is in, stands when a stopped pictured send's words come home.
#[derive(Clone, Copy, Debug)]
enum Refills {
    /// The field takes them back.
    Taken,
    /// Something was typed since, so they wait behind Restore.
    TypedSince,
    /// The box left it for another conversation, where the check was ticked since.
    Elsewhere,
}

/// Esc, or the box's Stop, after a pictured send was written and before its run is named: the person
/// cancelled, so the words come back with their check and no line, and the next Send takes a fresh
/// lease. The check never comes back to other words. A refusal for the display that crossed the
/// stop changes none of it: the person stopped it. Mutations: say the capture failed; say the
/// words weren't sent; put the check back before the field answers; put it back over one ticked
/// elsewhere; drop it unsaid there; let a crossed refusal's reason speak.
#[test]
fn esc_after_a_pictured_send_went_brings_its_words_and_check_back_quietly() {
    use chat::boxed::{BoxInput, BoxTold};
    use kumochi_protocol::message::ErrorKey;
    use kumochi_shell_core::custody::{Answer, Source};

    for (panel, refills, crossed) in [
        (false, Refills::Taken, None),
        (true, Refills::Taken, None),
        (true, Refills::Taken, Some(ErrorKey::ScreenDisplayChanged)),
        (true, Refills::Taken, Some(ErrorKey::ScreenNotPermitted)),
        (true, Refills::TypedSince, None),
        (true, Refills::Elsewhere, None),
    ] {
        let state = format!("panel: {panel}, {refills:?}, {crossed:?}");
        let now = Instant::now();
        let mut typed = typed_ready(now);
        typed.send_pictured(WORDS, now);
        let first = typed.covered(now);
        watch_started(&mut typed.shell, first, now);
        assert_eq!(typed.turns().len(), 1, "{state}: it went");
        drop(typed.told_box(now));
        if panel {
            assert!(!typed.shell.escape(Panel::Open, now));
        } else {
            typed.ask(typed.shell.stop_for_tests(), now);
        }
        let told = typed.told_box(now);
        assert!(
            told.is_empty(),
            "{state}: the words are still out: {told:?}"
        );
        assert!(!typed.checked(), "{state}: until the brain answers");
        let cancel = ControlToBrain::CancelPictured { through: 1 };
        let told = std::iter::from_fn(|| typed.heard.try_recv().ok());
        assert_eq!(told.filter(|told| *told == cancel).count(), 1, "{state}");
        if let Refills::Elsewhere = refills {
            let source = typed.at.expect("the clear applied");
            let words = String::new().into();
            let leave = BoxInput::Leave { source, words };
            typed.ask(chat::compose::Input::Box(leave), now);
            assert!(typed.shell.chat.runs_mut().select_thread(None));
            drop(typed.told_box(now));
            typed.tick(now);
            assert!(typed.checked(), "{state}: ticked in the other chat");
        }
        typed.shell.apply(LinkEvent::CaptureDone {
            generation: 1,
            capture_for: CaptureFor::Turn(1),
        });
        typed.shell.apply(LinkEvent::TurnRefused {
            generation: 1,
            turn: 1,
            thread: Some(ThreadId(1)),
            reason: crossed.map(Into::into),
        });
        let told = typed.told_box(now);
        match (refills, &told[..]) {
            (Refills::Elsewhere, []) => {}
            (
                Refills::Taken | Refills::TypedSince,
                [chat::compose::Told::Box(BoxTold::Write(refill))],
            ) => {
                assert_eq!(refill.words.as_str(), WORDS, "{state}");
                assert!(!typed.checked(), "{state}: until the field answers");
                if let Refills::Taken = refills {
                    typed.apply(refill, now);
                } else {
                    let at = typed.at.expect("the clear applied");
                    let id = refill.id;
                    let answer = Answer::Declined(Source { edits: 1, ..at });
                    let answered = chat::compose::Input::Box(BoxInput::Answered { id, answer });
                    typed.ask(answered, now);
                }
            }
            _ => panic!("{state}: the words and nothing else: {told:?}"),
        }
        let told = typed.told_box(now);
        assert!(told.is_empty(), "{state}: {told:?}");
        let shown = (typed.shell.composer_for_tests()).expect("the box shows");
        let screen = shown.screen.expect("the button shows");
        match refills {
            Refills::Taken => {
                assert!(typed.checked() && screen.included.is_some(), "{state}");
                assert_eq!((shown.given_back, screen.gone), (None, None), "{state}");
            }
            Refills::TypedSince => {
                assert!(!typed.checked() && shown.held.is_some(), "{state}");
                assert_eq!(screen.gone, Some(Text::TypedScreenRemoved), "{state}");
                continue;
            }
            Refills::Elsewhere => {
                assert!(screen.included.is_some(), "{state}: its own check stays");
                assert_eq!(screen.gone, None, "{state}: this message lost nothing");
                assert!(typed.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
                let back = typed.screen(now).expect("the button shows");
                assert_eq!(back.included, None, "{state}");
                assert_eq!(back.gone, Some(Text::TypedScreenRemoved), "{state}");
                continue;
            }
        }
        goes_again(&mut typed, first, &state, now);
    }
}

/// An image attached, or a file window opened, after Esc on a pictured send and before its words come
/// home keeps the one picture a message carries: the screen's check stays off and its line says so.
/// Mutation: put the check back beside either.
#[test]
fn a_stopped_sends_check_never_comes_back_beside_an_image() {
    use chat::boxed::BoxTold;
    use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient};
    use kumochi_shell_core::attach::{Press, sealed_for_tests};
    use kumochi_shell_core::custody::SlotKey;

    for picking in [false, true] {
        let now = Instant::now();
        let mut typed = typed_ready(now);
        typed.shell.offer_images_for_tests();
        typed.send_pictured(WORDS, now);
        let lease = typed.covered(now);
        watch_started(&mut typed.shell, lease, now);
        assert_eq!(typed.turns().len(), 1, "picking: {picking}: it went");
        drop(typed.told_box(now));
        assert!(!typed.shell.escape(Panel::Open, now));
        let to = ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: ModelSlug::new("gpt-a").expect("slug"),
        };
        if picking {
            let _ = typed.shell.pick_for_tests(SlotKey::Kumo, &to);
        } else {
            let image = Some(Ok(sealed_for_tests()));
            typed.shell.attach_for_tests(SlotKey::Kumo, &to, image);
        }
        typed.shell.apply(LinkEvent::TurnRefused {
            generation: 1,
            turn: 1,
            thread: Some(ThreadId(1)),
            reason: None,
        });
        let told = typed.told_box(now);
        let [chat::compose::Told::Box(BoxTold::Write(refill))] = &told[..] else {
            panic!("picking: {picking}: the words alone: {told:?}");
        };
        typed.apply(refill, now);
        let shown = typed.screen(now).expect("the button shows");
        assert_eq!(shown.included, None, "picking: {picking}: one picture");
        assert_eq!(shown.gone, Some(Text::TypedScreenRemoved));
        assert_eq!(typed.shell.picking_image(), picking);
        assert_ne!(typed.shell.attached_for_tests(SlotKey::Kumo), Press::Plain);
    }
}

/// Words of a pictured send the person stopped that wait for an Erase the brain then refuses come back
/// without their check, and the box says the screen came off. Erased, or lost before its answer, nothing
/// comes back and nothing is said. Mutations: say nothing of the check; tick it again.
#[test]
fn a_stopped_sends_words_back_after_a_refused_erase_say_the_screen_came_off() {
    use chat::boxed::BoxTold;
    use kumochi_protocol::message::EraseState;
    use kumochi_shell_core::key_paste::KeyPaste;
    use kumochi_shell_core::runs::Models;

    for answer in [Some(EraseState::Busy), None] {
        let now = Instant::now();
        let mut typed = typed_ready(now);
        typed.send_pictured(WORDS, now);
        let lease = typed.covered(now);
        watch_started(&mut typed.shell, lease, now);
        assert_eq!(typed.turns().len(), 1, "{answer:?}: it went");
        drop(typed.told_box(now));
        assert!(!typed.shell.escape(Panel::Open, now));
        let asked = (typed.shell.chat.runs_mut())
            .confirm_erase(Models::Keep, &KeyPaste::default(), |_| true)
            .is_ok();
        assert!(asked, "{answer:?}");
        typed.shell.apply(LinkEvent::TurnRefused {
            generation: 1,
            turn: 1,
            thread: Some(ThreadId(1)),
            reason: None,
        });
        let told = typed.told_box(now);
        assert!(told.is_empty(), "{answer:?}: they wait: {told:?}");
        let Some(state) = answer else {
            (typed.shell).apply(LinkEvent::State(LinkState::Reconnecting));
            let told = typed.told_box(now);
            assert!(told.is_empty(), "nothing comes back: {told:?}");
            continue;
        };
        typed.shell.apply(LinkEvent::ProfileErase {
            generation: 1,
            request: Some(1),
            state,
            maintenance: false,
        });
        // The chat left while the erase was unanswered; it shows again.
        let enter = NativeEvent::Chat(typed.visit.clone(), chat::Input::Enter);
        assert!(typed.shell.native(enter, now).is_none());
        let told = typed.told_box(now);
        let [chat::compose::Told::Box(BoxTold::Write(refill))] = &told[..] else {
            panic!("the words alone: {told:?}");
        };
        assert_eq!(refill.words.as_str(), WORDS);
        typed.apply(refill, now);
        let shown = typed.screen(now).expect("the button shows");
        assert_eq!(shown.included, None, "never ticked by itself");
        assert_eq!(shown.gone, Some(Text::TypedScreenRemoved));
    }
}

/// The words and check a stopped send gave back go as the next turn, under a lease that isn't `first`.
fn goes_again(typed: &mut Typed, first: LeaseGeneration, state: &str, now: Instant) {
    restored(typed, now);
    typed.shell.owed.clear();
    typed.press(WORDS, now);
    let second = typed.covered(now);
    assert_ne!(second, first, "{state}: a fresh lease");
    watch_started(&mut typed.shell, second, now);
    let turns = typed.turns();
    assert!(
        matches!(
            &turns[..],
            [DataToBrain::TextSubmit { turn: 2, screen: ScreenChoice::Screen(release), text, .. }]
                if text == WORDS && release.lease == second
        ),
        "{state}: {turns:?}"
    );
}

/// A ticked press that waits for the pair's registration resumes when the pair is ready; a settle
/// that dropped the check meanwhile makes the resume `Changed`, never a plain send. Mutation:
/// let custody decide a pictured intent resumed plain as a fresh plain press.
#[test]
fn a_resume_that_lost_its_check_is_never_plain() {
    use chat::boxed::{BoxInput, BoxTold};

    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.tick(now);
    assert!(typed.checked());
    let registering = |shell: &Shell, pair| {
        (shell.link.output()).speech_for_tests(|speech| speech.registering = pair);
    };
    registering(&typed.shell, Some(1));
    typed.press(WORDS, now);
    assert!(typed.told_box(now).is_empty(), "the press waits");
    typed.shell.counter = None;
    drop(typed.told_box(now));
    assert!(!typed.checked(), "the settle dropped the check");
    registering(&typed.shell, None);
    let _ = typed.shell.apply(LinkEvent::TextReady { generation: 1 });
    let mut told = typed.told_box(now);
    let (Some(chat::compose::Told::Box(BoxTold::Resume(ticket))), []) = (told.pop(), &told[..])
    else {
        panic!("the pressing box resumes");
    };
    let source = typed.at.expect("the press's source");
    let resume = BoxInput::Resume {
        source,
        ticket,
        words: WORDS.into(),
    };
    typed.ask(chat::compose::Input::Box(resume), now);
    assert!(matches!(
        typed.told_box(now).as_slice(),
        [chat::compose::Told::Box(BoxTold::Kept {
            text: Text::TurnNotSent,
            ..
        })]
    ));
    assert_eq!(typed.turns(), []);
}

/// Run 7's ended tail speaks on pair 1 and keeps a typed turn out while `block` is `Speech`; once it
/// is `Open` the pair takes turns.
fn speech_keeps_out(shell: &Shell, block: TurnBlock, now: Instant) {
    let speaking = matches!(block, TurnBlock::Speech);
    shell.link.output().speech_for_tests(|speech| {
        if speaking {
            speech.lease = Some((1, RunId(7), now + Duration::from_secs(600)));
        }
        speech.pair = Some(PairForTests {
            session: 1,
            block,
            active: speaking.then_some(ActiveRun::Ended(RunId(7))),
            ready: !speaking,
            turns: !speaking,
        });
    });
    let session = shell.session.as_ref().expect("connected");
    session.present_for_tests(speaking.then_some(RunId(7)));
}

/// A ticked send pressed over Kumo's speech waits for the pair; once a settle drops its check
/// meanwhile, it comes back refused, never sent plain: nothing goes, the notice shows and the
/// words stay, and the next Enter sends. A tick with no offer to tick it under doesn't undo the
/// drop. Mutations: give a deferred send back whatever the check; let a tick with no offer clear
/// the drop.
#[test]
fn a_deferred_send_whose_check_was_dropped_comes_back_refused() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.tick(now);
    speech_keeps_out(&typed.shell, TurnBlock::Speech, now);
    typed.press(WORDS, now);
    assert!(typed.told_box(now).is_empty(), "the words wait in the box");
    assert!(typed.checked(), "still ticked while they wait");
    typed.shell.counter = None;
    assert!(typed.told_box(now).is_empty(), "nothing told yet");
    assert!(!typed.checked(), "the settle dropped it");
    typed.tick(now);
    assert!(!typed.checked(), "no offer to tick it under");
    speech_keeps_out(&typed.shell, TurnBlock::Open, now);
    assert!(
        typed
            .shell
            .native(NativeEvent::Tick, now + RECHECK)
            .is_none()
    );
    assert!(refused_with(&typed.told_box(now), Text::TypedScreenFailed));
    assert_eq!(typed.turns(), []);
    typed.press(WORDS, now + RECHECK);
    assert_eq!(typed.turns().len(), 1, "the next Enter sends");
}

/// A plain turn's refusal after a pictured one went shows no screen notice. Mutation: any refusal
/// takes the pictured turn's notice.
#[test]
fn a_plain_refusal_after_a_pictured_send_shows_no_screen_notice() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    // The pictured turn's run is named, so the slot takes another press.
    typed.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(4),
        thread: ThreadId(1),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    drop(typed.told_box(now));
    typed.press("plain words", now);
    assert_eq!(typed.turns().len(), 2);
    typed.told_box(now);
    typed.shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn: 2,
        thread: Some(ThreadId(1)),
        reason: None,
    });
    let told = typed.told_box(now);
    let [chat::compose::Told::Box(chat::boxed::BoxTold::Write(refill))] = &told[..] else {
        panic!("only the plain words come back, with no screen notice: {told:?}");
    };
    assert_eq!(
        (refill.words.as_str(), refill.if_at),
        ("plain words", typed.at)
    );
}

/// N2: a ticked press over speech is checked against the pictured frame before it cuts: one byte
/// over the pictured limit (though within the plain one) is kept too long and stops no speech,
/// and at the limit it cuts and waits. Mutation: check the plain frame.
#[test]
fn a_ticked_press_over_speech_reads_the_pictured_limit_before_it_cuts() {
    let limit = kumochi_protocol::frame::Pipe::Data.max_payload() - 143;
    for (len, cuts) in [(limit + 1, false), (limit, true)] {
        let now = Instant::now();
        let (mut typed, source) = ticked_box(now);
        speech_keeps_out(&typed.shell, TurnBlock::Speech, now);
        let words = "x".repeat(len);
        let press = chat::boxed::BoxInput::Press {
            seen: typed.shell.seen_for_tests(),
            source,
            words,
        };
        typed.ask(chat::compose::Input::Box(press), now);
        let stops = (typed.shell.link.output())
            .speech_for_tests(|speech| std::mem::take(&mut speech.stops));
        let cut = if cuts { vec![(RunId(7), true)] } else { vec![] };
        assert_eq!(stops, cut, "{len}");
        let told = typed.told_box(now);
        if cuts {
            assert!(told.is_empty(), "{len}: it waits: {told:?}");
        } else {
            assert!(refused_with(&told, Text::TurnTooLong), "{len}: {told:?}");
        }
        assert_eq!(typed.turns(), []);
    }
}

/// While a pictured send is covered its permit reserves the slot: a second press there is busy to
/// custody itself, not only to the cover's guard. Mutation: give the permit back at the cover.
#[test]
fn a_covered_pictured_send_holds_its_slot() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    assert!(typed.shell.covering());
    drop(typed.told_box(now));
    let at = typed.at.expect("pressed");
    let source = kumochi_shell_core::custody::Source {
        edits: at.edits + 1,
        ..at
    };
    let words = "more".into();
    let press = chat::compose::Input::Box(chat::boxed::BoxInput::Press {
        seen: typed.shell.seen_for_tests(),
        source,
        words,
    });
    let event = NativeEvent::Compose(typed.visit.clone(), press);
    typed
        .shell
        .without_cover_for_tests(|shell| assert!(shell.native(event, now).is_none()));
    assert!(refused_with(&typed.told_box(now), Text::TurnBusy));
    assert_eq!(typed.turns(), []);
}

/// A box that leaves while its pictured send is covered parks its words with custody; once the
/// send goes, a fresh box on the slot shows nothing of them. Mutation: claim nothing at the write.
#[test]
fn a_box_gone_mid_cover_comes_back_without_the_sent_words() {
    use chat::boxed::{BoxInput, BoxTold};
    use kumochi_shell_core::custody::{EditorId, Entered, SlotKey};

    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    let source = typed.at.expect("pressed");
    let words = WORDS.into();
    typed.ask(
        chat::compose::Input::Box(BoxInput::Leave { source, words }),
        now,
    );
    let lease = typed.covered(now);
    watch_started(&mut typed.shell, lease, now);
    assert_eq!(typed.turns().len(), 1, "the send goes");
    drop(typed.told_box(now));
    let pane = typed.shell.chat.box_pane_for_tests();
    let enter = BoxInput::Enter {
        editor: EditorId(2),
        slot: SlotKey::Kumo,
        pane,
    };
    typed.ask(chat::compose::Input::Box(enter), now);
    let told = typed.told_box(now);
    let [
        chat::compose::Told::Box(BoxTold::Entered {
            entered: Entered::Took { write, .. },
            ..
        }),
    ] = &told[..]
    else {
        panic!("a fresh box takes the slot: {told:?}");
    };
    assert_eq!(write.words.as_str(), "");
}

/// How a pictured send's context ends while it is covered.
#[derive(Clone, Copy, Debug)]
enum CoverEnds {
    /// The chat visit it was pressed on ends.
    Visit,
    /// Its pair is lost.
    Pair,
}

/// A pictured send whose visit ends or whose pair is lost while it is covered is refused at the
/// pump's next settle: the cover goes, the lease goes back and the box is told once; the watch's
/// late start then writes nothing and tells nothing more. Once the visit is back, the slot takes a
/// plain send. Mutations: drop the visit from `screen_settle`'s cover check; drop the pair from it
/// and the watch's exit's refusal of a typed cover together (each alone ends the cover).
#[test]
fn a_pictured_send_whose_visit_or_pair_ends_while_covered_is_refused_once() {
    for ends in [CoverEnds::Visit, CoverEnds::Pair] {
        let now = Instant::now();
        let mut typed = typed_ready(now);
        typed.send_pictured(WORDS, now);
        let lease = typed.covered(now);
        match ends {
            CoverEnds::Visit => {
                let left = NativeEvent::Chat(typed.visit.clone(), chat::Input::Leave);
                assert!(typed.shell.native(left, now).is_none());
            }
            CoverEnds::Pair => {
                typed.shell.apply(LinkEvent::State(LinkState::Reconnecting));
            }
        }
        let told = typed.told_box(now);
        assert!(
            !typed.shell.covering(),
            "{ends:?}: the settle ends the cover"
        );
        assert!(given_back(&typed.shell), "{ends:?}");
        assert!(
            refused_with(&told, Text::TypedScreenFailed),
            "{ends:?}: {told:?}"
        );
        watch_started(&mut typed.shell, lease, now);
        assert_eq!(typed.turns(), [], "{ends:?}");
        let told = typed.told_box(now);
        assert!(told.is_empty(), "{ends:?}: told once: {told:?}");
        if let CoverEnds::Visit = ends {
            let enter = NativeEvent::Chat(typed.visit.clone(), chat::Input::Enter);
            assert!(typed.shell.native(enter, now).is_none());
            typed.untick(now);
            typed.press(WORDS, now);
            assert_eq!(typed.turns().len(), 1, "the slot takes a plain send");
        }
    }
}

/// H2: a Stop pressed before a pictured send leaves that send's cover alone when it is delivered:
/// the send still covers, its lease kept. Control: a Stop pressed while it covers gives it back.
#[test]
fn a_stale_stop_leaves_a_later_cover() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    let stale = typed.shell.stop_for_tests();
    typed.send_pictured(WORDS, now);
    assert!(typed.shell.covering(), "the pictured send covers");
    typed.ask(stale, now);
    assert!(typed.shell.covering(), "the later send still covers");
    assert_ne!(
        typed.shell.capture.stand(),
        Stand::Idle,
        "its lease is kept"
    );
}

/// Esc gives a covered send's lease back, and once its restores are all in, the same press with
/// the check still ticked covers again. Mutation: drop the check from Esc's give-back.
#[test]
fn a_ticked_press_after_esc_covers_again_once_restored() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    let excludes = snapshots(&mut typed.shell, now);
    land(&mut typed.shell, excludes, now);
    let exclude = drawing_exclude(&typed.stage);
    typed.ask(typed.shell.stop_for_tests(), now);
    drawing_excluded(&mut typed.shell, &typed.stage, exclude, now);
    let told = typed.told_box(now);
    assert!(told.is_empty(), "{told:?}");
    restored(&mut typed, now);
    assert_eq!(typed.shell.capture.stand(), Stand::Idle);
    assert!(typed.checked());
    let source = typed.at.expect("pressed");
    let words = WORDS.into();
    let again = chat::boxed::BoxInput::Press {
        seen: typed.shell.seen_for_tests(),
        source,
        words,
    };
    typed.ask(chat::compose::Input::Box(again), now);
    assert!(typed.shell.covering(), "{:?}", typed.told_box(now));
}

/// A Stop that arrives again after its cover ended and the same press covered once more is for
/// the first press only: the second cover stays, its lease kept. Mutation: match the cover by its
/// pair alone.
#[test]
fn a_duplicate_stop_leaves_the_cover_pressed_again() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    let excludes = snapshots(&mut typed.shell, now);
    land(&mut typed.shell, excludes, now);
    let exclude = drawing_exclude(&typed.stage);
    let chat::compose::Input::Stop(first) = typed.shell.stop_for_tests() else {
        unreachable!("a stop")
    };
    typed.ask(chat::compose::Input::Stop(first), now);
    drawing_excluded(&mut typed.shell, &typed.stage, exclude, now);
    restored(&mut typed, now);
    assert_eq!(typed.shell.capture.stand(), Stand::Idle);
    let source = typed.at.expect("pressed");
    let words = WORDS.into();
    let again = chat::boxed::BoxInput::Press {
        seen: typed.shell.seen_for_tests(),
        source,
        words,
    };
    typed.ask(chat::compose::Input::Box(again), now);
    assert!(typed.shell.covering(), "the press covers again");
    let chat::compose::Input::Stop(second) = typed.shell.stop_for_tests() else {
        unreachable!("a stop")
    };
    assert_ne!(first.cover, second.cover, "{first:?} {second:?}");
    typed.ask(chat::compose::Input::Stop(first), now);
    assert!(typed.shell.covering(), "the second cover stays");
    assert_ne!(
        typed.shell.capture.stand(),
        Stand::Idle,
        "its lease is kept"
    );
}

#[test]
fn replaying_a_cover_stop_never_stops_the_run_beside_it() {
    let now = Instant::now();
    let mut typed = typed_ready(now);
    typed.send_pictured(WORDS, now);
    let run = RunId(5);
    typed.shell.apply(LinkEvent::RunState {
        generation: 1,
        run,
        thread: ThreadId(1),
        phase: Phase::Thinking,
        error: None,
        origin: None,
    });
    typed.shell.chat_settle(now);
    let stop = typed
        .shell
        .composer_for_tests()
        .expect("open chat")
        .stop
        .expect("working");
    assert_eq!(stop.run, Some(run));
    assert!(stop.cover.is_some(), "the press names the cover");
    for delivery in 1..=2 {
        typed.ask(chat::compose::Input::Stop(stop), now);
        assert!(!typed.shell.covering());
        assert_eq!(
            typed.shell.chat.runs().stoppable(),
            Some(run),
            "delivery {delivery}"
        );
    }
}

/// A pending ask belongs to the chat it was asked for. A standing broadcast cannot settle it,
/// and neither can its ordered answer once the selection has left that chat and come back,
/// with the chat's model answer read again in between, before that answer arrives.
/// Mutation: observe the target only when an answer arrives, never when the selection changes.
#[test]
fn a_selection_away_and_back_drains_a_pending_ask_before_its_late_answer() {
    use kumochi_protocol::message::ScreenRecipient;

    let now = Instant::now();
    let (mut shell, _stage, heard) = unread(now);
    let model = twin();
    let choice = ModelChoice {
        model: model.slug.clone(),
        ..sol()
    };
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice.clone()), now);
    {
        let target = shell.chat.runs().screen_request_target(&shell.prefs);
        shell.chat.runs_mut().screen_ask(target, now, |ask| {
            assert_eq!(
                ask,
                ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
                    connection: ConnectionKind::ChatGpt,
                    slug: model.slug.clone(),
                }))
            );
            true
        });
    }
    let state = ScreenHolds::On {
        model: model.display_name,
        connection: ConnectionKind::ChatGpt,
        slug: model.slug,
        revision: NoticeRevision::FIRST,
    };
    batch(
        &mut shell,
        [LinkEvent::ScreenHolds {
            generation: 1,
            state: state.clone(),
        }],
    );
    assert!(
        notice_is(&shell, ScreenNotice::NotReady),
        "a standing broadcast settles no pending ask"
    );
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice), now);
    let target = shell.chat.runs().screen_request_target(&shell.prefs);
    shell.chat.runs_mut().screen_answered(1, target, state, now);
    shell.hold_screen_changed();
    {
        let runs = shell.chat.runs();
        assert_eq!(
            runs.screen_notice(runs.screen_target(&shell.prefs)),
            ScreenNotice::NotReady,
            "the answer from before A→B→A settled the ask"
        );
    }
}

/// The pump asks for the shown chat's own model once its choice is read, and only this pair's
/// ordered answer publishes the offer: a standing broadcast of the same state settles nothing,
/// and neither does another pair's reply. Mutation: skip the ask in `model_settle`.
#[test]
fn the_pump_asks_for_an_own_models_offer_and_only_this_pairs_ordered_answer_publishes_it() {
    use kumochi_protocol::message::ScreenRecipient;

    let now = Instant::now();
    let (mut shell, stage, heard) = unread(now);
    let model = twin();
    let choice = ModelChoice {
        model: model.slug.clone(),
        ..sol()
    };
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice), now);
    shell.chat_settle(now);
    let asked: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|sent| matches!(sent, ControlToBrain::ScreenOfferFor(_)))
        .collect();
    assert_eq!(
        asked,
        [ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: model.slug.clone(),
        }))],
        "the ask names the chat's own model"
    );
    let revision = NoticeRevision::FIRST.next();
    let answered = ScreenHolds::On {
        model: model.display_name.clone(),
        connection: ConnectionKind::ChatGpt,
        slug: model.slug.clone(),
        revision,
    };
    batch(
        &mut shell,
        [LinkEvent::ScreenHolds {
            generation: 1,
            state: answered.clone(),
        }],
    );
    assert!(
        notice_is(&shell, ScreenNotice::NotReady),
        "a standing broadcast is not the ask's answer"
    );
    batch(
        &mut shell,
        [LinkEvent::ScreenOfferAnswered {
            generation: 2,
            state: answered.clone(),
        }],
    );
    assert!(
        notice_is(&shell, ScreenNotice::NotReady),
        "another pair's reply is stale"
    );
    batch(
        &mut shell,
        [LinkEvent::ScreenOfferAnswered {
            generation: 1,
            state: answered,
        }],
    );
    assert!(notice_is(&shell, ScreenNotice::On(&model.display_name)));
    assert!(shell.current_offer().is_some());
    let _ = screen_hold(&mut shell, &stage, now);
    let shows = std::iter::from_fn(|| heard.try_recv().ok()).any(|sent| {
        matches!(
            sent,
            ControlToBrain::ScreenHoldRecognized {
                gesture: G1,
                notice: Some(seen),
                ..
            } if seen == revision
        )
    });
    assert!(shows, "the hold releases under the answered offer");
}

/// Each chat's answer stays its own: a chat whose own model can't see names that model and
/// offers nothing, while the default chat keeps its own `On`. A return to the blind chat asks
/// again instead of reviving the old refusal. Mutation: match an answer by display name only.
#[test]
fn a_blind_chats_answer_never_stands_for_the_default_chats() {
    let now = Instant::now();
    let (mut shell, _stage, heard) = unread(now);
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    assert!(shell.current_offer().is_some(), "the default is on");
    let model = twin();
    let choice = ModelChoice {
        model: model.slug.clone(),
        ..sol()
    };
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice.clone()), now);
    shell.chat_settle(now);
    let asked: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|sent| matches!(sent, ControlToBrain::ScreenOfferFor(_)))
        .collect();
    assert_eq!(
        asked,
        [ControlToBrain::ScreenOfferFor(Some(
            kumochi_protocol::message::ScreenRecipient {
                connection: choice.connection,
                slug: choice.model.clone(),
            }
        ))],
        "the task's own model is asked about"
    );
    batch(
        &mut shell,
        [LinkEvent::ScreenOfferAnswered {
            generation: 1,
            state: ScreenHolds::Off(ScreenOff::ModelCantSee),
        }],
    );
    assert!(
        notice_is(&shell, ScreenNotice::ModelCantSee(&model.display_name)),
        "the refusal names the chat's model"
    );
    assert_eq!(shell.current_offer(), None, "a blind chat offers nothing");
    shell.chat.runs_mut().back_to_kumo();
    answer_choice(&mut shell, &heard, SavedChoice::Inherit, now);
    shell.chat_settle(now);
    batch(
        &mut shell,
        [LinkEvent::ScreenOfferAnswered {
            generation: 1,
            state: on(),
        }],
    );
    assert!(
        shell.current_offer().is_some(),
        "the default's own answer is back"
    );
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice), now);
    shell.chat_settle(now);
    let asked: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|sent| matches!(sent, ControlToBrain::ScreenOfferFor(_)))
        .collect();
    assert_eq!(asked.len(), 1, "the return asks again: {asked:?}");
}

/// A committed model change and its return inside one batch never restores a hold's release:
/// the first move withdraws the answer, and the return can only ask again.
#[test]
fn a_model_move_and_return_inside_one_batch_never_restores_a_holds_release() {
    let now = Instant::now();
    let (mut shell, stage, heard) = screen_ready(now);
    let model = twin();
    let choice = ModelChoice {
        model: model.slug.clone(),
        ..sol()
    };
    let generation = shell.session.as_ref().expect("connected").generation();
    let thread = shell.chat.runs().thread().expect("a chat");
    let set = |shell: &mut Shell, next: ModelChoice| {
        let write = shell
            .chat
            .runs_mut()
            .set_model(Some(next.clone()), now)
            .expect("a write over a settled choice");
        let ControlToBrain::ThreadOp(ThreadOp::SetModel { request, .. }) = write else {
            unreachable!("set_model writes")
        };
        ControlToShell::ThreadModelSet {
            request,
            thread,
            result: ChoiceRead::Found {
                choice: SavedChoice::Chosen(next),
                revision: ChoiceRev(1),
            },
        }
    };
    let first = set(&mut shell, choice.clone());
    shell.chat.runs_mut().apply_model(&first, now);
    shell.screen_moved();
    shell.chat_settle(now);
    let ask = std::iter::from_fn(|| heard.try_recv().ok())
        .find(|sent| matches!(sent, ControlToBrain::ScreenOfferFor(_)));
    assert!(ask.is_some(), "the own model is asked about");
    let revision = NoticeRevision::FIRST.next();
    batch(
        &mut shell,
        [LinkEvent::ScreenOfferAnswered {
            generation,
            state: ScreenHolds::On {
                model: model.display_name.clone(),
                connection: ConnectionKind::ChatGpt,
                slug: model.slug,
                revision,
            },
        }],
    );
    let (join, _) = screen_hold(&mut shell, &stage, now);
    // One batch: away to the default, then back to the chat's own model.
    let away = set(
        &mut shell,
        ModelChoice {
            model: luna().slug,
            ..sol()
        },
    );
    shell.chat.runs_mut().apply_model(&away, now);
    shell.screen_moved();
    let back = set(&mut shell, choice);
    shell.chat.runs_mut().apply_model(&back, now);
    shell.screen_moved();
    shell.screen_settled();
    release(&mut shell, ACROSS, now);
    assert!(
        exclusions(&mut shell).is_empty(),
        "observing each event keeps the hold voice only"
    );
    receipt(&mut shell, join, now);
}

/// A screen request's deadline is a pump wake too, whether the queue took it or refused it:
/// with no other event, the pump is posted a `Wake` at `Runs::screen_ask_due`.
/// Mutation: schedule only `Runs::model_due`.
#[test]
fn a_screen_request_wakes_the_pump_at_its_deadline() {
    for queued in [true, false] {
        let now = Instant::now();
        let (mut shell, _stage, _heard) = screen_ready(now);
        let choice = ModelChoice {
            model: twin().slug,
            ..sol()
        };
        let thread = shell.chat.runs().thread().expect("a chat");
        let write = shell
            .chat
            .runs_mut()
            .set_model(Some(choice.clone()), now)
            .expect("a write");
        let ControlToBrain::ThreadOp(ThreadOp::SetModel { request, .. }) = write else {
            unreachable!("set_model writes")
        };
        batch(
            &mut shell,
            [LinkEvent::ModelChoice {
                generation: 1,
                reply: ControlToShell::ThreadModelSet {
                    request,
                    thread,
                    result: ChoiceRead::Found {
                        choice: SavedChoice::Chosen(choice),
                        revision: ChoiceRev(1),
                    },
                },
            }],
        );
        let later = now + Duration::from_secs(1);
        let target = shell.chat.runs().screen_request_target(&shell.prefs);
        shell.chat.runs_mut().screen_ask(target, later, |_| queued);
        let due = shell.chat.runs().screen_ask_due().expect("an ask deadline");
        shell.chat_settle(later);
        assert!(
            shell
                .owed
                .iter()
                .any(|owed| matches!(owed, Owed::Next(Next::Wake(at)) if *at == due)),
            "woken at the ask's deadline, queued={queued}"
        );
    }
}

/// A chat's own model that the catalog can't name yet leaves its request owed; a catalog that
/// arrives later moves the target, so the pump asks exactly once more. Mutation: observe a
/// settings or catalog change without counting it as a move.
#[test]
fn a_late_catalog_entry_asks_the_own_model_once_more() {
    use kumochi_protocol::message::ScreenRecipient;

    let now = Instant::now();
    let (mut shell, _stage, heard) = screen_ready(now);
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    let nova = ModelInfo {
        slug: ModelSlug::new("gpt-6-nova").expect("valid"),
        display_name: ModelName::new("GPT-6 Nova").expect("valid"),
        supported_efforts: None,
    };
    let choice = ModelChoice {
        model: nova.slug.clone(),
        effort: Effort::Low,
        connection: ConnectionKind::ChatGpt,
    };
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice), now);
    shell.chat_settle(now);
    let asks = |heard: &Receiver<ControlToBrain>| {
        std::iter::from_fn(|| heard.try_recv().ok())
            .filter(|sent| matches!(sent, ControlToBrain::ScreenOfferFor(_)))
            .collect::<Vec<_>>()
    };
    assert_eq!(asks(&heard), [], "the catalog can't name it yet");
    // The catalog arrives late, through the pump's own settle.
    let (links, link_events) = async_channel::unbounded();
    let (natives, native_events) = async_channel::unbounded();
    let post = |_next| {};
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
        let _ = &natives;
    };
    assert!(
        links
            .try_send(LinkEvent::Data {
                generation: 1,
                message: DataToShell::Models {
                    connection: ConnectionKind::ChatGpt,
                    models: vec![luna(), twin(), nova],
                    images: None,
                },
                bytes: 0,
            })
            .is_ok()
    );
    turn();
    assert_eq!(
        asks(&heard),
        [ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: ModelSlug::new("gpt-6-nova").expect("valid"),
        }))],
        "exactly one fresh ask"
    );
}

/// A spoken-replies view can move the default too, and with it the request target: a chat
/// pinned to the old default becomes an own model, so its ask goes out. Mutation: recheck only
/// on the `Settings` event.
#[test]
fn a_spoken_replies_default_moves_the_request_target_too() {
    use kumochi_protocol::message::ScreenRecipient;

    let now = Instant::now();
    let (mut shell, _stage, heard) = screen_ready(now);
    let model = twin();
    batch(&mut shell, defaulted(1, &model));
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    let choice = ModelChoice {
        model: model.slug.clone(),
        effort: Effort::Low,
        connection: ConnectionKind::ChatGpt,
    };
    answer_choice(&mut shell, &heard, SavedChoice::Chosen(choice), now);
    shell.chat_settle(now);
    let asks = |heard: &Receiver<ControlToBrain>| {
        std::iter::from_fn(|| heard.try_recv().ok())
            .filter(|sent| matches!(sent, ControlToBrain::ScreenOfferFor(_)))
            .collect::<Vec<_>>()
    };
    assert_eq!(asks(&heard), [], "the default's own offer stands");
    let [settings, _] = defaulted(1, &luna());
    let LinkEvent::Settings { view, .. } = settings else {
        unreachable!("defaulted gives settings")
    };
    let (links, link_events) = async_channel::unbounded();
    let (natives, native_events) = async_channel::unbounded();
    let post = |_next| {};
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
        let _ = &natives;
    };
    assert!(
        links
            .try_send(LinkEvent::SpokenRepliesDefaulted {
                generation: 1,
                view
            })
            .is_ok()
    );
    turn();
    assert_eq!(
        asks(&heard),
        [ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: model.slug,
        }))],
        "the chat's own model is asked after the default moved"
    );
}

/// A control read the full queue refused is retried at its deadline: the pump posts a `Wake`
/// at `MODEL_READ_RETRY` with no other event. Mutation: leave the retry deadline unset.
#[test]
fn a_refused_read_wakes_the_pump_at_its_retry() {
    let now = Instant::now();
    let (mut shell, _stage, _heard) = unread(now);
    let heard = shell.link.record_controls_bounded();
    let sent = {
        let session = shell.session.as_ref().expect("connected");
        let mut sent = 0;
        while shell.link.try_send_read(
            session,
            ControlToBrain::ReadModel {
                request: 1,
                thread: ThreadId(1),
            },
        ) {
            sent += 1;
        }
        sent
    };
    assert!(sent > 0, "the queue filled");
    let wake = Cell::new(None);
    let count = Cell::new(0u32);
    let post = |next| {
        if let Next::Wake(at) = next {
            count.set(count.get() + 1);
            wake.set(Some(at));
        }
    };
    let (links, link_events) = async_channel::unbounded();
    let (natives, native_events) = async_channel::unbounded();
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
        let _ = (&links, &natives, &heard);
    };
    let before = Instant::now();
    turn();
    let after = Instant::now();
    assert_eq!(count.get(), 1, "one wake for the retry");
    let at = wake.get().expect("a wake");
    assert!(
        before + MODEL_READ_RETRY <= at && at <= after + MODEL_READ_RETRY,
        "at the retry deadline, not now: {at:?}"
    );
}

/// A live hold says on the peek's second line, over two lines, why its screen isn't in it: from its
/// start for a model that can't see, and once the brain says so for the rest. It stays as the
/// answer starts, which can be at once. Mutations: drop the brain's word; keep a reason to one
/// line; let it go with the hold.
#[test]
fn a_live_hold_says_on_the_peek_why_its_screen_was_left_out() {
    let second = |shell: &mut Shell| {
        (shell.owed.drain(..))
            .filter_map(|owed| match owed {
                Owed::Next(Next::PeekCopy(copy)) => Some((copy.second, copy.notice)),
                _ => None,
            })
            .next_back()
    };
    let now = Instant::now();
    let (mut shell, _stage, _heard) = screen_ready(now);
    batch(
        &mut shell,
        [LinkEvent::ScreenHolds {
            generation: 1,
            state: ScreenHolds::Off(ScreenOff::ModelCantSee),
        }],
    );
    esc_held(&mut shell);
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, Some(ReleasePointer(ORIGIN)), now);
    shell.native(NativeEvent::Tick, now);
    let model = "Screen not included: screen sharing isn't available with this model";
    assert_eq!(second(&mut shell), Some((model.into(), true)));

    for (class, why) in [
        (ScreenClass::Changed, "the display changed"),
        (ScreenClass::TooLarge, "the screenshot was too large"),
    ] {
        let (mut shell, _heard, _, _) = marks_released(now);
        esc_held(&mut shell);
        shell.apply(LinkEvent::HoldScreen {
            generation: 1,
            gesture: G1,
            outcome: HeldScreen::NotIncluded(class),
        });
        let line = format!("Screen not included: {why}");
        assert_eq!(second(&mut shell), Some((line.clone(), true)), "{class:?}");
        run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
        shell.native(NativeEvent::Tick, now);
        let after = second(&mut shell).is_none_or(|after| after == (line, true));
        assert!(after, "{class:?}: it stays under the answer");
    }
}

#[test]
fn a_holds_screen_line_temporarily_replaces_the_unsaved_name_notice() {
    use kumochi_shell_core::settings::Field;

    let now = Instant::now();
    let (mut shell, _heard, _, _) = marks_released(now);
    esc_held(&mut shell);
    shell.prefs.change(Field::Assistant, "");
    shell.save_name(Field::Assistant);
    shell.native(NativeEvent::Tick, now);
    let line = |shell: &mut Shell| peek_second(shell).map(|(text, _, _)| text);
    assert_eq!(line(&mut shell).as_deref(), Some("Settings not saved"));
    shell.apply(LinkEvent::HoldScreen {
        generation: 1,
        gesture: G1,
        outcome: HeldScreen::NotIncluded(ScreenClass::Changed),
    });
    assert_eq!(
        line(&mut shell).as_deref(),
        Some("Screen not included: the display changed")
    );
    // The reason keeps the line while its hold's answer shows, and the notice returns after it.
    run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
    assert_ne!(line(&mut shell).as_deref(), Some("Settings not saved"));
    shell.hold.answered = None;
    shell.native(NativeEvent::Tick, now);
    assert_eq!(line(&mut shell).as_deref(), Some("Settings not saved"));
    shell.prefs.cancel(Field::Assistant);
    shell.native(NativeEvent::Tick, now);
    assert_ne!(line(&mut shell).expect("a new line"), "Settings not saved");
}

/// Turning sharing off during a hold whose model can't see says that on the peek, as it does for a
/// hold that was to carry the screen. Mutation: leave the old reason up.
#[test]
fn turning_sharing_off_mid_hold_says_so_on_the_peek() {
    let now = Instant::now();
    for blind in [true, false] {
        let (mut shell, _stage, _heard) = screen_ready(now);
        let holds = |state| LinkEvent::ScreenHolds {
            generation: 1,
            state,
        };
        if blind {
            batch(
                &mut shell,
                [holds(ScreenHolds::Off(ScreenOff::ModelCantSee))],
            );
        }
        esc_held(&mut shell);
        warm(&mut shell, G1, now);
        recognize(&mut shell, G1, Some(ReleasePointer(ORIGIN)), now);
        batch(&mut shell, [holds(ScreenHolds::Off(ScreenOff::TurnedOff))]);
        shell.native(NativeEvent::Tick, now);
        let (second, _, _) = peek_second(&mut shell).expect("the line changed");
        let off = "Screen not included: you turned screen sharing off";
        assert_eq!(second, off, "blind={blind}");
    }
}

/// Every reason a hold gives for a screen left out takes the notice's two lines: on the row's one
/// line a long one is cut short. The one with no room even there stays off the peek. Mutation:
/// leave a reason out of the notices.
#[test]
fn every_reason_a_hold_shows_is_a_whole_notice() {
    for class in [
        ScreenClass::NotReady,
        ScreenClass::NothingThere,
        ScreenClass::CantShare,
        ScreenClass::Unreadable,
        ScreenClass::TooLarge,
        ScreenClass::Changed,
        ScreenClass::ModelCantSee,
        ScreenClass::Mirrored,
        ScreenClass::NotPermitted,
    ] {
        let (mut shell, _heard, _, _) = marks_released(Instant::now());
        esc_held(&mut shell);
        shell.native(NativeEvent::Tick, Instant::now());
        shell.owed.clear();
        shell.apply(LinkEvent::HoldScreen {
            generation: 1,
            gesture: G1,
            outcome: HeldScreen::NotIncluded(class),
        });
        let notice = (shell.owed.drain(..))
            .filter_map(|owed| match owed {
                Owed::Next(Next::PeekCopy(copy)) => Some(copy.notice && !copy.second.is_empty()),
                _ => None,
            })
            .next_back();
        let shown = (class != ScreenClass::Unreadable).then_some(true);
        assert_eq!(notice, shown, "{class:?}");
    }
}

/// The reason with no room on the peek stays off it. Mutation: show every reason.
#[test]
fn a_reason_too_long_for_the_peek_stays_off_it() {
    let (mut shell, _heard, _, _) = marks_released(Instant::now());
    esc_held(&mut shell);
    shell.native(NativeEvent::Tick, Instant::now());
    shell.owed.clear();
    shell.apply(LinkEvent::HoldScreen {
        generation: 1,
        gesture: G1,
        outcome: HeldScreen::NotIncluded(ScreenClass::Unreadable),
    });
    assert_eq!(
        shell.chat.runs().hold_screen_text(),
        Some(Text::ScreenNotIncludedUnreadable)
    );
    assert_eq!(peek_second(&mut shell), None);
}

/// A screen reader hears why the live hold's screen was left out once its keys are up, so its
/// microphone can't take the words down, and once for the hold: with the status when the peek opens
/// with it, and not again for a second event, a change of reason, another opening or an answer that
/// has started. A hold that ends with its keys down says nothing. Mutations: never say it; say it
/// with the keys down; forget which hold was heard; say it in place of the status.
#[test]
fn a_live_hold_s_reason_is_announced_once() {
    let now = Instant::now();
    let said = |shell: &mut Shell| -> Vec<String> {
        shell.native(NativeEvent::Tick, now);
        (shell.owed.drain(..))
            .filter_map(|owed| match owed {
                Owed::Next(Next::Announce(said)) => Some(said.text().to_owned()),
                _ => None,
            })
            .collect()
    };
    let open = |shell: &mut Shell, opening: u64| {
        let mut geometry = DockGeometry::new(
            Position::TopCenter,
            [0, 0, 2560, 1440],
            1.0,
            Some(kumochi_shell_core::presence::geometry::peek::Visibility::Open),
        )
        .expect("the display fits the dock");
        geometry.peek_opening = std::num::NonZeroU64::new(opening);
        shell.native(NativeEvent::DockPlaced(Some(geometry)), now);
    };
    let left_out = |shell: &mut Shell, class| {
        shell.apply(LinkEvent::HoldScreen {
            generation: 1,
            gesture: G1,
            outcome: HeldScreen::NotIncluded(class),
        });
    };
    let holds = |state| LinkEvent::ScreenHolds {
        generation: 1,
        state,
    };
    let changed = "Screen not included: the display changed";
    let model = "Screen not included: screen sharing isn't available with this model";

    let (mut shell, _heard, _, _) = marks_released(now);
    esc_held(&mut shell);
    open(&mut shell, 1);
    let status = said(&mut shell);
    assert_eq!(status.len(), 1, "{status:?}");
    left_out(&mut shell, ScreenClass::Changed);
    assert_eq!(said(&mut shell), [changed]);
    left_out(&mut shell, ScreenClass::Changed);
    assert_eq!(said(&mut shell), Vec::<String>::new(), "a repeat");
    open(&mut shell, 2);
    assert_eq!(said(&mut shell), status, "another opening");

    let (mut shell, _heard, _, _) = marks_released(now);
    esc_held(&mut shell);
    open(&mut shell, 1);
    run_state(&mut shell, 2, Some(RunOrigin::Hold { gesture: G1 }));
    said(&mut shell);
    left_out(&mut shell, ScreenClass::Changed);
    assert_eq!(said(&mut shell), Vec::<String>::new(), "the answer started");

    let blind = || {
        let (mut shell, _stage, heard) = screen_ready(now);
        batch(
            &mut shell,
            [holds(ScreenHolds::Off(ScreenOff::ModelCantSee))],
        );
        esc_held(&mut shell);
        let pointer = Some(ReleasePointer(ORIGIN));
        let join = listening_at(&mut shell, G1, pointer, now);
        assert_eq!(
            shell.chat.runs().hold_screen_text(),
            Some(Text::ScreenNotIncludedModel)
        );
        (shell, heard, join)
    };

    let (mut shell, _heard, _join) = blind();
    open(&mut shell, 1);
    let listening = said(&mut shell);
    assert_eq!(listening.len(), 1, "{listening:?}");
    assert!(!listening[0].contains(model), "the microphone is open");
    release(&mut shell, ACROSS, now);
    assert_eq!(said(&mut shell), [model]);
    batch(&mut shell, [holds(ScreenHolds::Off(ScreenOff::TurnedOff))]);
    assert_eq!(said(&mut shell), Vec::<String>::new(), "a changed reason");

    let (mut shell, _heard, _join) = blind();
    release(&mut shell, ACROSS, now);
    assert_eq!(said(&mut shell), Vec::<String>::new(), "no peek to read");
    open(&mut shell, 1);
    let opening = said(&mut shell);
    let [opening] = opening.as_slice() else {
        panic!("one alert: {opening:?}");
    };
    assert!(opening.ends_with(model) && opening.len() > model.len());

    let (mut shell, _heard, join) = blind();
    open(&mut shell, 1);
    said(&mut shell);
    super::tests::cancel(&mut shell, join, now);
    let cancelled = said(&mut shell);
    assert!(
        !cancelled.iter().any(|said| said.contains(model)),
        "{cancelled:?}"
    );
}

/// macOS can refuse a screenshot while Screen Recording still reads on. A capture that ends not
/// permitted on the open connection, a hold's or a typed message's, marks a row that doesn't read
/// off, and the box's button says so and still offers the screen; a capture that finishes there
/// clears both. Nothing else does either: not another failure, not another connection's word, and
/// not the hold's or the message's own line about it. Mutations: mark the row for any failure;
/// mark or clear it from another connection; mark it from the hold's notice or the turn's reason;
/// keep the mark after a screenshot; switch the button off.
#[test]
fn a_capture_the_system_refused_marks_screen_recording_until_one_is_taken() {
    use kumochi_protocol::message::ErrorKey;
    use kumochi_shell_core::grants::{Grant, Grants, Witness};

    let now = Instant::now();
    let mut typed = typed_ready(now);
    let _ = typed.field(now);
    typed.shell.grants = Grants::new(&[Grant::Screen]);
    let failed = |generation, capture_for, reason| LinkEvent::CaptureFailed {
        generation,
        capture_for,
        reason,
    };
    let taken = |generation, capture_for| LinkEvent::CaptureDone {
        generation,
        capture_for,
    };
    let (hold, turn) = (CaptureFor::Gesture(G1), CaptureFor::Turn(1));
    let (refused, other) = (CaptureFailure::NotPermitted, CaptureFailure::Unavailable);
    for (step, event, marked) in [
        (1, failed(1, hold, other), false),
        (2, failed(2, hold, refused), false),
        (3, failed(1, hold, refused), true),
        (4, taken(2, hold), true),
        (5, taken(1, hold), false),
        (6, failed(1, turn, refused), true),
        (7, taken(1, turn), false),
        (
            8,
            LinkEvent::HoldScreen {
                generation: 1,
                gesture: G1,
                outcome: HeldScreen::NotIncluded(ScreenClass::NotPermitted),
            },
            false,
        ),
        (
            9,
            LinkEvent::TurnRefused {
                generation: 1,
                turn: 1,
                thread: Some(ThreadId(1)),
                reason: Some(ErrorKey::ScreenNotPermitted.into()),
            },
            false,
        ),
    ] {
        typed.shell.apply(event);
        let witness = typed.shell.grants.row(Grant::Screen).map(|row| row.witness);
        assert_eq!(witness == Some(Witness::Refused), marked, "step {step}");
        let shown = typed.screen(now).expect("the button shows");
        assert_eq!(
            (shown.refused, shown.offer.is_ok()),
            (marked, true),
            "step {step}"
        );
    }
}

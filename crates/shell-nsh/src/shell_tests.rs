use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant, UNIX_EPOCH};

use kumochi_protocol::message::{
    AssistantName, DEFAULT_HOLD_TO_TALK, DEFAULT_SCREEN_HOLDS, DEFAULT_SHOW_SCREEN, DataToShell,
    ErrorKey, Incarnation, MaxFrameRate, OnboardingStep, PartState, Phase, RunId, SceneDescriptor,
    SceneDescriptorV1, SceneId, SettingsOp, SettingsView, ShortcutView, SttUnload, TaskFact,
    TaskRun, TaskRunOutcome, TaskState, ThreadId, ThreadKind, ThreadRow, VoiceView,
};
use kumochi_scene::deferred::Deferred;
use kumochi_scene::text::Bounded;
use kumochi_shell_core::input::shortcut::binding::Target as ShortcutTarget;
use kumochi_shell_core::presence::dock::Shown;
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::presence::role::Role;
use kumochi_shell_core::presence::wanted::{Event, Landing};
use kumochi_shell_core::presenter::fixture::{commit_frame, header, rect};
use kumochi_shell_core::speaker::Command;

use super::hold::tests as hold_tests;
use super::*;
use crate::platform::backstop::Limit;
use crate::platform::shortcut::names::{CTRL, DEFAULT, LEFT_CTRL, TALK};
use crate::platform::shortcut::tests::escape_line;
use crate::ui::theme::Backdrop;

#[path = "shell/chat/compose_tests.rs"]
mod compose;
#[path = "shell/chat/edits_tests.rs"]
mod edits;
#[path = "shell/escape_tests.rs"]
pub(in crate::platform::shell) mod escape;
#[path = "shell/chat/issues_tests.rs"]
mod issues;
#[path = "shell/chat/stored_drawing_tests.rs"]
mod stored_drawing;
#[path = "shell/chat/tasks_tests.rs"]
mod tasks;

const A: SceneId = SceneId(1);
const B: SceneId = SceneId(2);
/// Half the brain's 512 KiB data window.
const HALF_WINDOW: u32 = 256 * 1024;
/// Far longer than any test waits.
const NEVER: Duration = Duration::from_secs(600);

fn session(generation: u64) -> Session {
    Session::detached(generation, Incarnation(1))
}

/// A link whose scene refusals the test reads.
pub(super) fn recording() -> (LinkHandle, Receiver<ControlToBrain>) {
    let mut link = LinkHandle::detached();
    let controls = link.record_controls();
    (link, controls)
}

pub(super) fn controls(heard: &Receiver<ControlToBrain>) -> Vec<ControlToBrain> {
    std::iter::from_fn(|| heard.try_recv().ok()).collect()
}

fn data(generation: u64, bytes: u32) -> LinkEvent {
    LinkEvent::Data {
        generation,
        message: DataToShell::PageFailed { request: 5 },
        bytes,
    }
}

fn scene(generation: u64, frame: DataToShell, bytes: u32) -> LinkEvent {
    LinkEvent::SceneData {
        generation,
        frame: Deferred::new(frame, 0),
        bytes,
    }
}

fn begin(generation: u64, scene_id: SceneId, bytes: u32) -> LinkEvent {
    scene(
        generation,
        DataToShell::SceneBegin {
            scene: scene_id,
            header: header(),
        },
        bytes,
    )
}

fn commit(generation: u64, scene_id: SceneId, index: u32, bytes: u32) -> LinkEvent {
    scene(generation, commit_frame(scene_id, index, rect("r")), bytes)
}

/// What each event asks, in order: a name per act, or "" for none.
fn applied(shell: &mut Shell, events: impl IntoIterator<Item = LinkEvent>) -> Vec<&'static str> {
    events
        .into_iter()
        .map(|event| name(shell.apply(event).as_ref()))
        .collect()
}

fn name(act: Option<&Act>) -> &'static str {
    match act {
        None => "",
        Some(Act::Opened) => "opened",
        Some(Act::Reconnecting) => "reconnecting",
        Some(Act::Quit) => "quit",
        Some(Act::Update) => "update",
        Some(Act::TrayQuit(_)) => "tray quit",
        Some(Act::Restart) => "restart",
        Some(Act::End(..)) => "end",
        Some(Act::RetryNarration(..)) => "retry narration",
        Some(Act::Preview(..)) => "voice preview",
        Some(Act::Waiting) => "waiting",
        Some(Act::Repair) => "repair",
        Some(Act::Retry(_)) => "retry",
    }
}

/// Runs the pump over `events` with the sender gone after them, so it ends without waiting.
fn pumped(link: Option<LinkHandle>, events: Vec<LinkEvent>) -> Vec<&'static str> {
    let (sender, receiver) = async_channel::unbounded();
    for event in events {
        sender.try_send(event).expect("the channel is unbounded");
    }
    drop(sender);
    let mut acts = Vec::new();
    {
        let mut running = pin!(pump(link, receiver, |act| acts.push(name(Some(&act)))));
        assert_eq!(
            running
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(()),
            "every event is queued and the channel closed, so the pump ends at once"
        );
    }
    acts
}

#[test]
fn a_replay_shell_sends_its_model_on_each_open_connection_and_no_other_shell_does() {
    let choice = ModelChoice {
        model: kumochi_protocol::message::ModelSlug::new("draw-replay").expect("slug"),
        effort: kumochi_protocol::message::Effort::Low,
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
    };
    let sent = [ControlToBrain::Settings(SettingsOp::SetDefaultModel(
        choice.clone(),
    ))];
    let closed = session(1);
    closed.close();
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    shell.replay = Some(choice);
    applied(
        &mut shell,
        [
            LinkEvent::State(LinkState::Connecting),
            LinkEvent::Connected(closed),
        ],
    );
    assert_eq!(controls(&heard), [], "nothing before the pair is up");
    applied(&mut shell, [LinkEvent::Connected(session(2))]);
    assert_eq!(controls(&heard), sent, "once, on the open connection");
    applied(
        &mut shell,
        [
            LinkEvent::State(LinkState::Reconnecting),
            LinkEvent::Connected(session(3)),
        ],
    );
    assert_eq!(controls(&heard), sent, "again on the next one");
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    assert_eq!(shell.replay, None, "this backend starts no replay brain");
    applied(&mut shell, [LinkEvent::Connected(session(1))]);
    assert_eq!(controls(&heard), []);
}

// The plan's row "killed and not coming back".
#[test]
fn a_lost_link_that_fails_quits_once() {
    let mut shell = Shell::new(LinkHandle::detached());
    assert_eq!(
        applied(
            &mut shell,
            [
                LinkEvent::Connected(session(1)),
                LinkEvent::State(LinkState::Reconnecting),
                LinkEvent::State(LinkState::Failed),
            ]
        ),
        ["opened", "reconnecting", "quit"]
    );
}

#[test]
fn an_unavailable_output_quits_at_once() {
    let mut shell = Shell::new(LinkHandle::detached());
    assert_eq!(
        applied(
            &mut shell,
            [
                LinkEvent::Connected(session(1)),
                LinkEvent::State(LinkState::OutputUnavailable),
            ]
        ),
        ["opened", "quit"]
    );
}

// The plan's row "killed and relaunched".
#[test]
fn a_lost_link_that_reconnects_does_not_quit() {
    let (first, second) = (session(1), session(2));
    let mut shell = Shell::new(LinkHandle::detached());
    assert_eq!(
        applied(
            &mut shell,
            [
                LinkEvent::Connected(first.clone()),
                LinkEvent::State(LinkState::Reconnecting),
                data(1, 7),
                LinkEvent::Connected(second.clone()),
                data(1, 10),
                data(2, 20),
            ]
        ),
        ["opened", "reconnecting", "", "opened", "", ""]
    );
    assert_eq!(
        first.granted(),
        0,
        "nothing is credited between the loss and the next connection, nor after"
    );
    assert_eq!(
        second.granted(),
        20,
        "the new connection's frame is credited"
    );
}

#[test]
fn only_an_open_connection_disarms_the_start_limit() {
    let closed = session(1);
    closed.close();
    let mut shell = Shell::new(LinkHandle::detached());
    assert_eq!(
        applied(
            &mut shell,
            [
                LinkEvent::Connected(closed),
                LinkEvent::Connected(session(2))
            ]
        ),
        ["", "opened"]
    );
}

#[test]
fn every_data_frame_is_credited_once_through_the_refuser() {
    let (link, heard) = recording();
    let open = session(1);
    let mut shell = Shell::new(link);
    applied(
        &mut shell,
        [
            LinkEvent::Connected(open.clone()),
            data(1, 100),
            begin(1, A, 200),
            commit(1, A, 0, 300),
            scene(1, DataToShell::ScenesRemoved { scenes: vec![A] }, 400),
            data(1, 500),
        ],
    );
    assert_eq!(open.granted(), 1500, "each frame's bytes, once");
    assert_eq!(controls(&heard), [ControlToBrain::SceneFailed { scene: A }]);
}

#[test]
fn a_scene_a_call_draws_on_is_refused_once() {
    let (link, heard) = recording();
    let mut shell = Shell::new(link);
    let asked = applied(
        &mut shell,
        [
            LinkEvent::Connected(session(1)),
            begin(1, A, 10),
            commit(1, A, 0, 10),
            commit(1, A, 1, 10),
            begin(1, B, 10),
        ],
    );
    assert_eq!(asked, ["opened", "", "", "", ""]);
    assert_eq!(
        controls(&heard),
        [
            ControlToBrain::SceneFailed { scene: A },
            ControlToBrain::SceneFailed { scene: B }
        ]
    );
}

#[test]
fn a_delayed_control_list_owes_no_credit() {
    let (link, heard) = recording();
    let open = session(1);
    let mut shell = Shell::new(link);
    let asked = applied(
        &mut shell,
        [
            LinkEvent::Connected(open.clone()),
            data(1, 100),
            LinkEvent::ScenesV1 {
                generation: 1,
                scenes: Bounded::new(vec![
                    SceneDescriptorV1::new(A, 3, 3, 3).expect("a valid descriptor"),
                ])
                .expect("one scene"),
            },
            LinkEvent::Scenes(vec![SceneDescriptor {
                scene: B,
                revision: 2,
                committed: 2,
            }]),
        ],
    );
    assert_eq!(asked, ["opened", "", "", ""]);
    assert_eq!(open.granted(), 100, "only the data frame earns credit");
    assert_eq!(controls(&heard), [], "a listed scene is left alone");
}

#[test]
fn frames_past_one_window_are_all_granted_on_their_session() {
    let (link, heard) = recording();
    let open = session(1);
    let mut shell = Shell::new(link);
    applied(
        &mut shell,
        [
            LinkEvent::Connected(open.clone()),
            begin(1, A, HALF_WINDOW),
            commit(1, A, 0, HALF_WINDOW),
            commit(1, A, 1, HALF_WINDOW),
        ],
    );
    assert_eq!(
        open.granted(),
        3 * HALF_WINDOW,
        "past one window, all of it"
    );
    assert_eq!(controls(&heard), [ControlToBrain::SceneFailed { scene: A }]);
}

#[test]
fn a_refused_refusal_seals_the_session_and_returns_its_end() {
    // No control recording: the detached link's mailbox refuses every refusal.
    let open = session(1);
    let mut shell = Shell::new(LinkHandle::detached());
    assert_eq!(
        name(shell.apply(LinkEvent::Connected(open.clone())).as_ref()),
        "opened"
    );
    let Some(Act::End(_, ended)) = shell.apply(begin(1, A, 50)) else {
        panic!("the refused send returns the session's end");
    };
    assert_eq!(ended.generation(), 1, "it ends the frame's own connection");
    assert!(!open.open(), "sealed here, before the end runs elsewhere");
    assert_eq!(
        open.granted(),
        50,
        "the frame was credited before the refusal"
    );
    assert_eq!(
        applied(&mut shell, [begin(1, B, 70), data(1, 70)]),
        ["", ""],
        "nothing more is refused or ended on it"
    );
}

#[test]
fn the_event_channel_ending_asks_for_quit() {
    assert_eq!(pumped(Some(LinkHandle::detached()), Vec::new()), ["quit"]);
    assert_eq!(
        pumped(
            Some(LinkHandle::detached()),
            vec![LinkEvent::Connected(session(1))]
        ),
        ["opened", "quit"]
    );
}

#[test]
fn a_link_that_never_started_asks_for_quit() {
    assert_eq!(pumped(None, Vec::new()), ["quit"]);
}

#[test]
fn quit_is_asked_once_when_two_causes_arrive() {
    assert_eq!(
        pumped(
            Some(LinkHandle::detached()),
            vec![
                LinkEvent::Connected(session(1)),
                LinkEvent::State(LinkState::OutputUnavailable),
                LinkEvent::State(LinkState::Failed),
            ]
        ),
        ["opened", "quit"],
        "two terminal states and the channel's end ask once"
    );
}

#[test]
fn a_failure_stays_failed_when_valid_events_follow() {
    let (link, heard) = recording();
    let later = session(2);
    let mut shell = Shell::new(link);
    assert_eq!(
        applied(
            &mut shell,
            [
                LinkEvent::State(LinkState::Failed),
                LinkEvent::Connected(later.clone()),
                data(2, 10),
                begin(2, A, 10),
            ]
        ),
        ["quit", "", "", ""]
    );
    assert_eq!(later.granted(), 0, "nothing after the failure is taken");
    assert_eq!(controls(&heard), []);
}

#[test]
fn a_quit_asked_twice_runs_once_and_arms_the_grace() {
    let (fired, heard) = std::sync::mpsc::channel();
    let backstop = Backstop::arm(
        Limit::Start(Instant::now()),
        Duration::from_millis(50),
        NEVER,
        move |_| fired.send(()).expect("the test is listening"),
    )
    .expect("the backstop starts");
    let link = LinkHandle::detached();
    let owner = Quit::new(backstop, Some(link.clone()));
    assert!(
        matches!(owner.begin(), Some(Begun::Finish(_))),
        "the first ask finishes the link"
    );
    assert!(link.is_quitting(), "the first ask marks Quit on the link");
    assert!(owner.begin().is_none(), "a second ask does nothing");
    assert_eq!(
        heard.recv_timeout(Duration::from_secs(30)),
        Ok(()),
        "the quit armed the grace, long before the start limit"
    );
}

#[test]
fn a_quit_with_no_link_quits_at_once() {
    let backstop = Backstop::arm(Limit::Start(Instant::now()), NEVER, NEVER, |_| {})
        .expect("the backstop starts");
    assert!(matches!(
        Quit::new(backstop, None).begin(),
        Some(Begun::Now)
    ));
}

pub(super) const WIRED: Report = Report::wired(&[Role::Surfaces, Role::Keys, Role::Escape]);

fn answered(post: &Post) -> NativeEvent {
    NativeEvent::Receipt(post.request.answer(Outcome::Done))
}

#[test]
fn the_settings_place_the_dock_once_bound_and_the_quit_retires_it_at_once() {
    let now = Instant::now();
    let mut shell = Shell::new(LinkHandle::detached());
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(
        shell.settings(Position::BottomCenter, now).is_none(),
        "nothing goes before the bind is confirmed"
    );
    let place = shell
        .native(answered(&bind), now)
        .expect("the bind's answer brings the place");
    assert_eq!(
        (place.request.op, place.due),
        (Op::Place(Position::BottomCenter), Some(now + ANSWER))
    );
    assert!(
        shell.settings(Position::TopLeft, now).is_none(),
        "a second change waits for the first's answer"
    );
    let next = shell.native(answered(&place), now).expect("then goes");
    assert_eq!(next.request.op, Op::Place(Position::TopLeft));
    let (told, settled) = async_channel::bounded(1);
    let retire = shell
        .native(NativeEvent::Quitting(told), now)
        .expect("the quit retires the binding at once");
    assert_eq!((retire.request.op, retire.due), (Op::Retire, None));
    assert_eq!(shell.placing.due(), None, "the place out ended");
    assert!(
        shell.native(answered(&next), now).is_none(),
        "the place the quit ended asks nothing"
    );
    assert!(!settled.is_closed(), "the quit waits for the retire");
    assert!(shell.native(answered(&retire), now).is_none());
    assert!(settled.is_closed(), "settled: the quit goes on");
}

#[test]
fn a_quit_from_a_placed_idle_dock_asks_the_retire_and_nothing_else() {
    let now = Instant::now();
    let mut shell = Shell::new(LinkHandle::detached());
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    let place = shell.settings(Position::Center, now).expect("asked");
    assert!(shell.native(answered(&place), now).is_none(), "placed");
    assert_eq!(shell.placing.shown(), Shown::At(Position::Center));
    let (told, settled) = async_channel::bounded(1);
    let retire = shell
        .native(NativeEvent::Quitting(told), now)
        .expect("the retire");
    assert_eq!((retire.request.op, retire.due), (Op::Retire, None));
    assert!(
        shell.settings(Position::TopLeft, now).is_none(),
        "nothing after the quit"
    );
    assert!(shell.native(answered(&retire), now).is_none());
    assert!(settled.is_closed(), "settled: the quit goes on");
}

#[test]
fn a_dock_the_system_dropped_is_asked_back_to_its_place_once() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert_eq!(shell.placing.shown(), Shown::At(Position::Center));
    let back = shell
        .native(NativeEvent::DockPlaced(None), now)
        .expect("nobody asked it hidden: its place is asked again");
    assert_eq!(
        (back.request.op, back.due),
        (Op::Place(Position::Center), Some(now + ANSWER))
    );
    assert!(
        shell.native(NativeEvent::DockPlaced(None), now).is_none(),
        "one request is out"
    );
    let failed = back.request.answer(Outcome::Failed(Failure::Os));
    assert!(shell.native(NativeEvent::Receipt(failed), now).is_none());
    assert_eq!(shell.placing.shown(), Shown::Uncertain);
    assert!(
        shell.native(NativeEvent::DockPlaced(None), now).is_none(),
        "a place that failed is not asked a second time"
    );
}

/// On an ordinary connected start a dock the desktop can't take ends nothing: the shell stays up
/// behind its tray, whose Settings still opens the window and whose Quit still quits, and the
/// dock is shown once a display change places it. Mutation: quit when the first place fails.
#[test]
fn a_start_whose_dock_cannot_be_placed_keeps_the_trays_settings_and_quit() {
    use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};

    let now = Instant::now();
    let mut shell = Shell::new(LinkHandle::detached());
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    assert!(
        shell
            .apply(settings_at(1, DockPosition::TopCenter))
            .is_none()
    );
    let place = shell
        .owed
        .drain(..)
        .find_map(|owed| match owed {
            Owed::Next(Next::Post(post)) => Some(post),
            _ => None,
        })
        .expect("the settings ask the dock's place");
    assert_eq!(place.request.op, Op::Place(Position::TopCenter));
    let failed = place.request.answer(Outcome::Failed(Failure::Os));
    assert!(shell.native(NativeEvent::Receipt(failed), now).is_none());
    assert_eq!(shell.placing.shown(), Shown::Uncertain);
    assert!(
        !owed(&mut shell).iter().any(|owed| owed == "quit"),
        "a dock with nowhere to go doesn't end the shell"
    );

    let target = SettingsTarget::Row(Row::ShowScreen);
    assert!(pick(&mut shell, Pick::Settings(target), now).is_none());
    let window = shell
        .popout()
        .expect("the tray's Settings opens the window with no dock");
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Window(WindowAsk::Show {
            generation,
            landing: Landing::Settings(landed),
        })) if *generation == window.generation && *landed == target
    )));

    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
    assert_eq!(shell.placing.shown(), Shown::At(Position::TopCenter));

    shell.owed.clear();
    assert!(pick(&mut shell, Pick::Quit, now).is_none());
    assert!(owed(&mut shell).iter().any(|owed| owed == "quit"));
}

/// Once a quit is accepted nothing asks the dock back, before the root's `QuitBegun` or after:
/// the quit retires it, and a dock shown again would take input the shell no longer paints.
/// Mutation: ask a dropped dock back until the retire.
#[test]
fn a_dock_dropped_after_the_quit_is_accepted_is_not_asked_back() {
    for begun in [false, true] {
        let now = Instant::now();
        let (mut shell, _) = placed(LinkHandle::detached(), now);
        assert!(pick(&mut shell, Pick::Quit, now).is_none());
        assert_eq!(owed(&mut shell), ["quit"]);
        if begun {
            let (proved, _proof) = async_channel::bounded(1);
            assert!(shell.native(NativeEvent::QuitBegun(proved), now).is_none());
        }
        assert!(
            shell.native(NativeEvent::DockPlaced(None), now).is_none(),
            "begun {begun}: no place is asked on the way out"
        );
        let (told, _settled) = async_channel::bounded(1);
        let retire = shell
            .native(NativeEvent::Quitting(told), now)
            .expect("the quit retires the binding");
        assert_eq!(retire.request.op, Op::Retire, "begun {begun}");
    }
}

#[test]
fn late_graphics_needs_a_fresh_place_after_the_hide_and_cannot_show_a_retired_dock() {
    for retire in [false, true] {
        let now = Instant::now();
        let mut shell = Shell::new(LinkHandle::detached());
        let bind = shell.start(WIRED, now).expect("wired");
        assert!(shell.native(answered(&bind), now).is_none());
        let asked = shell.settings(Position::TopCenter, now).expect("asked");
        let ready = || NativeEvent::PlaceReady(asked.request);
        if retire {
            assert!(pick(&mut shell, Pick::Quit, now).is_none());
            assert!(
                shell.native(ready(), now).is_none(),
                "quit already accepted"
            );
            let (told, _settled) = async_channel::bounded(1);
            let retiring = shell
                .native(NativeEvent::Quitting(told), now)
                .expect("retire");
            assert_eq!(retiring.request.op, Op::Retire);
            assert!(shell.native(ready(), now).is_none());
        } else {
            let late = now + Duration::from_millis(1200);
            let hide = shell.native(ready(), late).expect("already due");
            assert_eq!(hide.request.op, Op::Hide);
            assert!(shell.native(ready(), late).is_none());
            let again = shell
                .native(answered(&hide), late)
                .expect("fresh placement");
            assert_eq!(shell.placing.shown(), Shown::Hidden);
            assert_ne!(again.request.id, asked.request.id);
            assert_eq!(again.request.op, Op::Place(Position::TopCenter));
            assert!(shell.native(answered(&again), late).is_none());
            assert_eq!(shell.placing.shown(), Shown::At(Position::TopCenter));
            assert!(shell.native(ready(), late).is_none());
        }
    }
}

#[test]
fn graphics_cannot_rescue_a_retry_whose_placement_already_failed() {
    for timed_out in [false, true] {
        let now = Instant::now();
        let (mut shell, waiting) = cold_stopped(LinkState::StoreFull, now);
        let due = waiting.due.expect("a deadline");
        if timed_out {
            let hide = shell.native(NativeEvent::Due, due).expect("undo");
            assert_eq!(hide.request.op, Op::Hide);
            assert!(shell.native(answered(&hide), due).is_none());
        } else {
            let failed = waiting.request.answer(Outcome::Failed(Failure::Os));
            assert!(shell.native(NativeEvent::Receipt(failed), now).is_none());
        }
        assert_eq!(owed(&mut shell), ["quit"]);
        assert!(
            shell
                .native(NativeEvent::PlaceReady(waiting.request), due)
                .is_none()
        );
        let none: [&str; 0] = [];
        assert_eq!(owed(&mut shell), none);
    }
}

#[test]
fn a_resumed_cold_retry_that_expires_quits_instead_of_placing_after_the_undo() {
    let (mut shell, waiting) = cold_stopped(LinkState::StoreFull, Instant::now());
    let due = waiting.due.expect("a deadline");
    let ready = NativeEvent::PlaceReady(waiting.request);
    let before = due
        .checked_sub(Duration::from_nanos(1))
        .expect("after start");
    let resumed = shell.native(ready, before).expect("ready");
    let hide = shell.native(answered(&resumed), due).expect("undo");
    assert_eq!(hide.request.op, Op::Hide);
    assert_eq!(owed(&mut shell), ["quit"]);
    assert!(shell.native(answered(&hide), due).is_none());
}

#[test]
fn quitting_while_an_undo_is_out_cancels_the_graphics_retry_behind_it() {
    let now = Instant::now();
    let mut shell = Shell::new(LinkHandle::detached());
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none());
    let first = shell.settings(Position::Center, now).expect("asked");
    let late = now + ANSWER;
    let hide = shell
        .native(NativeEvent::PlaceReady(first.request), late)
        .expect("due");
    assert_eq!(hide.request.op, Op::Hide);
    assert!(pick(&mut shell, Pick::Quit, late).is_none());
    assert!(shell.native(answered(&hide), late).is_none());
}

#[test]
fn the_timer_can_beat_the_graphics_worker_and_a_new_setting_replaces_the_expired_one() {
    for newer in [false, true] {
        let now = Instant::now();
        let mut shell = Shell::new(LinkHandle::detached());
        let bind = shell.start(WIRED, now).expect("wired");
        assert!(shell.settings(Position::Center, now).is_none());
        let asked = shell.native(answered(&bind), now).expect("asked");
        let late = now + ANSWER;
        let hide = shell.native(NativeEvent::Due, late).expect("due");
        assert_eq!(hide.request.op, Op::Hide);
        assert!(shell.native(answered(&hide), late).is_none());
        let fresh = if newer {
            shell.settings(Position::TopLeft, late)
        } else {
            shell.native(NativeEvent::PlaceReady(asked.request), late)
        }
        .expect("the latest position");
        assert_eq!(
            fresh.request.op,
            Op::Place(if newer {
                Position::TopLeft
            } else {
                Position::Center
            })
        );
        assert!(
            shell
                .native(NativeEvent::PlaceReady(asked.request), late)
                .is_none()
        );
        assert!(shell.native(answered(&fresh), late).is_none());
    }
}

#[test]
fn a_due_place_fails_through_the_pump_and_a_hide_goes_behind_it() {
    let now = Instant::now();
    let mut shell = Shell::new(LinkHandle::detached());
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    let place = shell.settings(Position::Center, now).expect("asked");
    assert_eq!(place.due, Some(now + ANSWER));
    assert!(shell.native(NativeEvent::Due, now).is_none(), "not yet due");
    let hide = shell
        .native(NativeEvent::Due, now + ANSWER)
        .expect("the due place failed");
    assert_eq!((hide.request.op, hide.due), (Op::Hide, None));
    assert_eq!(shell.placing.shown(), Shown::Uncertain);
}

#[test]
fn the_bound_windows_end_ends_the_placement_out() {
    let now = Instant::now();
    let mut shell = Shell::new(LinkHandle::detached());
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    let place = shell
        .settings(Position::Center, now)
        .expect("bound, so asked at once");
    let surface = place.request.surface;
    assert!(shell.native(NativeEvent::Destroyed(surface), now).is_none());
    assert_eq!(shell.placing.due(), None, "nothing waits for the place");
    assert!(shell.native(answered(&place), now).is_none());
    assert_eq!(
        shell.placing.shown(),
        Shown::Hidden,
        "its late answer says nothing"
    );
    assert!(
        shell.settings(Position::TopLeft, now).is_none(),
        "nothing more is asked"
    );
}
fn failed() -> LinkEvent {
    LinkEvent::State(LinkState::Failed)
}

pub(in crate::platform) fn settings_at(generation: u64, position: DockPosition) -> LinkEvent {
    LinkEvent::Settings {
        generation,
        view: SettingsView {
            assistant_name: AssistantName::new("Kumo").expect("valid"),
            user_name: None,
            onboarded: true,
            onboarding_from: OnboardingStep::Welcome,
            main_thread: ThreadId(1),
            max_frame_rate: MaxFrameRate::AUTOMATIC,
            default_model: None,
            dock_position: position,
            show_in_taskbar: false,
            talk_back: false,
            stt_unload: SttUnload::Kept,
            hold_to_talk: DEFAULT_HOLD_TO_TALK,
            screen_holds: DEFAULT_SCREEN_HOLDS,
            show_screen: DEFAULT_SHOW_SCREEN,
            shortcut: ShortcutView::Default,
            appearance: kumochi_protocol::message::AppearanceSettings::default(),
            microphone: None,
            warn_on_working_quit: true,
            help_instructions: None,
            spoken_language: kumochi_protocol::message::SpokenLanguage::English,
        },
        answer: false,
    }
}

/// The chat's status alone, with nothing in the foreground.
fn projected(
    shell: &Shell,
    now: Instant,
    at: std::time::SystemTime,
) -> kumochi_shell_core::presence::kumo::task::Projection<'_> {
    let runs = shell.chat.runs();
    shell.attention.project(&runs, Facts::READY, now, at)
}

#[test]
fn task_attention_follows_the_pair_and_main_thread_without_any_submitted_turn() {
    use kumochi_protocol::message::{
        Phase, TaskFact, TaskRun, TaskRunOutcome, TaskState, ThreadKind, ThreadRow, WorkingTask,
    };
    use kumochi_shell_core::presence::kumo::Run;
    use std::time::{SystemTime, UNIX_EPOCH};

    let mut shell = Shell::new(LinkHandle::detached());
    let at = SystemTime::now();
    let now = Instant::now();
    let activity = i64::try_from(at.duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap();
    let task = ThreadId(8);
    let run = RunId(20);
    let phase = |generation, thread, run, phase| LinkEvent::RunState {
        generation,
        run,
        thread,
        phase,
        origin: None,
        error: None,
    };
    let notice = |generation| LinkEvent::TaskAttention {
        generation,
        completed: None,
        task: Some(Box::new(ThreadRow {
            id: task,
            title: "Task eight".into(),
            updated_ms: activity,
            kind: ThreadKind::Thread,
            choice: None,
            task: Some(TaskFact {
                latest_run: Some(TaskRun {
                    id: run,
                    outcome: TaskRunOutcome::Done,
                }),
                last_activity_ms: activity,
                state: TaskState::Done,
            }),
            last_line: String::new(),
            app: None,
        })),
    };

    assert_eq!(
        name(shell.apply(LinkEvent::Connected(session(1))).as_ref()),
        "opened"
    );
    assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
    assert!(
        shell
            .apply(phase(1, ThreadId(1), RunId(19), Phase::Thinking))
            .is_none()
    );
    assert_eq!(shell.attention.working(), None);
    assert!(shell.apply(phase(1, task, run, Phase::Thinking)).is_none());
    assert_eq!(
        shell.attention.working(),
        Some(WorkingTask { thread: task, run })
    );
    assert_eq!(projected(&shell, now, at).facts.run, Run::Thinking);
    assert!(shell.apply(phase(1, task, run, Phase::Done)).is_none());
    assert_eq!(projected(&shell, now, at).notice, None);
    assert!(shell.apply(notice(1)).is_none());
    assert_eq!(
        projected(&shell, now, at)
            .notice
            .map(|row| row.title.as_str()),
        Some("Task eight")
    );
    assert_eq!(
        name(
            shell
                .apply(LinkEvent::State(LinkState::Reconnecting))
                .as_ref()
        ),
        "reconnecting"
    );
    assert_eq!(
        name(shell.apply(LinkEvent::Connected(session(2))).as_ref()),
        "opened"
    );
    assert!(shell.apply(notice(1)).is_none());
    assert_eq!(projected(&shell, now, at).notice, None);
}

/// A shell with its dock bound and placed at the center, so a failed link asks the tray to offer
/// Retry, and the dock's surface.
pub(super) fn placed(link: LinkHandle, now: Instant) -> (Shell, SurfaceId) {
    place(Shell::new(link), now)
}

/// `shell` bound and its dock placed.
pub(super) fn place(shell: Shell, now: Instant) -> (Shell, SurfaceId) {
    place_with(shell, WIRED, now)
}

/// `shell` bound under `report` and its dock placed.
pub(super) fn place_with(mut shell: Shell, report: Report, now: Instant) -> (Shell, SurfaceId) {
    let bind = shell.start(report, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    let place = shell.settings(Position::Center, now).expect("asked");
    assert!(shell.native(answered(&place), now).is_none(), "placed");
    (shell, bind.request.surface)
}

/// The profile opens on `shell`'s connection `generation`: its ordinary settings arrive, and what
/// they owed is dropped. A window opens only once it has.
pub(super) fn profile(shell: &mut Shell, generation: u64) {
    assert!(
        shell
            .apply(settings_at(generation, DockPosition::Center))
            .is_none()
    );
    shell.owed.clear();
}

#[cfg(windows)]
pub(in crate::platform) fn shortcut_pump(
    link: LinkHandle,
    now: Instant,
) -> (
    kumochi_shell_core::input::shortcut::binding::Route,
    impl FnMut(NativeEvent) -> bool,
) {
    let (mut shell, _) = placed(link, now);
    shell.apply(LinkEvent::Connected(session(1)));
    profile(&mut shell, 1);
    let route = shell.prefs.shortcut.route();
    assert_eq!(route.target, ShortcutTarget::Default);
    shell.native(
        NativeEvent::Shortcut(ShortcutEvent::Checked(route.serial, Listener::Ready)),
        now,
    );
    let open = move |event| {
        assert!(shell.native(event, now).is_none());
        shell.panel().is_some()
    };
    (route, open)
}

/// What the events so far owed the root beyond their answers, in order. Kumo's facts go beside
/// these and have their own tests, which read them with [`told`]; the Tasks overview, the
/// sign-in entry and the kept window have their own tests too.
pub(super) fn owed(shell: &mut Shell) -> Vec<String> {
    shell
        .owed
        .drain(..)
        .filter(|owed| {
            !matches!(
                owed,
                Owed::Next(
                    Next::Kumo(_)
                        | Next::Heard(_)
                        | Next::ChordDown
                        | Next::PeekCopy(_)
                        | Next::Announce(_)
                        | Next::Shortcut(_)
                        | Next::Appearance(_)
                        | Next::Tasks(_)
                        | Next::Login(_)
                        | Next::KeepWindow(_)
                        | Next::ReadKeptWindow
                )
            )
        })
        .map(|owed| match owed {
            Owed::Act(act) => name(Some(&act)).to_owned(),
            Owed::Next(Next::Offer(Some(id))) => format!("offer {id}"),
            Owed::Next(Next::Offer(None)) => "withdraw".to_owned(),
            Owed::Next(Next::Grant(effect)) => format!("{effect:?}"),
            Owed::Next(Next::GrantAnchor(id, anchor)) => format!("GrantAnchor({id:?}, {anchor:?})"),
            Owed::Next(Next::GrantPoll(id, grant, read)) => {
                format!("GrantPoll({id:?}, {grant:?}, {read:?})")
            }
            Owed::Next(Next::Note(_)) => "note".to_owned(),
            Owed::Next(Next::Post(post)) => format!("{:?}", post.request.op),
            Owed::Next(Next::Bound(_) | Next::Destroyed) => "log".to_owned(),
            Owed::Next(Next::Typing(ask) | Next::TypingPlaced(ask, _)) => format!("{ask:?}"),
            Owed::Next(
                Next::DismissAvailable(_)
                | Next::DismissOffer(..)
                | Next::DismissAgain { .. }
                | Next::DismissEscape(_),
            ) => "dismiss-picker".into(),
            Owed::Next(Next::Window(ask)) => format!("{ask:?}"),
            Owed::Next(Next::Tray(ask)) => format!("{ask:?}"),
            Owed::Next(Next::TrayGiveBack) => "tray give back".to_owned(),
            Owed::Next(Next::Exclusion(ask, _)) => format!("{:?} {:?}", ask.op, ask.slot),
            Owed::Next(Next::Wake(_)) => "wake".to_owned(),
            Owed::Next(Next::Screen(_)) => "screen".to_owned(),
            Owed::Next(Next::Shortcut(_)) => "shortcut".to_owned(),
            Owed::Next(Next::Escape(ask)) => format!("escape {ask:?}"),
            Owed::Next(Next::TalkEscape(gesture)) => format!("talk escape {gesture:?}"),
            Owed::Next(Next::DockPlaced(_)) => "placed".to_owned(),
            Owed::Next(Next::Present(want)) => match want.panel {
                Some(id) => format!("panel {id} mask {:?}", want.peek),
                None => format!("peek {:?}", want.peek),
            },
            Owed::Next(Next::SettleBar(stamp)) => format!("settled bar {stamp}"),
            Owed::Next(Next::CapturePull(stamp, _)) => format!("capture pull {stamp}"),
            Owed::Next(Next::Watch(_)) => "watch".to_owned(),
            Owed::Next(Next::Kumo(_)) => "kumo".to_owned(),
            Owed::Next(Next::Heard(_)) => "heard".to_owned(),
            Owed::Next(Next::ChordDown) => "chord down".to_owned(),
            Owed::Next(Next::PeekCopy(_)) => "peek copy".to_owned(),
            Owed::Next(Next::Announce(_)) => "announce".to_owned(),
            Owed::Next(Next::Drawable(drawable)) => format!("{drawable:?}"),
            Owed::Next(Next::Appearance(_)) => "appearance".to_owned(),
            Owed::Next(Next::Connections(_)) => "connections".to_owned(),
            Owed::Next(Next::ChatChanged) => "chat changed".to_owned(),
            Owed::Next(Next::Tasks(_)) => "tasks".to_owned(),
            Owed::Next(Next::Renamed(..)) => "renamed".to_owned(),
            Owed::Next(Next::Compose(_)) => "compose".to_owned(),
            Owed::Next(Next::Composer(_)) => "composer".to_owned(),
            Owed::Next(Next::PickImage { .. }) => "pick image".to_owned(),
            Owed::Next(Next::SealImages(_)) => "seal images".to_owned(),
            Owed::Next(Next::CopyConnectionCode(_)) => "copy connection code".to_owned(),
            Owed::Next(Next::Microphone(_)) => "microphone settings".to_owned(),
            Owed::Next(Next::Document(document)) => format!("open {document:?}"),
            Owed::Next(Next::Login(change)) => format!("login {change:?}"),
            Owed::Next(Next::Monitors(_)) => "list the monitors".to_owned(),
            Owed::Next(Next::KeepWindow(open)) => format!("keep window {open}"),
            Owed::Next(Next::ReadKeptWindow) => "read the kept window".to_owned(),
            Owed::Next(Next::ProfileFolder) => "open the profile folder".to_owned(),
            Owed::Next(Next::Listen(_)) => "listen".to_owned(),
            Owed::Next(Next::Join(_)) => "join".to_owned(),
            Owed::Next(Next::Check(_)) => "check".to_owned(),
            Owed::Next(Next::Taskbar(..)) => "taskbar".to_owned(),
        })
        .collect()
}

/// What the events so far had a screen reader say, and the first line they last gave the peek;
/// [`owed`] leaves both out.
fn said(shell: &mut Shell) -> (Vec<String>, Option<String>) {
    let mut lines = None;
    let mut spoken = Vec::new();
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::Announce(said)) => spoken.push(said.text().to_owned()),
            Owed::Next(Next::PeekCopy(copy)) => lines = Some(copy.first),
            _ => {}
        }
    }
    (spoken, lines)
}

#[test]
fn an_unsaved_name_waits_for_both_the_hold_and_the_keys_to_release() {
    use kumochi_shell_core::settings::Field;

    let now = Instant::now();
    let (mut shell, _heard) = hold_tests::ready_on(
        capture_tests::connected(now),
        settings_at(1, DockPosition::Center),
    );
    shell.prefs.change(Field::Assistant, "Momo");
    assert!(!shell.prefs.save(Field::Assistant, |_| false));
    let id = hold_tests::G1;
    hold_tests::warm(&mut shell, id, now);
    hold_tests::recognize(&mut shell, id, None, now);
    let (_, open) = peek_at(1.0);
    shell.native(NativeEvent::DockPlaced(Some(open)), now);
    let warns = |shell: &mut Shell| {
        said(shell)
            .0
            .iter()
            .any(|s| s.contains("Settings not saved"))
    };
    assert!(!warns(&mut shell), "the hold arrived before the keys");
    keyed(&mut shell, 1, KeyEffect::Recognized(id));
    hold_tests::keys_up(&mut shell, now);
    assert!(!warns(&mut shell), "the keys have not reported release");
    keyed(&mut shell, 1, KeyEffect::Ended(id));
    assert_eq!(said(&mut shell).0, ["Settings not saved"]);
}

#[test]
fn every_opening_of_the_peek_announces_the_status_it_shows_once() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::TopCenter));
    let (_, ready) = said(&mut shell);
    assert_eq!(
        ready.as_deref(),
        Some("Ready"),
        "the peek's copy once connected"
    );
    let (rest, open) = peek_at(1.0);
    let show = |shell: &mut Shell, geometry: Option<DockGeometry>| {
        shell.native(NativeEvent::DockPlaced(geometry), now);
        said(shell).0
    };
    assert!(
        show(&mut shell, Some(rest)).is_empty(),
        "the bar at rest says nothing"
    );
    assert!(
        show(
            &mut shell,
            Some(DockGeometry {
                panel: Some(1),
                ..open
            })
        )
        .is_empty(),
        "Chat opened from the bar isn't the peek"
    );
    assert_eq!(show(&mut shell, Some(open)), ["Ready"], "the first opening");
    assert!(
        show(&mut shell, Some(open)).is_empty(),
        "a refreshed placement of the open peek isn't an opening"
    );
    assert!(
        show(&mut shell, Some(peek_at(1.5).1)).is_empty(),
        "nor is the open peek placed again at another scale"
    );
    assert!(
        show(
            &mut shell,
            Some(DockGeometry {
                preview: Some(Position::Center),
                ..open
            })
        )
        .is_empty(),
        "nor is a drag preview"
    );
    assert_eq!(
        show(&mut shell, Some(open)),
        ["Ready"],
        "the peek shows again"
    );
    assert_eq!(show(&mut shell, Some(rest)).len(), 0);
    assert_eq!(show(&mut shell, Some(open)), ["Ready"], "a later opening");
    assert!(show(&mut shell, None).is_empty(), "the dock went");
    shell.apply(LinkEvent::RunState {
        generation: 1,
        thread: ThreadId(1),
        run: RunId(2),
        phase: Phase::Failed,
        error: None,
        origin: None,
    });
    let (_, failure) = said(&mut shell);
    assert_eq!(failure.as_deref(), Some("The reply failed."));
    assert_eq!(
        show(&mut shell, Some(open)),
        ["The reply failed."],
        "an opening says the status the peek shows now"
    );
}

/// The dock at rest and with its peek open, at `scale`.
pub(super) fn peek_at(scale: f32) -> (DockGeometry, DockGeometry) {
    let rest = DockGeometry::new(
        Position::TopCenter,
        [0, 0, 800, 600],
        scale,
        Some(Visibility::Rest),
    )
    .expect("the monitor fits the dock");
    let open = DockGeometry {
        visibility: Some(Visibility::Open),
        peek_opening: std::num::NonZeroU64::new(1),
        ..rest
    };
    (rest, open)
}

#[test]
fn an_opening_says_the_status_alone_as_it_stands_at_that_moment() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::TopCenter));
    let run = |phase| LinkEvent::RunState {
        generation: 1,
        thread: ThreadId(2),
        run: RunId(7),
        phase,
        error: None,
        origin: None,
    };
    shell.apply(run(Phase::Thinking));
    shell.apply(run(Phase::Done));
    let ms = i64::try_from(UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap();
    let row = |id, title: &str, state| {
        Box::new(ThreadRow {
            id: ThreadId(id),
            title: title.into(),
            updated_ms: ms,
            kind: ThreadKind::Thread,
            choice: None,
            task: Some(TaskFact {
                latest_run: Some(TaskRun {
                    id: RunId(7),
                    outcome: TaskRunOutcome::Done,
                }),
                last_activity_ms: ms,
                state,
            }),
            last_line: String::new(),
            app: None,
        })
    };
    shell.apply(LinkEvent::TaskAttention {
        generation: 1,
        completed: Some(row(2, "private-sentinel", TaskState::Done)),
        task: Some(row(3, "Other task", TaskState::NeedsYou)),
    });
    let (rest, open) = peek_at(1.0);
    shell.native(NativeEvent::DockPlaced(Some(open)), now);
    assert_eq!(
        said(&mut shell),
        (
            vec!["Done".to_owned()],
            Some("Done · private-sentinel".to_owned())
        ),
        "the peek shows the task's title; a screen reader hears its status alone"
    );
    shell.native(NativeEvent::DockPlaced(Some(rest)), now);
    let end = shell.kumo.then.expect("the completion's hop ends").0;
    shell.native(NativeEvent::DockPlaced(Some(open)), end);
    assert_eq!(
        said(&mut shell),
        (
            vec!["Needs you".to_owned()],
            Some("Needs you · Other task".to_owned())
        ),
        "an opening as the hop ends says what the peek shows from then"
    );
}

#[test]
fn an_open_peek_announces_completion_and_distinct_failures_without_the_task() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::TopCenter));
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).1)), now);
    assert_eq!(said(&mut shell).0, ["Ready"]);

    let run = |thread, id, phase, error: Option<ErrorKey>| LinkEvent::RunState {
        generation: 1,
        thread: ThreadId(thread),
        run: RunId(id),
        phase,
        error: error.map(Into::into),
        origin: None,
    };
    let wall = i64::try_from(UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap();
    let finished = |id, title: &str| LinkEvent::TaskAttention {
        generation: 1,
        completed: Some(Box::new(ThreadRow {
            id: ThreadId(2),
            title: title.into(),
            updated_ms: wall,
            kind: ThreadKind::Thread,
            choice: None,
            task: Some(TaskFact {
                latest_run: Some(TaskRun {
                    id: RunId(id),
                    outcome: TaskRunOutcome::Done,
                }),
                last_activity_ms: wall,
                state: TaskState::Done,
            }),
            last_line: String::new(),
            app: None,
        })),
        task: None,
    };
    for id in [7, 8] {
        shell.apply(run(2, id, Phase::Thinking, None));
        assert_eq!(said(&mut shell), (vec![], Some("Thinking".to_owned())));
        shell.apply(run(2, id, Phase::Done, None));
        shell.apply(finished(id, "private-task-title"));
        let order: Vec<_> = shell
            .owed
            .iter()
            .filter_map(|effect| match effect {
                Owed::Next(Next::PeekCopy(copy)) if copy.first == "Done · private-task-title" => {
                    Some("copy")
                }
                Owed::Next(Next::Announce(_)) => Some("announce"),
                _ => None,
            })
            .collect();
        assert_eq!(order, ["copy", "announce"]);
        assert_eq!(
            said(&mut shell),
            (
                vec!["Done".to_owned()],
                Some("Done · private-task-title".to_owned())
            )
        );
    }
    for (id, cause, spoken) in [
        (
            9,
            ErrorKey::UsageLimit,
            "Your ChatGPT plan is used up for now.",
        ),
        (
            10,
            ErrorKey::AnthropicCredit,
            "You're out of API credit. Check Billing in the Claude Console.",
        ),
    ] {
        shell.apply(run(1, id, Phase::Thinking, None));
        assert_eq!(said(&mut shell).0, Vec::<String>::new());
        shell.apply(run(1, id, Phase::Failed, Some(cause)));
        assert_eq!(
            said(&mut shell),
            (vec![spoken.to_owned()], Some(spoken.to_owned()))
        );
    }
    shell.apply(run(1, 11, Phase::Failed, Some(ErrorKey::AnthropicCredit)));
    assert_eq!(
        said(&mut shell).0,
        ["You're out of API credit. Check Billing in the Claude Console."],
        "a distinct failed run need not show Working first"
    );
}

#[test]
fn queued_peek_speech_needs_both_the_native_opening_and_a_live_shell_claim() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::TopCenter));
    let (rest, first) = peek_at(1.0);
    let second = DockGeometry {
        peek_opening: std::num::NonZeroU64::new(2),
        ..first
    };
    let queued = |shell: &mut Shell, g| {
        shell.native(NativeEvent::DockPlaced(Some(g)), now);
        shell
            .owed
            .drain(..)
            .find_map(|event| match event {
                Owed::Next(Next::Announce(said)) => Some(said),
                _ => None,
            })
            .expect("one opening alert")
    };
    let old = queued(&mut shell, first);
    assert_eq!(old.text(), "Ready");
    assert_eq!(format!("{old:?}"), "Announcement { len: 5, .. }");
    assert!(old.is_current(first.peek_opening));
    assert!(!old.is_current(None), "UI already hid or replaced the peek");
    assert!(
        !old.is_current(second.peek_opening),
        "the UI already reopened it"
    );

    shell.native(NativeEvent::DockPlaced(Some(rest)), now);
    assert!(
        !old.is_current(first.peek_opening),
        "the reducer retired the old opening"
    );
    let next = queued(&mut shell, second);
    assert!(next.is_current(second.peek_opening));
    assert!(matches!(shell.closed(), Some(Act::Quit)));
    assert!(
        !next.is_current(second.peek_opening),
        "quit was accepted before teardown"
    );
}

#[test]
fn an_erase_restart_revokes_queued_peek_speech_without_asking_the_link_to_quit() {
    let now = Instant::now();
    let link = LinkHandle::detached();
    let (mut shell, _) = placed(link.clone(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    let (_, open) = peek_at(1.0);
    shell.native(NativeEvent::DockPlaced(Some(open)), now);
    let queued = shell
        .owed
        .drain(..)
        .find_map(|effect| match effect {
            Owed::Next(Next::Announce(said)) => Some(said),
            _ => None,
        })
        .expect("opening alert");
    assert!(queued.is_current(open.peek_opening));
    assert!(
        shell
            .apply(LinkEvent::State(LinkState::Restarting))
            .is_none()
    );
    assert!(!queued.is_current(open.peek_opening));
    assert!(
        shell
            .owed
            .iter()
            .any(|effect| matches!(effect, Owed::Act(Act::Restart)))
    );
    assert!(shell.closed().is_none());
    assert!(!link.is_quitting());
}

/// A placed shell whose peek is open and whose Kumo can be pulled.
fn pullable(link: LinkHandle, now: Instant) -> Shell {
    let mut shell = Shell::new(link);
    shell.pulls = pull::KumoPull::enabled();
    let (mut shell, _) = place(shell, now);
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).1)), now);
    shell.owed.clear();
    shell
}

fn press_kumo(shell: &mut Shell, stamp: u64, origin: pull::Origin, now: Instant) -> Option<String> {
    let press = Arc::new(stamp);
    let at = [400, 60];
    let asked = shell.native(
        NativeEvent::GrabKumo(Arc::downgrade(&press), origin, at),
        now,
    );
    assert!(asked.is_none());
    owed(shell)
        .into_iter()
        .find(|owed| owed.starts_with("capture"))
}

const SEAT: seat::Perched = seat::Perched {
    revision: 1,
    body: kumochi_shell_core::presence::kumo::Body {
        floor: [300.0, 200.0],
        width: 32.0,
    },
};
const ON_AN_APP: pull::Origin = pull::Origin::App(SEAT);

/// The switch refuses a live press on either perch, and takes no pixel of the peek for one.
/// Mutations: gate only the shapes; gate only the pump.
#[test]
fn while_kumo_can_t_be_pulled_no_perch_starts_a_pull() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    let open = peek_at(1.0).1;
    shell.native(NativeEvent::DockPlaced(Some(open)), now);
    for origin in [pull::Origin::Dock, ON_AN_APP] {
        assert_eq!(press_kumo(&mut shell, 7, origin, now), None);
        assert_eq!(shell.pulls.held(), None);
    }
    assert_eq!(open.input_shapes(), open.shapes);
}

/// One stamp owns the pull with no view mounted: only its own ending releases the dock, once.
/// Mutations: end on any stamp; ask a view whether the ending took.
#[test]
fn only_the_press_that_holds_kumo_ends_his_pull_and_lets_the_dock_go() {
    use pointer::PullInput::{Aborted, Escaped, Lost, Move, Up};

    let now = Instant::now();
    for ending in [Up([500, 300]), Lost, Escaped, Aborted] {
        let mut shell = pullable(LinkHandle::detached(), now);
        assert_eq!(
            press_kumo(&mut shell, 7, pull::Origin::Dock, now).as_deref(),
            Some("capture pull 7")
        );
        assert_eq!(press_kumo(&mut shell, 8, pull::Origin::Dock, now), None);
        assert!(
            shell.settings(Position::BottomRight, now).is_none(),
            "deferred"
        );
        assert!(
            shell
                .native(NativeEvent::Pull(7, Move([500, 300])), now)
                .is_none()
        );
        assert!(shell.native(NativeEvent::Pull(8, ending), now).is_none());
        assert_eq!(shell.pulls.held(), Some(7), "another press's {ending:?}");
        let moved = shell.native(NativeEvent::Pull(7, ending), now);
        assert!(
            moved.is_some(),
            "{ending:?} lets the dock go where it was asked"
        );
        assert_eq!(shell.pulls.held(), None);
        assert!(shell.native(NativeEvent::Pull(7, ending), now).is_none());
    }
}

/// Mutations: carry him at the dock's scale wherever he is; take a display nobody knows for one of
/// another scale.
#[test]
fn kumo_is_carried_at_the_size_of_the_display_he_is_over() {
    use kumochi_protocol::geometry::PhysicalRect;
    use pointer::PullInput::Move;

    let second = PhysicalRect {
        origin: [1920, 0],
        size: [3840, 2160],
    };
    crate::ui::kumo::DISPLAYS.replace(vec![(second, 2.0)]);
    let now = Instant::now();
    let mut shell = pullable(LinkHandle::detached(), now);
    press_kumo(&mut shell, 7, pull::Origin::Dock, now);
    let motion = kumochi_shell_core::presence::kumo::Motion::Reduced;
    for (at, carried) in [
        ([1919, 300], 48.0),
        ([1920, 300], 96.0),
        ([1920, -5], 96.0),
        ([5759, 300], 96.0),
    ] {
        shell.native(NativeEvent::Pull(7, Move(at)), now);
        let width = shell.pulls.sample(now, motion).0.expect("held").body.width;
        assert!((width - carried).abs() < 0.01, "{at:?}: {width}");
    }
    crate::ui::kumo::DISPLAYS.take();
}

/// Mutation: hold the peek and the dock for a pull that began on an app.
#[test]
fn a_pull_from_another_app_leaves_the_dock_free() {
    let now = Instant::now();
    let mut shell = pullable(LinkHandle::detached(), now);
    assert_eq!(press_kumo(&mut shell, 6, ON_AN_APP, now), None, "no seat");
    shell.native(NativeEvent::Perched(Some(SEAT)), now);
    assert_eq!(
        press_kumo(&mut shell, 7, ON_AN_APP, now).as_deref(),
        Some("capture pull 7")
    );
    assert!(shell.settings(Position::BottomRight, now).is_some());
}

/// Between the quit's start and the pump hearing of it, the first step of a held pull drops it
/// and places nothing. Mutations: forward a move before reading the quit; replay the placement.
#[test]
fn a_pull_s_next_step_after_quit_begins_drops_it_without_placing_the_dock() {
    use pointer::PullInput::{Escaped, Lost, Move};

    let now = Instant::now();
    for step in [Move([500, 300]), Lost, Escaped] {
        let mut shell = pullable(LinkHandle::detached(), now);
        press_kumo(&mut shell, 7, pull::Origin::Dock, now);
        assert!(shell.settings(Position::BottomRight, now).is_none());
        assert!(shell.link.begin_quit());
        assert!(shell.native(NativeEvent::Pull(7, step), now).is_none());
        let motion = kumochi_shell_core::presence::kumo::Motion::Full;
        assert_eq!(shell.pulls.sample(now, motion), (None, false), "{step:?}");
        assert_eq!(press_kumo(&mut shell, 9, pull::Origin::Dock, now), None);
    }
}

#[test]
fn nothing_is_announced_once_the_quit_begins() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    let open = Some(peek_at(1.0).1);
    shell.native(NativeEvent::DockPlaced(open), now);
    let queued = shell
        .owed
        .drain(..)
        .find_map(|effect| match effect {
            Owed::Next(Next::Announce(said)) => Some(said),
            _ => None,
        })
        .expect("opening alert");
    let (proved, _proof) = async_channel::bounded(1);
    shell.native(NativeEvent::QuitBegun(proved), now);
    assert!(!queued.is_current(open.and_then(|g| g.peek_opening)));
    shell.native(NativeEvent::DockPlaced(None), now);
    shell.native(NativeEvent::DockPlaced(open), now);
    assert_eq!(
        said(&mut shell).0,
        Vec::<String>::new(),
        "before native teardown"
    );

    let (told, settled) = async_channel::bounded(1);
    let retire = shell
        .native(NativeEvent::Quitting(told), now)
        .expect("the quit retires the binding at once");
    shell.native(NativeEvent::DockPlaced(open), now);
    assert_eq!(
        said(&mut shell).0,
        Vec::<String>::new(),
        "an opening placed while the binding retires"
    );
    assert!(shell.native(answered(&retire), now).is_none());
    assert!(settled.is_closed(), "retired");
    shell.native(NativeEvent::DockPlaced(open), now);
    assert_eq!(said(&mut shell).0, Vec::<String>::new(), "nor once retired");
}

#[test]
fn only_a_changed_drawable_backdrop_reaches_the_root_until_the_quit_begins() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    owed(&mut shell);
    for drawable in [
        Backdrop::Solid,
        Backdrop::Blurred,
        Backdrop::Blurred,
        Backdrop::Solid,
    ] {
        assert!(shell.native(NativeEvent::Drawable(drawable), now).is_none());
    }
    assert_eq!(owed(&mut shell), ["Blurred", "Solid"]);
    let (told, settled) = async_channel::bounded(1);
    let retire = shell
        .native(NativeEvent::Quitting(told), now)
        .expect("the quit retires the binding at once");
    owed(&mut shell);
    shell.native(NativeEvent::Drawable(Backdrop::Blurred), now);
    assert_eq!(
        owed(&mut shell),
        Vec::<String>::new(),
        "while the binding retires"
    );
    assert!(shell.native(answered(&retire), now).is_none());
    assert!(settled.is_closed(), "retired");
    shell.native(NativeEvent::Drawable(Backdrop::Blurred), now);
    assert_eq!(owed(&mut shell), Vec::<String>::new(), "nor once retired");
}

#[test]
fn no_drawable_backdrop_reaches_the_root_once_a_quit_is_accepted_before_it_retires() {
    let now = Instant::now();
    let (mut tray, _) = placed(LinkHandle::detached(), now);
    owed(&mut tray);
    assert!(pick(&mut tray, Pick::Quit, now).is_none());
    assert_eq!(owed(&mut tray), ["quit"]);
    tray.native(NativeEvent::Drawable(Backdrop::Blurred), now);
    assert_eq!(
        owed(&mut tray),
        Vec::<String>::new(),
        "after the tray's Quit"
    );

    let link = LinkHandle::detached();
    let (mut closed, _) = placed(link.clone(), now);
    owed(&mut closed);
    assert!(link.begin_quit(), "a close press marks Quit on the link");
    closed.native(NativeEvent::Drawable(Backdrop::Blurred), now);
    assert_eq!(
        owed(&mut closed),
        Vec::<String>::new(),
        "after a close press"
    );
}

fn pick(shell: &mut Shell, pick: Pick, now: Instant) -> Option<Post> {
    shell.native(NativeEvent::Picked(pick), now)
}

fn shown(shell: &mut Shell, id: u64, now: Instant) {
    let answer = NativeEvent::Offered { id, shown: true };
    assert!(shell.native(answer, now).is_none());
}

/// A placed shell whose failed link's Retry the tray shows.
fn waiting(now: Instant) -> (Shell, SurfaceId) {
    let (mut shell, surface) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(failed()).is_none());
    shown(&mut shell, 1, now);
    assert_eq!(owed(&mut shell), ["offer 1", "waiting"]);
    (shell, surface)
}

#[test]
fn a_terminal_failure_without_a_usable_tray_still_quits() {
    let now = Instant::now();
    let mut unplaced = Shell::new(LinkHandle::detached());
    assert_eq!(
        name(unplaced.apply(failed()).as_ref()),
        "quit",
        "never bound, so no dock to place and no tray to offer it"
    );
    assert_eq!(owed(&mut unplaced).len(), 0);

    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(failed()).is_none(), "no quit yet");
    assert_eq!(owed(&mut shell), ["offer 1"]);
    let refused = NativeEvent::Offered {
        id: 1,
        shown: false,
    };
    assert!(shell.native(refused, now).is_none());
    assert_eq!(owed(&mut shell), ["quit"], "the tray couldn't show it");

    let (mut shell, surface) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(failed()).is_none());
    assert!(shell.native(NativeEvent::Destroyed(surface), now).is_none());
    assert_eq!(
        owed(&mut shell),
        ["offer 1", "quit"],
        "the dock went while asking"
    );

    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(failed()).is_none());
    assert!(shell.native(NativeEvent::TrayLost("lost"), now).is_none());
    assert_eq!(
        owed(&mut shell),
        ["offer 1", "note", "quit"],
        "the tray went while asking"
    );

    let (mut shell, surface) = placed(LinkHandle::detached(), now);
    assert!(shell.native(NativeEvent::Destroyed(surface), now).is_none());
    assert_eq!(
        name(shell.apply(failed()).as_ref()),
        "quit",
        "the dock went before the failure"
    );
    assert!(owed(&mut shell).is_empty(), "nothing is offered");
}

#[test]
fn a_link_that_cannot_retry_quits_on_failure_with_nothing_offered() {
    let now = Instant::now();
    for state in [LinkState::Failed, LinkState::StoreFull, LinkState::Busy] {
        let (mut shell, _) = placed(LinkHandle::detached_without_retry(), now);
        assert_eq!(
            name(shell.apply(LinkEvent::State(state)).as_ref()),
            "quit",
            "{state:?}"
        );
        assert!(owed(&mut shell).is_empty(), "no Retry is offered");
    }
}

#[test]
fn a_confirmed_retry_waits_and_suspends_only_the_attempt_watch() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(failed()).is_none());
    assert_eq!(
        owed(&mut shell),
        ["offer 1"],
        "no wait before the tray answers"
    );
    shown(&mut shell, 2, now);
    assert!(
        owed(&mut shell).is_empty(),
        "another offer's answer does nothing"
    );
    shown(&mut shell, 1, now);
    assert_eq!(owed(&mut shell), ["waiting"]);
    shown(&mut shell, 1, now);
    assert!(owed(&mut shell).is_empty(), "once");
}

#[test]
fn a_duplicate_retry_pick_starts_one_attempt() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(pick(&mut shell, Pick::Retry(1), now).is_none());
    assert!(owed(&mut shell).is_empty(), "nothing is offered");
    assert!(shell.apply(failed()).is_none());
    assert!(pick(&mut shell, Pick::Retry(1), now).is_none());
    assert_eq!(owed(&mut shell), ["offer 1"], "asked, not shown");
    shown(&mut shell, 1, now);
    assert_eq!(owed(&mut shell), ["waiting"]);
    assert!(pick(&mut shell, Pick::Retry(1), now).is_none());
    assert_eq!(owed(&mut shell), ["retry", "reconnecting", "withdraw"]);
    assert!(pick(&mut shell, Pick::Retry(1), now).is_none());
    assert!(owed(&mut shell).is_empty(), "one attempt");
}

#[test]
fn retry_failure_eof_and_quit_settle() {
    let now = Instant::now();
    let (mut shell, _) = waiting(now);
    assert!(pick(&mut shell, Pick::Retry(1), now).is_none());
    assert_eq!(owed(&mut shell), ["retry", "reconnecting", "withdraw"]);
    assert!(shell.apply(failed()).is_none());
    assert_eq!(
        owed(&mut shell),
        ["offer 2"],
        "the next failure asks again, anew"
    );
    shown(&mut shell, 1, now);
    assert!(
        owed(&mut shell).is_empty(),
        "the old offer's late answer does nothing"
    );
    shown(&mut shell, 2, now);
    assert_eq!(owed(&mut shell), ["waiting"]);
    assert!(pick(&mut shell, Pick::Retry(1), now).is_none());
    assert!(
        owed(&mut shell).is_empty(),
        "a stale menu cannot consume the new offer"
    );
    assert!(pick(&mut shell, Pick::Quit, now).is_none());
    assert_eq!(owed(&mut shell), ["quit"]);
    assert!(pick(&mut shell, Pick::Retry(1), now).is_none());
    assert!(pick(&mut shell, Pick::Quit, now).is_none());
    assert!(pick(&mut shell, Pick::Position(DockPosition::TopLeft), now).is_none());
    shown(&mut shell, 2, now);
    assert!(owed(&mut shell).is_empty(), "nothing after the quit");
    assert!(shell.closed().is_none(), "one quit");

    let (mut shell, _) = waiting(now);
    let retire = shell.retire().expect("the link's end retires the binding");
    assert_eq!(retire.request.op, Op::Retire);
    assert_eq!(name(shell.closed().as_ref()), "quit");
}

#[test]
fn losing_the_tray_while_waiting_quits() {
    let now = Instant::now();
    let (mut shell, _) = waiting(now);
    assert!(shell.native(NativeEvent::TrayLost("lost"), now).is_none());
    assert_eq!(owed(&mut shell), ["note", "quit"]);

    let (mut shell, surface) = waiting(now);
    assert!(shell.native(NativeEvent::Destroyed(surface), now).is_none());
    assert_eq!(owed(&mut shell), ["quit"]);

    let (mut shell, _) = waiting(now);
    let place = pick(&mut shell, Pick::Position(DockPosition::TopLeft), now).expect("moved");
    let refused = place.request.answer(Outcome::Failed(Failure::Refused));
    assert!(shell.native(NativeEvent::Receipt(refused), now).is_none());
    assert_eq!(
        owed(&mut shell),
        ["quit"],
        "a refused dock can't hold the tray's proxy"
    );
}

#[test]
fn a_position_pick_saves_and_moves_and_a_refusal_puts_it_back() {
    let now = Instant::now();
    let (link, heard) = recording();
    let (mut shell, _) = placed(link, now);
    assert_eq!(
        name(shell.apply(LinkEvent::Connected(session(1))).as_ref()),
        "opened"
    );
    assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
    assert!(owed(&mut shell).is_empty(), "already there");
    let place = pick(&mut shell, Pick::Position(DockPosition::TopLeft), now).expect("moved");
    assert_eq!(place.request.op, Op::Place(Position::TopLeft));
    assert_eq!(
        controls(&heard),
        [ControlToBrain::Settings(SettingsOp::SetDockPosition(
            DockPosition::TopLeft
        ))]
    );
    assert!(shell.native(answered(&place), now).is_none());
    assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
    assert!(
        owed(&mut shell).is_empty(),
        "a snapshot before the save keeps the dock"
    );
    let refused = LinkEvent::Error {
        generation: 1,
        error: ErrorKey::SettingsRefused.into(),
    };
    assert!(shell.apply(refused).is_none());
    assert_eq!(
        owed(&mut shell),
        ["Place(Center)"],
        "the refused save goes back"
    );

    let (link, heard) = recording();
    let (mut shell, _) = placed(link, now);
    let place = pick(&mut shell, Pick::Position(DockPosition::BottomRight), now).expect("moved");
    assert_eq!(place.request.op, Op::Place(Position::BottomRight));
    assert!(controls(&heard).is_empty(), "offline, nothing is sent");
    assert_eq!(
        name(shell.apply(LinkEvent::Connected(session(2))).as_ref()),
        "opened"
    );
    assert!(shell.apply(settings_at(2, DockPosition::Center)).is_none());
    assert_eq!(
        controls(&heard),
        [ControlToBrain::Settings(SettingsOp::SetDockPosition(
            DockPosition::BottomRight
        ))],
        "replayed once connected"
    );
    assert!(shell.apply(settings_at(2, DockPosition::Center)).is_none());
    assert!(controls(&heard).is_empty(), "once");
}

#[test]
fn a_preview_cannot_confirm_a_saved_place_and_a_stale_release_cannot_write() {
    let now = Instant::now();
    let (link, heard) = recording();
    let (mut shell, _) = placed(link, now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::Center));
    let origin = DockGeometry::new(
        Position::Center,
        [0, 0, 1440, 900],
        1.0,
        Some(Visibility::Rest),
    )
    .expect("desktop fits");
    shell.native(NativeEvent::DockPlaced(Some(origin)), now);
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    assert_eq!(owed(&mut shell), ["placed", "peek Some(Open)"]);
    let visual = DockGeometry::new(
        Position::BottomCenter,
        origin.area,
        origin.scale,
        Some(Visibility::Rest),
    )
    .expect("bottom fits");
    let preview = DockGeometry {
        position: origin.position,
        preview: Some(visual.position),
        ..visual
    };
    let back = shell
        .placing
        .refreshed(Shown::Uncertain, &mut shell.dock, now)
        .expect("a dropped dock is asked back");
    let failed = back.answer(Outcome::Failed(Failure::Os));
    assert!(shell.native(NativeEvent::Receipt(failed), now).is_none());
    let held = hold_tests::listening(&mut shell, GestureId(9), now);
    owed(&mut shell);
    controls(&heard);
    shell.native(NativeEvent::DockPlaced(Some(preview)), now);
    assert_eq!(shell.placing.shown(), Shown::Uncertain);
    assert_eq!(owed(&mut shell), ["placed", "peek Some(Rest)"]);
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    shell.native(NativeEvent::PeekClicked, now);
    shell.native(NativeEvent::Tick, now);
    assert!(
        owed(&mut shell).is_empty(),
        "a held shortcut or stale pointer cannot reopen a drag"
    );
    let drop_at = |position| NativeEvent::BarReleased {
        stamp: 1,
        from: Position::Center,
        position,
    };
    assert!(
        shell
            .native(drop_at(DockPosition::BottomCenter), now)
            .is_none()
    );
    assert_eq!(owed(&mut shell), ["settled bar 1"]);
    assert!(
        controls(&heard).is_empty(),
        "neither a move nor a stale release saves"
    );
    shell.native(NativeEvent::DockPlaced(Some(origin)), now);
    assert_eq!(
        owed(&mut shell),
        ["placed", "peek Some(Open)"],
        "the hold survived the drag"
    );
    hold_tests::cancel(&mut shell, held, now);
    assert_eq!(
        owed(&mut shell),
        ["peek Some(Rest)"],
        "the pre-drag hover did not survive"
    );
    controls(&heard);
    assert!(
        shell.native(drop_at(DockPosition::Center), now).is_none(),
        "same anchor needs no replay move"
    );
    assert_eq!(owed(&mut shell), ["settled bar 1"]);
    let place = shell
        .native(drop_at(DockPosition::BottomCenter), now)
        .expect("changed drop moves");
    assert_eq!(place.request.op, Op::Place(Position::BottomCenter));
    assert!(
        shell.native(drop_at(DockPosition::TopRight), now).is_none(),
        "an older surface's release cannot replace the pending move"
    );
    assert_eq!(
        controls(&heard),
        [DockPosition::Center, DockPosition::BottomCenter]
            .map(|position| ControlToBrain::Settings(SettingsOp::SetDockPosition(position)))
    );
}

/// The typing panel's `events` in order, then what they owed the root.
pub(super) fn typed(
    shell: &mut Shell,
    events: impl IntoIterator<Item = TypingEvent>,
) -> Vec<String> {
    for event in events {
        let next = shell.native(NativeEvent::Typing(event), Instant::now());
        assert!(next.is_none(), "the panel asks no request of the binding");
    }
    owed(shell)
}

/// The explicit request to type, then what it owed the root.
pub(in crate::platform::shell) fn open(shell: &mut Shell) -> Vec<String> {
    assert!(
        shell
            .native(NativeEvent::OpenTyping, Instant::now())
            .is_none()
    );
    owed(shell)
}

/// Opening `opening` shown and activated, owing nothing.
pub(in crate::platform::shell) fn active(shell: &mut Shell, opening: u64) {
    let events = [TypingEvent::Shown(opening), TypingEvent::Activated(opening)];
    assert_eq!(typed(shell, events).len(), 0);
}

fn newest_chat_request(reads: &Receiver<kumochi_protocol::message::DataToBrain>) -> Option<u32> {
    use kumochi_protocol::message::{DataToBrain, PageOf};

    match reads.try_recv() {
        Ok(DataToBrain::PageRequest {
            request,
            page:
                PageOf::Events {
                    thread: ThreadId(1),
                    before: None,
                },
        }) => Some(request),
        Err(TryRecvError::Empty) => None,
        _ => panic!("chat asks only for the newest page of its thread"),
    }
}

fn fail_chat_read(shell: &mut Shell, request: u32) {
    use kumochi_shell_core::threads::HistoryEdge;
    use kumochi_shell_core::threads::chat::{Notice, Row, RowKey};

    let fail = |shell: &mut Shell, request, bytes| {
        let _ = shell.apply(LinkEvent::Data {
            generation: 1,
            bytes,
            message: DataToShell::PageFailed { request },
        });
    };
    let version = shell.chat.version();
    fail(shell, u32::MAX, 5);
    assert_eq!(
        shell.chat.version(),
        version,
        "an unowned answer is discarded"
    );
    fail(shell, request, 11);
    shell.chat.read(|_, rows, _| {
        assert_eq!(
            rows.rows(),
            &[(
                RowKey::Notice(Notice::ReadFailed(HistoryEdge::Inside), None),
                Row::Notice
            )]
        );
    });
}

#[test]
fn chat_hands_a_failed_read_to_the_current_visit_and_credits_the_reply_once() {
    use kumochi_protocol::message::{EventId, PageEvent, PageEventKind};
    use kumochi_shell_core::threads::chat::RowKey;

    let (link, reads) = LinkHandle::recording();
    let now = Instant::now();
    let (mut shell, _) = placed(link, now);
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
    let pair = session(1);
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    shell.native(NativeEvent::OpenTyping, now);
    shell.typed(TypingEvent::Shown(1), now);
    shell.typed(TypingEvent::Activated(1), now);
    let input = |shell: &mut Shell, visit: &chat::Visit, input| {
        shell.native(NativeEvent::Chat(visit.clone(), input), Instant::now());
        shell.chat_settle(Instant::now());
    };
    let page_request = || newest_chat_request(&reads);
    let refused = |shell: &mut Shell, visit: &chat::Visit, reason| {
        input(shell, visit, chat::Input::Retry);
        assert_eq!(page_request(), None, "{reason}");
    };
    let panel = chat::Visit::new(chat::Host::Panel(1));
    let stale_panel = chat::Visit::new(chat::Host::Panel(2));
    input(&mut shell, &stale_panel, chat::Input::Enter);
    assert!(reads.is_empty(), "a stale opening must not start any read");
    input(&mut shell, &panel, chat::Input::Enter);
    let failed = page_request().expect("opening reads the newest page");
    fail_chat_read(&mut shell, failed);
    shell.window_event(WindowEvent::Open(1, Tab::Chat), now);
    let generation = shell
        .popout()
        .expect("the destination was asked")
        .generation;
    let first_window = chat::Visit::new(chat::Host::Window(generation));
    input(&mut shell, &first_window, chat::Input::Enter);
    refused(&mut shell, &first_window, "an arriving host cannot read");

    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    refused(&mut shell, &panel, "the source has handed over");
    input(&mut shell, &first_window, chat::Input::Enter);
    shell.window_event(
        WindowEvent::Report(generation, WindowReport::Minimized),
        now,
    );
    refused(&mut shell, &first_window, "minimizing retires the visit");
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    let window = chat::Visit::new(chat::Host::Window(generation));
    input(&mut shell, &window, chat::Input::Enter);
    refused(
        &mut shell,
        &first_window,
        "a retired visit can't read again",
    );
    input(&mut shell, &panel, chat::Input::Leave);
    input(&mut shell, &first_window, chat::Input::Leave);
    input(&mut shell, &window, chat::Input::Retry);
    let retry = page_request().expect("a failed page can be requested again");
    assert_ne!(retry, failed);
    let _ = shell.apply(LinkEvent::Data {
        generation: 1,
        bytes: 23,
        message: DataToShell::Page {
            request: retry,
            thread: ThreadId(1),
            next: None,
            events: vec![PageEvent {
                id: EventId(9),
                created_ms: 0,
                run: None,
                kind: PageEventKind::User,
                text: "first".into(),
                cut: false,
                written: false,
            }],
        },
    });
    let assert_page = |shell: &Shell| {
        shell.chat.read(|threads, rows, _| {
            assert_eq!(rows.rows()[1].0, RowKey::Event(EventId(9)));
            assert_eq!(threads.events[0].text, "first");
        });
    };
    assert_page(&shell);
    assert_eq!(pair.granted(), 39);
    shell.window_event(WindowEvent::Back(generation, Tab::Chat), now);
    let back = shell.panel().expect("the dock was asked").opening.id();
    shell.typed(TypingEvent::Shown(back), now);
    shell.typed(TypingEvent::Activated(back), now);
    let returned = chat::Visit::new(chat::Host::Panel(back));
    input(&mut shell, &returned, chat::Input::Enter);
    input(&mut shell, &window, chat::Input::Leave);
    assert_page(&shell);
    input(&mut shell, &window, chat::Input::Latest);
    assert_eq!(
        page_request(),
        None,
        "a retired window cannot reload the tail"
    );
    input(&mut shell, &returned, chat::Input::Leave);
    input(&mut shell, &returned, chat::Input::Latest);
    assert_eq!(page_request(), None, "a retired tab cannot reload the tail");
}

#[test]
fn a_refused_chat_read_closes_its_pair_and_withdraws_history_immediately() {
    use kumochi_shell_core::threads::chat::{Notice, Row, RowKey};
    let (mut shell, _) = placed(LinkHandle::detached(), Instant::now());
    let pair = session(1);
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    shell.chat_input(chat::Visit::new(chat::Host::Panel(1)), chat::Input::Enter);
    shell.chat_settle(Instant::now());
    assert!(!pair.open());
    assert!(
        shell
            .owed
            .iter()
            .any(|o| matches!(o, Owed::Act(Act::End(_, s)) if s.generation() == 1))
    );
    shell.chat.read(|_, rows, _| {
        assert_eq!(
            rows.rows(),
            &[(RowKey::Notice(Notice::Unavailable, None), Row::Notice)]
        );
    });
}

#[cfg(windows)]
#[test]
fn contended_chat_reads_leave_the_pair_and_slots_available_for_one_retry() {
    use kumochi_shell_core::link::fixture::{attended, connected, next, patient, with_outbox_held};
    use kumochi_shell_core::runs::MODEL_READ_RETRY;

    let pipe = attended("chat-read-retry");
    let pair = connected(next(&patient(pipe.events.clone())));
    let now = Instant::now();
    let (mut shell, _) = placed(pipe.handle.clone(), now);
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    let _ = shell.apply(settings_at(pair.generation(), DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    shell.chat_input(chat::Visit::new(chat::Host::Panel(1)), chat::Input::Enter);
    let wakes = |shell: &Shell| {
        shell
            .owed
            .iter()
            .filter_map(|owed| match owed {
                Owed::Next(Next::Wake(at)) => Some(*at),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    with_outbox_held(&pipe.handle, &pair, || {
        shell.chat_settle(now);
        shell.chat_settle(now);
        assert!(pair.open(), "contention is not a failed send");
        shell
            .chat
            .read(|threads, _, _| assert!(!threads.owns_request(1)));
    });
    let retry = now + Duration::from_millis(16);
    assert_eq!(wakes(&shell), [now + MODEL_READ_RETRY, retry]);
    shell.chat_settle(retry);
    shell.chat.read(|threads, _, _| {
        assert!(
            threads.owns_request(1),
            "the retry claimed the first request slot"
        );
    });
    pipe.handle.end(&pair);
    assert!(pipe.link.join().expect("the ended pair joins"));
}

#[test]
fn chat_classifies_early_stream_credit_and_does_not_remap_on_text_growth() {
    use kumochi_protocol::message::Content;
    let mut shell = Shell::new(LinkHandle::detached());
    let pair = session(1);
    let _ = shell.apply(LinkEvent::Connected(pair.clone()));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    let delta = |generation, word: &str, bytes| LinkEvent::Data {
        generation,
        message: DataToShell::AssistantText {
            run: RunId(7),
            delta: Content::from(word),
        },
        bytes,
    };
    let _ = shell.apply(delta(1, "one", 7));
    assert_eq!(pair.granted(), 0);
    let state = |generation, phase| LinkEvent::RunState {
        generation,
        run: RunId(7),
        thread: ThreadId(1),
        phase,
        origin: None,
        error: None,
    };
    let _ = shell.apply(state(2, Phase::Answering));
    assert_eq!(pair.granted(), 0);
    let _ = shell.apply(state(1, Phase::Answering));
    assert_eq!(pair.granted(), 7);
    assert!(shell.chat.writing());
    let version = shell.chat.version();
    let _ = shell.apply(delta(1, " two", 9));
    assert_eq!(pair.granted(), 16);
    assert_eq!(shell.chat.version(), version);
    shell
        .chat
        .read(|_, _, shown| assert_eq!(shown.expect("visible run").text, "one two"));
    let _ = shell.apply(state(1, Phase::Interrupted));
    assert!(!shell.chat.writing());
    let _ = shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let _ = shell.apply(delta(1, " stale", 12));
    assert_eq!(pair.granted(), 16);
    shell.chat.read(|_, _, shown| assert_eq!(shown, None));
}

/// The tray's Settings item opens the window at the row it names. Mutation: drop the target and
/// open the tab alone.
#[test]
fn the_trays_settings_destination_opens_the_window_on_its_row() {
    use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};

    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    profile(&mut shell, 1);
    let target = SettingsTarget::Row(Row::ShowScreen);
    assert!(pick(&mut shell, Pick::Settings(target), now).is_none());
    let window = shell
        .popout()
        .expect("the tray's Settings opens the window");
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Window(WindowAsk::Show {
            generation,
            landing: Landing::Settings(landed),
        })) if *generation == window.generation && *landed == target
    )));
}

#[test]
fn only_the_explicit_request_opens_the_panel() {
    let now = Instant::now();
    let mut unplaced = Shell::new(LinkHandle::detached());
    assert!(open(&mut unplaced).is_empty(), "no dock to open against");
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    let place = pick(&mut shell, Pick::Position(DockPosition::TopLeft), now).expect("moved");
    assert!(shell.native(answered(&place), now).is_none());
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    assert!(shell.apply(settings_at(1, DockPosition::TopLeft)).is_none());
    assert!(
        shell
            .apply(LinkEvent::State(LinkState::Reconnecting))
            .is_some()
    );
    assert!(pick(&mut shell, Pick::Retry(1), now).is_none());
    assert!(owed(&mut shell).is_empty(), "nothing passive opens it");
    assert_eq!(open(&mut shell), ["Open { opening: 1, position: TopLeft }"]);
    assert!(open(&mut shell).is_empty(), "once until it closes");
}

#[test]
fn a_minimized_popout_restores_on_chat_and_a_refused_back_keeps_it() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    profile(&mut shell, 1);
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
    open(&mut shell);
    shell.typed(TypingEvent::Shown(1), now);
    shell.typed(TypingEvent::Activated(1), now);
    shell.owed.clear();
    shell.window_event(WindowEvent::Open(1, Tab::Settings), now);
    let window = shell.popout().expect("asked");
    let generation = window.generation;
    assert!(!window.shown);
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Window(WindowAsk::Show { generation: current, landing: Landing::Tab(Tab::Settings), .. })) if *current == generation
    )));
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    assert!(shell.panel().is_none(), "window took the foreground");
    shell.window_event(
        WindowEvent::Report(generation, WindowReport::Minimized),
        now,
    );
    assert!(
        !shell.window_admitted(generation),
        "minimized does not own input"
    );
    assert!(shell.panel().is_none(), "the dock has no typing panel");
    shell.owed.clear();
    shell.native(NativeEvent::Picked(Pick::Open), now);
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Window(WindowAsk::Show { generation: current, landing: Landing::Tab(Tab::Chat), .. })) if *current == generation
    )));
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    shell.owed.clear();
    shell.window_event(WindowEvent::Back(generation, Tab::Tasks), now);
    let first = shell.panel().expect("Back asked for a panel").opening.id();
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Typing(TypingAsk::Back { opening, tab: Tab::Tasks, .. })) if *opening == first
    )));
    shell.typed(TypingEvent::Shown(first), now);
    assert!(
        shell.window_admitted(generation),
        "show alone did not hand over"
    );
    shell.typed(TypingEvent::Refused(first), now);
    shell.typed(TypingEvent::Activated(first), now);
    assert!(
        shell.window_admitted(generation),
        "refusal fenced late activation"
    );
    assert!(shell.panel().is_none());
    assert!(
        !shell
            .owed
            .iter()
            .any(|owed| matches!(owed, Owed::Next(Next::Window(WindowAsk::Hide(_)))))
    );
    shell.window_event(WindowEvent::Back(generation, Tab::Tasks), now);
    let next = shell.panel().expect("a fresh Back attempt").opening.id();
    assert_ne!(first, next);
    shell.typed(TypingEvent::Shown(next), now);
    shell.typed(TypingEvent::Activated(next), now);
    assert!(shell.panel().is_some_and(|p| p.activated));
    assert_eq!(
        shell.popout(),
        None,
        "only confirmed Back retires the window"
    );
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Window(WindowAsk::Hide(current))) if *current == generation
    )));
    assert!(
        shell.window_hiding(),
        "it must still be covered until hidden"
    );
    shell.window_event(WindowEvent::Report(generation, WindowReport::Closed), now);
    assert!(!shell.window_hiding());
}

/// What the events so far asked to keep of the window for the next start, in order.
fn kept(shell: &mut Shell) -> Vec<bool> {
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::KeepWindow(open)) => Some(open),
            _ => None,
        })
        .collect()
}

/// The window asks to be shown on `tab` and reports it shown; its generation.
fn shown_window(shell: &mut Shell, tab: Tab, now: Instant) -> Generation {
    shell.native(NativeEvent::Picked(Pick::Window(tab)), now);
    let generation = shell.popout().expect("asked").generation;
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    generation
}

#[test]
fn an_unconfirmed_popout_hide_does_not_settle_a_different_opening() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    profile(&mut shell, 1);
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
    let a = shown_window(&mut shell, Tab::Chat, now);
    shell.window_event(WindowEvent::Back(a, Tab::Tasks), now);
    let panel = shell.panel().expect("Back asked for a panel").opening.id();
    shell.surface(Event::OpenWindow(Tab::Settings), now);
    shell.typed(TypingEvent::Shown(panel), now);
    shell.typed(TypingEvent::Activated(panel), now);
    let b = shell
        .popout()
        .expect("Settings waited for the panel")
        .generation;
    assert_ne!(a, b);
    assert!(shell.window_hiding());

    shell.window_event(WindowEvent::HideUnconfirmed(a), now);
    assert_eq!(shell.popout().map(|w| w.generation), Some(b));
    shell.window_event(WindowEvent::Report(b, WindowReport::Closed), now);
    assert_eq!(shell.popout(), None);
    assert!(
        shell
            .panel()
            .is_some_and(|p| p.activated && p.opening.id() == panel)
    );
    assert!(shell.window_hiding(), "B cannot clear A's withdrawal");
}

#[test]
fn an_unconfirmed_popout_hide_ends_the_current_intent_but_keeps_withdrawal() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    profile(&mut shell, 1);
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
    let a = shown_window(&mut shell, Tab::Chat, now);
    shell.window_event(WindowEvent::Close(a), now);
    shell.window_event(WindowEvent::HideUnconfirmed(a), now);
    assert_eq!(shell.popout(), None, "the pump no longer waits for A");
    assert!(shell.window_hiding(), "withdrawal was not confirmed");
    shell.surface(Event::OpenWindow(Tab::Settings), now);
    let b = shell
        .popout()
        .expect("the new request was processed")
        .generation;
    assert_ne!(a, b);
    shell.window_event(WindowEvent::Report(b, WindowReport::Closed), now);
    assert_eq!(shell.popout(), None);
    assert!(shell.window_hiding());
}

/// The window is kept once it arrives and until the user closes it or goes back to the dock,
/// minimized or not; a quit closes it without a word, so the next start finds it open. Mutations:
/// keep an asked window that never arrived; forget a minimized one; keep a closed one; forget it
/// as the quit closes it.
#[test]
fn the_window_is_kept_while_it_is_open_and_a_quit_leaves_it_kept() {
    let now = Instant::now();
    let mut shell = asked_to_reopen(now);
    shell.native(NativeEvent::Picked(Pick::Window(Tab::Chat)), now);
    assert_eq!(kept(&mut shell), [false; 0], "asked, not arrived");
    let generation = shell.popout().expect("asked").generation;
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    shell.window_event(
        WindowEvent::Report(generation, WindowReport::Minimized),
        now,
    );
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    shell.window_event(WindowEvent::Report(generation, WindowReport::Closed), now);
    assert_eq!(kept(&mut shell), [true, false]);

    let generation = shown_window(&mut shell, Tab::Settings, now);
    let (told, _settled) = async_channel::bounded(1);
    shell.native(NativeEvent::Quitting(told), now);
    shell.window_event(WindowEvent::Report(generation, WindowReport::Closed), now);
    assert_eq!(kept(&mut shell), [true], "the quit's close keeps it");
}

/// Where the system never brings an app's windows back, the record is neither read at the profile
/// nor kept while the window is open, at its close or at a quit; where it does, the same events
/// read it and keep it. Mutations: read it there; keep it there; ignore the start it's given.
#[test]
fn a_system_that_never_reopens_keeps_no_window_record() {
    let record = |reopen| {
        let now = Instant::now();
        let (mut shell, _) = place(Shell::reopening(LinkHandle::detached(), reopen), now);
        assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
        assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
        let generation = shown_window(&mut shell, Tab::Chat, now);
        shell.window_event(WindowEvent::Report(generation, WindowReport::Closed), now);
        let generation = shown_window(&mut shell, Tab::Settings, now);
        let (told, _settled) = async_channel::bounded(1);
        shell.native(NativeEvent::Quitting(told), now);
        shell.window_event(WindowEvent::Report(generation, WindowReport::Closed), now);
        shell
            .owed
            .drain(..)
            .filter_map(|owed| match owed {
                Owed::Next(Next::ReadKeptWindow) => Some("read".to_owned()),
                Owed::Next(Next::KeepWindow(open)) => Some(format!("keep {open}")),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        record(Reopen::Unread),
        ["read", "keep true", "keep false", "keep true"]
    );
    assert_eq!(record(Reopen::Never), [""; 0]);
}

/// Going back to the dock closes the window, so it isn't kept.
#[test]
fn back_to_the_dock_forgets_the_window() {
    let now = Instant::now();
    let mut shell = asked_to_reopen(now);
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
    let generation = shown_window(&mut shell, Tab::Chat, now);
    shell.window_event(WindowEvent::Back(generation, Tab::Chat), now);
    let opening = shell.panel().expect("Back asked for a panel").opening.id();
    shell.typed(TypingEvent::Shown(opening), now);
    shell.typed(TypingEvent::Activated(opening), now);
    shell.window_event(WindowEvent::Report(generation, WindowReport::Closed), now);
    assert_eq!(kept(&mut shell), [true, false]);
}

/// What the events so far owed the root: the place asked, if any, and the tabs the window was
/// asked to show on, in order.
fn place_and_shows(shell: &mut Shell) -> (Option<Post>, Vec<Tab>) {
    let (mut place, mut shows) = (None, Vec::new());
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::Post(post)) => place = Some(post),
            Owed::Next(Next::Window(WindowAsk::Show { landing, .. })) => shows.push(landing.tab()),
            _ => {}
        }
    }
    (place, shows)
}

/// How often the events so far asked the root to read the window the last run left open.
fn reads(shell: &mut Shell) -> usize {
    shell
        .owed
        .drain(..)
        .filter(|owed| matches!(owed, Owed::Next(Next::ReadKeptWindow)))
        .count()
}

/// The record is read once this start's profile is open: its link is up, so it owns the
/// instance, and an ordinary settings view came. A launch refused before that leaves it for the
/// next. Mutations: read it at mount, or on a link with no profile yet; read it on every
/// connection.
#[test]
fn the_window_left_open_is_read_once_the_profile_is_open() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert_eq!(reads(&mut shell), 0, "no link yet");
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
    assert_eq!(reads(&mut shell), 0, "no profile yet");
    assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
    assert_eq!(reads(&mut shell), 1);
    assert!(
        shell
            .apply(LinkEvent::State(LinkState::Reconnecting))
            .is_some()
    );
    assert!(shell.apply(LinkEvent::Connected(session(2))).is_some());
    assert!(shell.apply(settings_at(2, DockPosition::Center)).is_none());
    assert_eq!(reads(&mut shell), 0, "a reconnection");
}

/// A window the last run left open comes back on Chat once, whichever of the record's answer,
/// the settings and the dock's placement comes last, the placement's geometry before its receipt
/// as the Mac sends them or after; an answer nobody asked for opens nothing. Mutations: open it
/// before the dock is placed or before settings arrive; take an unasked answer; open it twice;
/// open it on another tab; miss it when the receipt, the geometry, the settings or the answer
/// comes last.
#[test]
fn a_left_open_window_reopens_on_chat_once_whatever_comes_last() {
    #[derive(Clone, Copy, Debug)]
    enum Step {
        Answer,
        Settings,
        Placed { geometry_first: bool },
    }
    let now = Instant::now();
    for geometry_first in [true, false] {
        let dock = Step::Placed { geometry_first };
        for order in [
            [Step::Settings, Step::Answer, dock],
            [Step::Settings, dock, Step::Answer],
            [dock, Step::Settings, Step::Answer],
        ] {
            let mut shell = Shell::new(LinkHandle::detached());
            let bind = shell.start(WIRED, now).expect("wired");
            assert!(shell.native(answered(&bind), now).is_none(), "bound");
            assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
            shell.native(NativeEvent::ReopenWindow, now);
            let mut place = None;
            for (at, step) in order.into_iter().enumerate() {
                match step {
                    Step::Answer => {
                        shell.native(NativeEvent::ReopenWindow, now);
                    }
                    Step::Settings => {
                        assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
                    }
                    Step::Placed { geometry_first } => {
                        let post = place
                            .take()
                            .or_else(|| shell.settings(Position::Center, now))
                            .expect("the place");
                        let geometry = NativeEvent::DockPlaced(Some(peek_at(1.0).0));
                        if geometry_first {
                            shell.native(geometry, now);
                            assert!(shell.native(answered(&post), now).is_none(), "placed");
                        } else {
                            assert!(shell.native(answered(&post), now).is_none(), "placed");
                            shell.native(geometry, now);
                        }
                    }
                }
                let (asked, shows) = place_and_shows(&mut shell);
                place = place.or(asked);
                let want: &[Tab] = if at == 2 { &[Tab::Chat] } else { &[] };
                assert_eq!(shows, want, "{order:?} at {step:?}");
            }

            let generation = shell.popout().expect("reopened").generation;
            shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
            shell.window_event(WindowEvent::Report(generation, WindowReport::Closed), now);
            shell.native(NativeEvent::ReopenWindow, now);
            shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
            assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
            assert_eq!(
                place_and_shows(&mut shell).1,
                Vec::<Tab>::new(),
                "{order:?}: once"
            );
        }
    }
}

/// A placed shell whose profile is open and whose record the root was asked to read.
fn asked_to_reopen(now: Instant) -> Shell {
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
    assert_eq!(reads(&mut shell), 1);
    shell
}

/// The answer comes late: a window the user opened since, or a quit begun since, wins over it.
/// Mutations: let the answer open over a newer window action; open it once a quit has begun.
#[test]
fn a_newer_window_action_or_a_quit_ends_a_pending_reopen() {
    let now = Instant::now();
    let mut opened = asked_to_reopen(now);
    let generation = shown_window(&mut opened, Tab::Settings, now);
    opened.window_event(WindowEvent::Report(generation, WindowReport::Closed), now);
    place_and_shows(&mut opened);
    opened.native(NativeEvent::ReopenWindow, now);
    assert_eq!(
        place_and_shows(&mut opened).1,
        Vec::<Tab>::new(),
        "opened since"
    );

    let mut quitting = asked_to_reopen(now);
    assert!(quitting.link.begin_quit());
    quitting.native(NativeEvent::ReopenWindow, now);
    assert_eq!(quitting.popout(), None, "quitting");
}

/// The close is the user's as they press it: a quit right behind it, before the hide is proved,
/// leaves the window closed for the next start. Mutation: keep the window until its hide is
/// proved.
#[test]
fn a_close_then_a_quick_quit_leaves_the_window_closed() {
    let now = Instant::now();
    let mut shell = asked_to_reopen(now);
    let generation = shown_window(&mut shell, Tab::Chat, now);
    shell.window_event(WindowEvent::Close(generation), now);
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).0)), now);
    let (told, _settled) = async_channel::bounded(1);
    shell.native(NativeEvent::Quitting(told), now);
    shell.window_event(WindowEvent::Report(generation, WindowReport::Closed), now);
    assert_eq!(kept(&mut shell), [true, false]);
}

/// What the events so far asked of the record, in order.
fn storage(shell: &mut Shell) -> Vec<String> {
    shell
        .owed
        .drain(..)
        .filter_map(|owed| match owed {
            Owed::Next(Next::ReadKeptWindow) => Some("read".to_owned()),
            Owed::Next(Next::KeepWindow(open)) => Some(format!("keep {open}")),
            _ => None,
        })
        .collect()
}

/// Before this start's profile is open the tray's Open as window and Settings open nothing: the
/// window would load the storage and write a record the start would then read as the last
/// run's. Mutation: let the tray open the window before the profile.
#[test]
fn the_tray_opens_no_window_before_the_profile() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    for tab in [Tab::Chat, Tab::Settings] {
        shell.native(NativeEvent::Picked(Pick::Window(tab)), now);
        assert_eq!(shell.popout(), None, "{tab:?}");
    }
    assert_eq!(storage(&mut shell), [""; 0]);
    assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
    shell.native(NativeEvent::Picked(Pick::Window(Tab::Settings)), now);
    assert!(shell.popout().is_some(), "the profile is open");
}

/// Before this start's profile is open no route opens the window, the dock panel's handoff
/// included: the window would load the profile's placement from `NativeShell`'s storage. The panel
/// the user chose still ends the reopen, and the record is read once the profile opens. Mutations:
/// let a window open before the profile; let one open on a Settings row.
#[test]
fn the_panel_hands_no_window_over_before_the_profile() {
    use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};

    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.native(NativeEvent::Picked(Pick::Open), now);
    assert_eq!(owed(&mut shell), ["Open { opening: 1, position: Center }"]);
    active(&mut shell, 1);
    shell.window_event(WindowEvent::Open(1, Tab::Settings), now);
    assert_eq!(shell.popout(), None);
    assert_eq!(place_and_shows(&mut shell).1, Vec::<Tab>::new());
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    shell.surface(SurfaceEvent::OpenWindow(Tab::Chat), now);
    let row = SettingsTarget::Row(Row::ShowScreen);
    shell.surface(SurfaceEvent::OpenSettings(row), now);
    assert_eq!(shell.popout(), None, "the link alone");
    assert_eq!(place_and_shows(&mut shell).1, Vec::<Tab>::new());
    assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
    assert_eq!(storage(&mut shell), ["read"]);
    shell.native(NativeEvent::ReopenWindow, now);
    assert_eq!(place_and_shows(&mut shell).1, Vec::<Tab>::new());
}

/// Choosing the dock's panel while the answer is out ends the reopen: a late yes doesn't put the
/// window over it. Mutation: let a late answer reopen over a panel the user opened.
#[test]
fn opening_the_panel_ends_a_pending_reopen() {
    let now = Instant::now();
    let mut shell = asked_to_reopen(now);
    shell.native(NativeEvent::Picked(Pick::Open), now);
    assert_eq!(owed(&mut shell), ["Open { opening: 1, position: Center }"]);
    active(&mut shell, 1);
    shell.native(NativeEvent::ReopenWindow, now);
    assert_eq!(shell.popout(), None);
}

/// Welcome isn't done: the window waits under it, and opens on Chat once settings say it is.
#[test]
fn a_left_open_window_waits_for_welcome() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    let LinkEvent::Settings {
        generation,
        mut view,
        answer,
    } = settings_at(1, DockPosition::Center)
    else {
        unreachable!("settings")
    };
    view.onboarded = false;
    assert!(
        shell
            .apply(LinkEvent::Settings {
                generation,
                view,
                answer
            })
            .is_none()
    );
    shell.native(NativeEvent::ReopenWindow, now);
    assert_eq!(shell.popout(), None);
    owed(&mut shell);
    assert!(shell.apply(settings_at(1, DockPosition::Center)).is_none());
    assert_eq!(
        place_and_shows(&mut shell).1,
        [Tab::Chat],
        "Welcome is done"
    );
}

#[test]
fn reopening_the_app_twice_before_settings_opens_one_panel_unless_quitting() {
    let now = Instant::now();
    for quitting in [false, true] {
        let (mut shell, _) = placed(LinkHandle::detached(), now);
        shell.native(NativeEvent::ReopenApp, now);
        shell.native(NativeEvent::ReopenApp, now);
        assert_eq!(owed(&mut shell), Vec::<String>::new());
        shell.apply(LinkEvent::Connected(session(1)));
        if quitting {
            shell.link.begin_quit();
        }
        shell.apply(settings_at(1, DockPosition::Center));
        let asks = owed(&mut shell);
        if quitting {
            assert_eq!(asks, Vec::<String>::new());
        } else {
            assert_eq!(asks, ["Reopen { opening: 1, position: Center }"]);
        }
        shell.native(NativeEvent::ReopenApp, now);
        assert_eq!(owed(&mut shell), Vec::<String>::new());
    }
}

#[test]
fn reopening_before_placement_waits_for_the_dock_once() {
    let now = Instant::now();
    let mut shell = Shell::new(LinkHandle::detached());
    let bind = shell.start(WIRED, now).expect("wired");
    shell.native(answered(&bind), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::Center));
    let place = place_and_shows(&mut shell).0.expect("place");
    shell.native(NativeEvent::ReopenApp, now);
    assert_eq!(owed(&mut shell), Vec::<String>::new());
    shell.native(answered(&place), now);
    assert_eq!(
        owed(&mut shell),
        ["Reopen { opening: 1, position: Center }"]
    );
}

#[test]
fn reopening_during_reconnect_neither_changes_a_tray_open_nor_replays_after_close() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    profile(&mut shell, 1);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.owed.clear();
    shell.native(NativeEvent::ReopenApp, now);
    shell.native(NativeEvent::Picked(Pick::Open), now);
    assert_eq!(owed(&mut shell), ["Open { opening: 1, position: Center }"]);
    active(&mut shell, 1);
    assert_eq!(
        typed(&mut shell, [TypingEvent::Escape(1)]),
        ["Hide { opening: 1, restore: false }"]
    );
    shell.apply(LinkEvent::Connected(session(2)));
    shell.apply(settings_at(2, DockPosition::Center));
    assert_eq!(owed(&mut shell), Vec::<String>::new());
}

#[test]
fn a_tray_open_requires_a_placed_dock_and_escape_never_restores_the_taskbar() {
    let now = Instant::now();
    let mut absent = Shell::new(LinkHandle::detached());
    absent.native(NativeEvent::TrayClicked, now);
    assert_eq!(owed(&mut absent).len(), 0);

    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.native(NativeEvent::Picked(Pick::Open), now);
    assert_eq!(owed(&mut shell), ["Open { opening: 1, position: Center }"]);
    active(&mut shell, 1);
    shell.native(NativeEvent::Picked(Pick::Open), now);
    assert!(
        owed(&mut shell).is_empty(),
        "menu Open is not the icon toggle"
    );
    assert_eq!(
        typed(&mut shell, [TypingEvent::Escape(1)]),
        ["Hide { opening: 1, restore: false }"]
    );
}

#[test]
fn a_refused_opening_closes_and_the_next_gets_a_new_opening() {
    let (mut shell, _) = placed(LinkHandle::detached(), Instant::now());
    assert_eq!(open(&mut shell), ["Open { opening: 1, position: Center }"]);
    let refused = [TypingEvent::Shown(1), TypingEvent::Refused(1)];
    assert_eq!(
        typed(&mut shell, refused),
        ["Hide { opening: 1, restore: false }"]
    );
    assert_eq!(open(&mut shell), ["Open { opening: 2, position: Center }"]);
}

#[test]
fn only_a_dismissal_gives_the_foreground_back() {
    let (mut shell, _) = placed(LinkHandle::detached(), Instant::now());
    assert_eq!(open(&mut shell).len(), 1);
    active(&mut shell, 1);
    assert_eq!(
        typed(&mut shell, [TypingEvent::Deactivated(1, Front::Other)]),
        ["Hide { opening: 1, restore: false }"]
    );
    assert_eq!(open(&mut shell).len(), 1);
    active(&mut shell, 2);
    assert_eq!(
        typed(&mut shell, [TypingEvent::Escape(2)]),
        ["Hide { opening: 2, restore: true }"]
    );
}

#[test]
fn escape_stops_a_streaming_answer_before_it_dismisses_the_panel() {
    let (link, stops) = recording();
    let (mut shell, _) = placed(link, Instant::now());
    let _ = shell.apply(LinkEvent::Connected(session(1)));
    let _ = shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    let _ = shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(1),
        phase: Phase::Answering,
        error: None,
        origin: None,
    });
    assert_eq!(shell.chat.runs().stoppable(), Some(RunId(5)));
    assert_eq!(
        typed(&mut shell, [TypingEvent::Escape(1)]),
        Vec::<String>::new()
    );
    assert!(matches!(
        controls(&stops).as_slice(),
        [ControlToBrain::Stop { run: RunId(5), .. }]
    ));
    assert_eq!(
        typed(&mut shell, [TypingEvent::Escape(1)]),
        ["Hide { opening: 1, restore: true }"]
    );
    assert_eq!(controls(&stops), []);
}

/// Esc's stop of a speaking run stops its speech as well, once the brain took the stop.
/// Mutation: leave the speaker stop unqueued when the brain takes the run's stop.
#[test]
fn escape_stops_a_speaking_run_at_the_speaker_once_the_brain_took_its_stop() {
    let (link, stops) = recording();
    let (mut shell, _) = placed(link, Instant::now());
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::Center));
    let (commands, _tail) = shell.link.output().scripted(1);
    open(&mut shell);
    active(&mut shell, 1);
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(1),
        phase: Phase::Answering,
        error: None,
        origin: None,
    });
    assert!(commands.try_recv().is_err(), "nothing stops before the Esc");
    typed(&mut shell, [TypingEvent::Escape(1)]);
    assert!(matches!(
        controls(&stops).as_slice(),
        [ControlToBrain::Stop { run: RunId(5), .. }]
    ));
    assert_eq!(commands.try_recv(), Ok(Command::Stop(RunId(5))));
}

/// Esc's stop of a speaking run that the brain's queue refuses stops that run's playback, then
/// seals and ends the pair. Mutation: leave the playback when a refused stop seals the pair.
#[cfg(all(windows, debug_assertions))]
#[test]
fn a_refused_stop_stops_the_run_s_playback_before_the_pair_ends() {
    let (link, stops) = recording();
    let (mut shell, _) = placed(link, Instant::now());
    let pair = session(1);
    pair.playing_for_tests(RunId(5));
    shell.apply(LinkEvent::Connected(pair.clone()));
    shell.apply(settings_at(1, DockPosition::Center));
    open(&mut shell);
    active(&mut shell, 1);
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(1),
        phase: Phase::Answering,
        error: None,
        origin: None,
    });
    assert_eq!(pair.playback_stop_requested(RunId(5)), Some(false));
    drop(stops);
    let owed = typed(&mut shell, [TypingEvent::Escape(1)]);
    assert_eq!(pair.playback_stop_requested(RunId(5)), Some(true));
    assert!(!pair.open(), "the refused stop sealed the pair");
    assert_eq!(owed, ["end"], "and ends it");
}

#[test]
fn a_deactivation_before_the_activation_keeps_the_panel() {
    let (mut shell, _) = placed(LinkHandle::detached(), Instant::now());
    assert_eq!(open(&mut shell).len(), 1);
    let early = [
        TypingEvent::Shown(1),
        TypingEvent::Deactivated(1, Front::Other),
    ];
    assert_eq!(typed(&mut shell, early).len(), 0);
    assert_eq!(typed(&mut shell, [TypingEvent::Activated(1)]).len(), 0);
    assert_eq!(
        typed(&mut shell, [TypingEvent::Deactivated(1, Front::Ours)]).len(),
        0
    );
    assert_eq!(
        typed(&mut shell, [TypingEvent::Deactivated(1, Front::Other)]),
        ["Hide { opening: 1, restore: false }"]
    );
}

#[test]
fn leaving_active_chat_retargets_the_picture_directly_to_the_bar() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    let dock = DockGeometry::new(
        Position::Center,
        [0, 0, 1440, 900],
        1.0,
        Some(Visibility::Rest),
    )
    .expect("valid monitor");
    shell.native(NativeEvent::DockPlaced(Some(dock)), now);
    shell.native(NativeEvent::OpenTyping, now);
    shell.native(NativeEvent::Typing(TypingEvent::Shown(1)), now);
    shell.native(NativeEvent::Typing(TypingEvent::Activated(1)), now);
    let covered = DockGeometry {
        panel: Some(1),
        visibility: None,
        ..dock
    };
    shell.native(NativeEvent::DockPlaced(Some(covered)), now);
    shell.owed.clear();
    shell.native(
        NativeEvent::Typing(TypingEvent::Deactivated(1, Front::Other)),
        now,
    );
    let published: Vec<_> = shell
        .owed
        .iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::Present(want)) => Some((want.panel, want.peek)),
            _ => None,
        })
        .collect();
    assert_eq!(published, [(None, Some(Visibility::Rest))]);
}

#[test]
fn nothing_hides_the_panel_before_it_shows() {
    let (mut shell, _) = placed(LinkHandle::detached(), Instant::now());
    assert_eq!(open(&mut shell).len(), 1);
    let early = [
        TypingEvent::Escape(1),
        TypingEvent::Activated(1),
        TypingEvent::Deactivated(1, Front::Other),
    ];
    assert!(typed(&mut shell, early).is_empty(), "still asked");
    assert_eq!(
        typed(&mut shell, [TypingEvent::Refused(1)]),
        ["Hide { opening: 1, restore: false }"]
    );
    assert_eq!(open(&mut shell), ["Open { opening: 2, position: Center }"]);
}

#[test]
fn an_older_openings_report_changes_nothing() {
    let (mut shell, _) = placed(LinkHandle::detached(), Instant::now());
    assert_eq!(open(&mut shell).len(), 1);
    assert_eq!(
        typed(&mut shell, [TypingEvent::Refused(1)]),
        ["Hide { opening: 1, restore: false }"]
    );
    assert_eq!(open(&mut shell).len(), 1);
    let stale = [
        TypingEvent::Shown(1),
        TypingEvent::Activated(1),
        TypingEvent::Escape(1),
        TypingEvent::Refused(1),
    ];
    assert_eq!(typed(&mut shell, stale).len(), 0);
    active(&mut shell, 2);
    assert_eq!(
        typed(&mut shell, [TypingEvent::Deactivated(2, Front::Other)]),
        ["Hide { opening: 2, restore: false }"],
        "opening 2 stands"
    );
}

#[test]
fn an_older_openings_report_cannot_move_its_successor() {
    let (mut shell, _) = placed(LinkHandle::detached(), Instant::now());
    assert_eq!(open(&mut shell).len(), 1);
    assert_eq!(
        typed(&mut shell, [TypingEvent::Refused(1)]),
        ["Hide { opening: 1, restore: false }"]
    );
    assert_eq!(open(&mut shell).len(), 1);
    let asked = [TypingEvent::Shown(1), TypingEvent::Escape(2)];
    assert!(typed(&mut shell, asked).is_empty(), "still asked");
    let shown = [
        TypingEvent::Shown(2),
        TypingEvent::Activated(1),
        TypingEvent::Deactivated(2, Front::Other),
    ];
    assert!(typed(&mut shell, shown).is_empty(), "not activated");
    let active = [
        TypingEvent::Activated(2),
        TypingEvent::Deactivated(1, Front::Other),
        TypingEvent::Escape(1),
    ];
    assert!(typed(&mut shell, active).is_empty(), "still active");
    assert_eq!(
        typed(&mut shell, [TypingEvent::Escape(2)]),
        ["Hide { opening: 2, restore: true }"],
        "opening 2 stands"
    );
}

#[test]
fn the_quit_closes_the_panel_once_without_giving_the_foreground_back() {
    let now = Instant::now();
    let (mut asked, _) = placed(LinkHandle::detached(), now);
    assert_eq!(open(&mut asked).len(), 1);
    let (told, _settled) = async_channel::bounded(1);
    let retire = asked
        .native(NativeEvent::Quitting(told), now)
        .expect("the retire");
    assert_eq!(retire.request.op, Op::Retire);
    assert_eq!(owed(&mut asked), ["Hide { opening: 1, restore: false }"]);
    assert!(asked.close_surfaces().iter().all(Option::is_none), "once");
    assert!(open(&mut asked).is_empty(), "nothing opens after the quit");

    let (mut shown, _) = placed(LinkHandle::detached(), now);
    assert_eq!(open(&mut shown).len(), 1);
    active(&mut shown, 1);
    let (told, _settled) = async_channel::bounded(1);
    assert!(shown.native(NativeEvent::Quitting(told), now).is_some());
    assert_eq!(owed(&mut shown), ["Hide { opening: 1, restore: false }"]);
    assert!(
        typed(&mut shown, [TypingEvent::Escape(1)]).is_empty(),
        "final"
    );
}

/// The dock's keys' `effect` from the dispatcher armed `stamp`th, which asks nothing of the binding.
fn keyed(shell: &mut Shell, stamp: u64, effect: KeyEffect) {
    let keys = NativeEvent::Keys { stamp, effect };
    assert!(shell.native(keys, Instant::now()).is_none());
}

#[test]
fn fullscreen_at_placement_keeps_the_bar_hidden_and_a_live_peek_closes() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    let hidden = DockGeometry::new(Position::Center, [0, 0, 800, 600], 1.0, None).expect("fits");
    let fullscreen = NativeEvent::Fullscreen(Primary::Fullscreen);
    shell.native(fullscreen, now);
    shell.native(NativeEvent::DockPlaced(Some(hidden)), now);
    assert_eq!(owed(&mut shell), ["placed"], "no initial bar reveal");

    keyed(&mut shell, 1, KeyEffect::OpenInput);
    keyed(&mut shell, 1, KeyEffect::Recognized(GestureId(7)));
    assert_eq!(shell.keys.current, Some(GestureId(7)));
    assert!(
        owed(&mut shell).is_empty(),
        "hold takes no surface, double tap is refused"
    );
    keyed(&mut shell, 1, KeyEffect::Ended(GestureId(7)));
    owed(&mut shell);

    shell.native(NativeEvent::Fullscreen(Primary::Clear), now);
    assert_eq!(owed(&mut shell), ["peek Some(Rest)"]);
    shell.native(
        NativeEvent::DockPlaced(Some(DockGeometry {
            visibility: Some(Visibility::Rest),
            ..hidden
        })),
        now,
    );
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    assert_eq!(owed(&mut shell), ["placed", "peek Some(Open)"]);

    shell.native(NativeEvent::Fullscreen(Primary::Fullscreen), now);
    assert_eq!(owed(&mut shell), ["peek None"]);

    shell.native(NativeEvent::Fullscreen(Primary::Unknown), now);
    assert_eq!(owed(&mut shell), ["peek Some(Rest)"], "unknown is clear");
    keyed(&mut shell, 1, KeyEffect::OpenInput);
    assert_eq!(
        owed(&mut shell),
        [
            "panel 1 mask Some(Rest)",
            "Open { opening: 1, position: Center }"
        ]
    );
    shell.native(NativeEvent::Fullscreen(Primary::Fullscreen), now);
    assert_eq!(
        owed(&mut shell),
        ["peek None", "Hide { opening: 1, restore: false }"]
    );
    shell.native(
        NativeEvent::DockPlaced(Some(DockGeometry {
            panel: Some(1),
            ..hidden
        })),
        now,
    );
    assert!(
        owed(&mut shell).is_empty(),
        "a late panel placement cannot paint over fullscreen"
    );
}

#[test]
fn passive_input_keeps_the_peek_but_only_an_explicit_request_opens_typing() {
    let now = Instant::now();
    let (link, _heard) = recording();
    let (mut shell, _) = placed(link, now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::Center));
    owed(&mut shell);
    let placed = DockGeometry::new(
        Position::TopCenter,
        [0, 0, 800, 600],
        1.0,
        Some(Visibility::Rest),
    );
    shell.native(NativeEvent::DockPlaced(placed), now);
    assert_eq!(owed(&mut shell), ["placed"]);
    shell.native(NativeEvent::PeekClicked, now);
    assert!(owed(&mut shell).is_empty(), "no card at rest");
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    assert_eq!(owed(&mut shell), ["peek Some(Open)"]);
    let held = hold_tests::listening(&mut shell, GestureId(7), now);
    owed(&mut shell);
    shell.native(NativeEvent::Pointer(PeekEvent::HoverLeft), now);
    shell.native(NativeEvent::Tick, now + Duration::from_secs(1));
    assert!(
        owed(&mut shell).is_empty(),
        "a listening hold keeps the peek after hover expires"
    );
    hold_tests::cancel(&mut shell, held, now + Duration::from_secs(1));
    assert_eq!(owed(&mut shell), ["peek Some(Rest)"]);
    let later = now + Duration::from_secs(2);
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), later);
    shell.native(NativeEvent::Pointer(PeekEvent::HoverLeft), later);
    assert_eq!(owed(&mut shell), ["peek Some(Open)", "wake"]);
    shell.native(NativeEvent::Tick, later + Duration::from_millis(259));
    assert_eq!(owed(&mut shell).len(), 0);
    shell.native(NativeEvent::Tick, later + Duration::from_millis(260));
    assert_eq!(owed(&mut shell), ["peek Some(Rest)"]);
    shell.native(
        NativeEvent::Pointer(PeekEvent::BarTapped),
        later + Duration::from_secs(1),
    );
    assert_eq!(owed(&mut shell), ["peek Some(Open)", "wake"]);
    shell.native(NativeEvent::PeekClicked, later + Duration::from_secs(1));
    assert!(owed(&mut shell).is_empty(), "a request is not an open mask");
    shell.native(
        NativeEvent::DockPlaced(placed.map(|g| DockGeometry {
            visibility: Some(Visibility::Open),
            ..g
        })),
        later + Duration::from_secs(1),
    );
    assert_eq!(owed(&mut shell), ["placed"]);
    shell.native(NativeEvent::PeekClicked, later + Duration::from_secs(1));
    assert_eq!(
        owed(&mut shell),
        [
            "panel 1 mask Some(Open)",
            "Open { opening: 1, position: TopCenter }"
        ]
    );
    assert_eq!(
        typed(&mut shell, [TypingEvent::Shown(1)]),
        ["panel 1 mask None"]
    );
    assert_eq!(
        typed(&mut shell, [TypingEvent::Escape(1)]),
        ["peek Some(Rest)", "Hide { opening: 1, restore: true }"]
    );
}

#[test]
fn an_accepted_failure_outlasts_the_leave_wake_without_restarting_on_replay() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::Center));
    let origin = DockGeometry::new(
        Position::Center,
        [0, 0, 800, 600],
        1.,
        Some(Visibility::Rest),
    )
    .expect("fits");
    shell.native(NativeEvent::DockPlaced(Some(origin)), now);
    owed(&mut shell);
    shell.native(NativeEvent::Pointer(PeekEvent::HoverEntered), now);
    shell.native(NativeEvent::Pointer(PeekEvent::HoverLeft), now);
    assert_eq!(owed(&mut shell), ["peek Some(Open)", "wake"]);
    let failure = |generation| LinkEvent::RunState {
        generation,
        thread: ThreadId(1),
        run: RunId(3),
        phase: Phase::Failed,
        error: None,
        origin: None,
    };
    shell.apply(failure(2));
    assert_eq!(owed(&mut shell).len(), 0);
    shell.apply(failure(1));
    let Run::Failed(at) = shell.kumo.facts.run else {
        panic!("accepted failure")
    };
    let end = at + Duration::from_secs(6);
    assert_eq!(told(&mut shell).1, [end]);
    let preview = DockGeometry {
        preview: Some(Position::BottomCenter),
        ..origin
    };
    shell.native(
        NativeEvent::DockPlaced(Some(preview)),
        at + Duration::from_millis(100),
    );
    assert_eq!(owed(&mut shell), ["placed", "peek Some(Rest)"]);
    shell.native(
        NativeEvent::DockPlaced(Some(origin)),
        at + Duration::from_millis(200),
    );
    assert_eq!(
        owed(&mut shell),
        ["placed", "peek Some(Open)"],
        "the original deadline is still armed"
    );
    shell.native(NativeEvent::Tick, now + Duration::from_millis(260));
    shell.apply(failure(1));
    assert!(
        owed(&mut shell).is_empty(),
        "a stale wake or repeated failure cannot replace the deadline"
    );
    shell.native(NativeEvent::Tick, end);
    assert_eq!(owed(&mut shell), ["peek Some(Rest)"]);
}

#[test]
fn an_older_dispatchers_or_another_holds_end_leaves_the_current_hold() {
    let (mut shell, _) = placed(LinkHandle::detached(), Instant::now());
    let (first, second) = (GestureId(1), GestureId(2));
    keyed(&mut shell, 1, KeyEffect::Recognized(first));
    keyed(&mut shell, 2, KeyEffect::Recognized(second));
    keyed(&mut shell, 1, KeyEffect::Ended(second));
    keyed(&mut shell, 2, KeyEffect::Ended(first));
    assert_eq!(shell.keys.current, Some(second));
    keyed(&mut shell, 2, KeyEffect::Ended(second));
    assert_eq!(shell.keys.current, None);
    assert!(owed(&mut shell).is_empty(), "a hold asks nothing");
}

#[test]
fn keys_that_failed_or_arent_wired_open_nothing_for_good() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert!(
        shell
            .native(NativeEvent::KeysLost(KeysLoss::Failed), now)
            .is_none()
    );
    keyed(&mut shell, 2, KeyEffect::OpenInput);
    assert!(owed(&mut shell).is_empty(), "not even a newer dispatcher's");
    let mut unwired = Shell::new(LinkHandle::detached());
    let bind = unwired.start(Report::wired(&[Role::Surfaces]), now);
    assert!(
        unwired
            .native(answered(&bind.expect("bound")), now)
            .is_none()
    );
    let place = unwired.settings(Position::Center, now).expect("asked");
    assert!(unwired.native(answered(&place), now).is_none());
    keyed(&mut unwired, 1, KeyEffect::OpenInput);
    assert!(owed(&mut unwired).is_empty(), "no backend");
}

#[test]
fn a_backend_with_no_role_is_asked_nothing_and_its_keys_are_unwired() {
    let now = Instant::now();
    let mut shell = Shell::new(LinkHandle::detached());
    assert!(shell.start(Report::wired(&[]), now).is_none(), "no bind");
    assert!(
        shell.settings(Position::Center, now).is_none(),
        "no placement"
    );
    assert!(shell.native(NativeEvent::Tick, now).is_none());
    assert_eq!(
        (shell.keys.state, shell.watch_failed),
        (KeysState::Unwired, true)
    );
    keyed(&mut shell, 1, KeyEffect::OpenInput);
    assert!(owed(&mut shell).is_empty(), "no backend");
}

/// What the pump last says of the keys once the profile's hold to talk is `on` and the brain says
/// its speech input is `speech_input`.
#[expect(clippy::fn_params_excessive_bools, reason = "the saved setting")]
pub(in crate::platform) fn keys_when(on: bool, speech_input: PartState) -> ShortcutSection {
    let mut shell = Shell::new(LinkHandle::detached());
    shell.voice_models = VoiceModels::BOTH;
    shell.apply(LinkEvent::Connected(session(1)));
    let mut settings = settings_at(1, DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!()
    };
    view.hold_to_talk = on;
    shell.apply(settings);
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input,
            spoken_replies: PartState::Ready,
            multilingual: None,
            gpu: None,
        },
    });
    let mut newest = shell.owed.drain(..).rev();
    newest
        .find_map(|owed| match owed {
            Owed::Next(Next::Shortcut(keys)) => Some(keys),
            _ => None,
        })
        .expect("the pump says what the keys do")
}

/// The newest peek copy the events so far owed, and the Settings shortcut section they gave.
fn first_light_peek(
    report: Report,
    event: Option<NativeEvent>,
    shortcut: ShortcutView,
) -> (PeekCopy, ShortcutSection) {
    let now = Instant::now();
    let (mut shell, _) = place_with(Shell::new(LinkHandle::detached()), report, now);
    if let Some(event) = event {
        shell.native(event, now);
    }
    shell.apply(LinkEvent::Connected(session(1)));
    let mut settings = settings_at(1, DockPosition::TopCenter);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!()
    };
    view.shortcut = shortcut;
    shell.apply(settings);
    let (mut copy, mut section) = (None, None);
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::PeekCopy(peek)) => copy = Some(peek),
            Owed::Next(Next::Shortcut(shortcut)) => section = Some(shortcut),
            _ => {}
        }
    }
    (
        copy.expect("the connected dock owes the peek"),
        section.expect("the saved shortcut was posted"),
    )
}

/// A report with no keys isn't a failure: the peek has no failure line
/// and no shortcut hint. Mutation: read an unwired report as a lost one.
#[test]
fn a_build_without_keys_shows_no_shortcut_failure() {
    let report = Report::wired(&[Role::Surfaces, Role::Escape, Role::Drawing]);
    let (copy, section) = first_light_peek(report, None, ShortcutView::Default);
    assert_eq!(copy.first, "Ready");
    assert_eq!((copy.destructive, copy.hint), (false, None));
    assert_eq!((copy.second.as_str(), copy.action), ("", None));
    assert_eq!(
        section.description(),
        format!("{DEFAULT}\nThis build of Kumochi doesn’t listen for a shortcut yet.")
    );
}

#[test]
fn a_saved_custom_shortcut_still_reports_the_missing_backend() {
    let chord = kumochi_protocol::message::ShortcutChord::new(1, Some(6)).unwrap();
    let custom = ShortcutView::Custom(chord);
    let (_, section) = first_light_peek(Report::wired(&[Role::Surfaces]), None, custom);
    assert_eq!(section.route.target, ShortcutTarget::Off);
    assert_eq!(
        section.description(),
        format!("{LEFT_CTRL} + F6\nThis build of Kumochi doesn’t listen for a shortcut yet.")
    );
}

/// The Mac's `VoiceOver` report reaches the published section at once, either way, as every
/// native event republishes it. Mutation: ignore the report.
#[test]
fn voice_over_s_report_republishes_the_shortcut_section() {
    use crate::platform::shortcut::tests::voice_over_line;
    use kumochi_protocol::message::ShortcutChord;

    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    let mut settings = settings_at(1, DockPosition::TopCenter);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!()
    };
    view.shortcut = ShortcutView::Custom(ShortcutChord::new(1 | 4, None).unwrap());
    shell.apply(settings);
    let told = |shell: &mut Shell, running| {
        shell.owed.clear();
        shell.native(NativeEvent::VoiceOver(running), now);
        shell
            .owed
            .drain(..)
            .find_map(|owed| match owed {
                Owed::Next(Next::Shortcut(section)) => Some(section.description()),
                _ => None,
            })
            .expect("the section was published")
    };
    assert!(told(&mut shell, true).ends_with(&voice_over_line()));
    assert!(!told(&mut shell, false).contains("VoiceOver"));
}

#[test]
fn permanent_keys_loss_disables_the_mounted_custom_shortcut() {
    use crate::platform::shortcut::tests::mounted_practice;
    use kumochi_protocol::message::ShortcutChord;
    use kumochi_shell_core::input::shortcut::{Practiced, binding::Action};

    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    let mut settings = settings_at(1, DockPosition::TopCenter);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!()
    };
    let chord = ShortcutChord::new(1, Some(6)).unwrap();
    view.shortcut = ShortcutView::Custom(chord);
    shell.apply(settings);
    let next_section = |shell: &mut Shell| {
        shell.owed.drain(..).rev().find_map(|owed| match owed {
            Owed::Next(Next::Shortcut(section)) => Some(section),
            _ => None,
        })
    };
    let start = next_section(&mut shell).expect("saved shortcut was posted");
    assert_eq!(start.route.target, ShortcutTarget::Custom(chord));
    let mut mounted = mounted_practice(start);
    assert_eq!(mounted(None).0, [false; 3]);

    let try_here = |shell: &mut Shell| {
        shell.native(
            NativeEvent::Shortcut(ShortcutEvent::Act {
                owner: 1,
                serial: shell.shortcut.route.serial,
                action: Action::Try,
            }),
            now,
        );
        assert_eq!(
            shell.shortcut.route.target,
            ShortcutTarget::Practice(1, chord)
        );
        shell.shortcut.route.serial
    };
    let check = |shell: &mut Shell, serial, listener| {
        shell.native(
            NativeEvent::Shortcut(ShortcutEvent::Checked(serial, listener)),
            now,
        );
    };
    let serial = try_here(&mut shell);
    check(&mut shell, serial, Listener::Unavailable);
    let refused = next_section(&mut shell).expect("the temporary refusal was posted");
    assert_eq!(refused.route.target, ShortcutTarget::Off);
    let (disabled, status) = mounted(Some(refused));
    assert_eq!(disabled, [false; 3]);
    assert_eq!(
        status.lines().nth(1),
        Some("The shortcut listener is unavailable.")
    );

    let serial = try_here(&mut shell);
    check(&mut shell, serial, Listener::Ready);
    shell.native(
        NativeEvent::Shortcut(ShortcutEvent::Practiced(serial, Practiced::DoubleTap)),
        now,
    );
    let practiced = next_section(&mut shell).expect("successful practice was posted");
    assert_eq!(practiced.route.target, ShortcutTarget::Custom(chord));
    let (disabled, status) = mounted(Some(practiced));
    assert_eq!(disabled, [false; 3]);
    assert_eq!(status.lines().nth(1), Some("Double tap detected."));

    shell.native(NativeEvent::KeysLost(KeysLoss::Failed), now);
    let (disabled, status) = mounted(next_section(&mut shell));
    assert_eq!(disabled, [true; 3]);
    assert_eq!(
        status,
        format!("{LEFT_CTRL} + F6\nThe shortcut listener is unavailable.")
    );
}

/// Each system's own report starts the shortcut editor armed, and keys lost at their first watch,
/// as the Mac's tap refused for want of Input Monitoring is, leave it with the Unavailable copy.
/// Mutation: leave `Keys` out of the Mac's `REPORT`.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn the_systems_report_arms_the_editor_and_lost_keys_leave_it_unavailable() {
    use crate::platform::{Host as _, Os};

    let now = Instant::now();
    let (mut shell, _) = place_with(Shell::new(LinkHandle::detached()), Os::REPORT, now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::TopCenter));
    assert_eq!(shell.keys.state, KeysState::Armed);
    assert_eq!(shell.shortcut.description(), DEFAULT);
    shell.native(NativeEvent::KeysLost(KeysLoss::Failed), now);
    assert_eq!(shell.keys.state, KeysState::Lost(KeysLoss::Failed));
    assert_eq!(
        shell.shortcut.description(),
        format!("{DEFAULT}\nThe shortcut listener is unavailable.")
    );
}

#[test]
fn keys_loss_keeps_an_issued_shortcut_save_until_its_answer() {
    use kumochi_protocol::message::ShortcutChord;
    use kumochi_shell_core::input::shortcut::{binding::Action, capture::Outcome};

    let now = Instant::now();
    let chord = ShortcutChord::new(1, Some(6)).unwrap();
    let event = |shell: &mut Shell, event| {
        shell.native(NativeEvent::Shortcut(event), now);
    };
    let act = |shell: &mut Shell, action| {
        let serial = shell.shortcut.route.serial;
        event(
            shell,
            ShortcutEvent::Act {
                owner: 1,
                serial,
                action,
            },
        );
    };
    for refused in [false, true] {
        let (link, heard) = recording();
        let (mut shell, _) = placed(link, now);
        shell.apply(LinkEvent::Connected(session(1)));
        let settings = || settings_at(1, DockPosition::TopCenter);
        shell.apply(settings());
        act(&mut shell, Action::Capture);
        let capture = shell.shortcut.route.serial;
        event(&mut shell, ShortcutEvent::Checked(capture, Listener::Ready));
        event(
            &mut shell,
            ShortcutEvent::Captured(capture, Outcome::Accepted(chord)),
        );
        act(&mut shell, Action::Save);
        let check = shell.shortcut.route.serial;
        event(&mut shell, ShortcutEvent::Checked(check, Listener::Ready));
        let writes: Vec<_> = controls(&heard)
            .into_iter()
            .filter_map(|op| match op {
                ControlToBrain::Settings(SettingsOp::SetShortcut(value)) => Some(value),
                _ => None,
            })
            .collect();
        assert_eq!(writes, [Some(chord)]);
        let writing = shell.shortcut.route;
        assert_eq!(writing.target, ShortcutTarget::Off);

        shell.native(NativeEvent::KeysLost(KeysLoss::Failed), now);
        assert_eq!(shell.shortcut.route, writing);
        assert_eq!(
            shell.shortcut.description(),
            format!("{DEFAULT}\nSaving shortcut…\nThe shortcut listener is unavailable.")
        );

        let mut reply = settings();
        let LinkEvent::Settings { view, answer, .. } = &mut reply else {
            unreachable!()
        };
        *answer = true;
        let status = if refused {
            shell.apply(LinkEvent::Error {
                generation: 1,
                error: ErrorKey::SettingsRefused.into(),
            });
            format!("{DEFAULT}\nThe shortcut wasn’t saved.\nThe shortcut listener is unavailable.")
        } else {
            view.shortcut = ShortcutView::Custom(chord);
            format!("{LEFT_CTRL} + F6\nThe shortcut listener is unavailable.")
        };
        shell.apply(reply);
        assert_eq!(shell.shortcut.route.target, ShortcutTarget::Off);
        assert_eq!(shell.shortcut.description(), status);
    }
}

/// Keys lost for want of the grant name Input Monitoring, in the peek and in the editor, where
/// any other loss keeps its words. Mutations: tell the grant's loss as any other, in the peek; in
/// the editor.
#[test]
fn keys_lost_for_the_grant_name_input_monitoring_in_the_peek_and_the_editor() {
    let (lost, section) = first_light_peek(
        WIRED,
        Some(NativeEvent::KeysLost(KeysLoss::NotGranted)),
        ShortcutView::Default,
    );
    assert_eq!(
        (
            lost.first.as_str(),
            lost.second.as_str(),
            lost.destructive,
            lost.hint
        ),
        (
            "Kumochi needs Input Monitoring.",
            "Check your shortcut settings.",
            true,
            None
        )
    );
    assert_eq!(
        section.description(),
        format!(
            "{DEFAULT}\nTurn on Kumochi in Privacy & Security › Input Monitoring, then quit and \
             reopen Kumochi."
        )
    );
}

/// Windows wires the keys, so keys it then loses still fail the shortcut, and keys it keeps still
/// show the hint. Mutations: let a lost wired report read as unwired; drop the hint's gate.
#[test]
fn wired_keys_show_their_hint_until_lost_and_then_the_failure() {
    let (armed, section) = first_light_peek(WIRED, None, ShortcutView::Default);
    assert_eq!((armed.first.as_str(), armed.destructive), ("Ready", false));
    assert_eq!(
        armed.hint.expect("armed hint").sentence(),
        format!("Double tap {TALK} to write")
    );
    assert_eq!(section.description(), DEFAULT);
    let (lost, section) = first_light_peek(
        WIRED,
        Some(NativeEvent::KeysLost(KeysLoss::Failed)),
        ShortcutView::Default,
    );
    assert_eq!(
        (lost.first.as_str(), lost.destructive, lost.hint),
        ("Kumochi can’t hear your shortcut.", true, None)
    );
    assert_eq!(
        section.description(),
        format!("{DEFAULT}\nThe shortcut listener is unavailable.")
    );
}

/// A saved custom shortcut is the live route, and the peek's hint names it. Mutations: route the
/// default; name the default.
#[test]
fn a_saved_custom_shortcut_is_live_and_named_in_the_peek() {
    let chord = kumochi_protocol::message::ShortcutChord::new(1, Some(6)).unwrap();
    let (peek, section) = first_light_peek(WIRED, None, ShortcutView::Custom(chord));
    assert_eq!(section.route.target, ShortcutTarget::Custom(chord));
    assert_eq!(
        section.description(),
        format!("{LEFT_CTRL} + F6{}", escape_line(1))
    );
    assert_eq!(
        peek.hint.expect("the hint at rest").sentence(),
        format!("Double tap {CTRL} + F6 to write")
    );
}

/// A custom shortcut's double tap opens Chat on its checked lease alone. Mutations: check the
/// lease against the default's route; open before the listener's check.
#[test]
fn a_custom_double_tap_opens_chat_on_its_checked_lease() {
    let chord = kumochi_protocol::message::ShortcutChord::new(1, Some(6)).unwrap();
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.native(NativeEvent::DockPlaced(Some(resting())), now);
    shell.apply(LinkEvent::Connected(session(1)));
    let mut settings = settings_at(1, DockPosition::TopCenter);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!()
    };
    view.shortcut = ShortcutView::Custom(chord);
    shell.apply(settings);
    let serial = shell.shortcut.route.serial;
    let _ratchet = crate::platform::shortcut::tests::Ratchet::at(serial, 9);
    crate::platform::shortcut::CLOSED_THROUGH.store(0, std::sync::atomic::Ordering::SeqCst);
    let open = KeyEffect::CheckedOpen(ShortcutLease { serial, epoch: 9 });
    keyed(&mut shell, 1, open);
    assert!(shell.panel().is_none(), "not checked yet");
    let checked = ShortcutEvent::Checked(serial, Listener::Ready);
    shell.native(NativeEvent::Shortcut(checked), now);
    keyed(&mut shell, 1, open);
    assert!(shell.panel().is_some());
}

// 6.7's reopen, owed to the first repeatable opener.
#[test]
fn a_double_tap_opens_the_panel_again_once_it_was_dismissed() {
    let (mut shell, _) = placed(LinkHandle::detached(), Instant::now());
    keyed(&mut shell, 1, KeyEffect::OpenInput);
    assert_eq!(owed(&mut shell), ["Open { opening: 1, position: Center }"]);
    active(&mut shell, 1);
    keyed(&mut shell, 1, KeyEffect::OpenInput);
    assert!(owed(&mut shell).is_empty(), "once until it closes");
    assert_eq!(
        typed(&mut shell, [TypingEvent::Escape(1)]),
        ["Hide { opening: 1, restore: true }"]
    );
    keyed(&mut shell, 1, KeyEffect::OpenInput);
    assert_eq!(owed(&mut shell), ["Open { opening: 2, position: Center }"]);
}

#[test]
fn a_full_store_offers_retry_like_a_failure() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    let full = || LinkEvent::State(LinkState::StoreFull);
    assert!(shell.apply(full()).is_none(), "no quit yet");
    assert_eq!(owed(&mut shell), ["offer 1"]);

    let mut unplaced = Shell::new(LinkHandle::detached());
    assert_eq!(name(unplaced.apply(full()).as_ref()), "quit");
}

fn resting() -> DockGeometry {
    DockGeometry::new(
        Position::Center,
        [0, 0, 800, 600],
        1.0,
        Some(Visibility::Rest),
    )
    .expect("fits")
}

/// A bound, unplaced shell's link stopped as `stopped`, and the placement it asked for then.
fn cold_stopped(stopped: LinkState, now: Instant) -> (Shell, Post) {
    let mut shell = Shell::new(LinkHandle::detached());
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    assert!(
        shell.apply(LinkEvent::State(stopped)).is_none(),
        "{stopped:?}: no quit before settings"
    );
    let mut posts: Vec<Post> = std::mem::take(&mut shell.owed)
        .into_iter()
        .filter_map(|owed| match owed {
            Owed::Next(Next::Post(post)) => Some(post),
            _ => None,
        })
        .collect();
    assert_eq!(posts.len(), 1, "{stopped:?}: one placement");
    (shell, posts.remove(0))
}

/// A cold start's link can stop before any settings say where the dock goes: it goes to the
/// default place, its peek shows the failure's line, and Retry is offered there. Mutation: quit
/// while unplaced.
#[test]
fn a_cold_stopped_link_places_the_dock_where_it_goes_by_default_and_offers_retry() {
    let now = Instant::now();
    for (stopped, word) in [
        (LinkState::Failed, Text::Failed),
        (LinkState::StoreFull, Text::PeekStoreFull),
        (LinkState::Busy, Text::PeekBusy),
    ] {
        let (mut shell, place) = cold_stopped(stopped, now);
        assert_eq!(
            place.request.op,
            Op::Place(DockPosition::default().into()),
            "{stopped:?}"
        );
        assert!(shell.native(answered(&place), now).is_none());
        assert_eq!(owed(&mut shell), ["offer 1"], "{stopped:?}");
        shell.native(NativeEvent::DockPlaced(Some(resting())), now);
        shell.native(NativeEvent::Tick, now);
        assert_eq!(
            owed(&mut shell),
            ["placed", "peek Some(Open)", "wake"],
            "{stopped:?}: the failure's peek opens once the dock shows"
        );
        assert_eq!(shell.copy.status_word(), word, "{stopped:?}");
        shown(&mut shell, 1, now);
        assert_eq!(owed(&mut shell), ["waiting"], "{stopped:?}");
        assert!(pick(&mut shell, Pick::Retry(1), now).is_none());
        assert_eq!(
            owed(&mut shell),
            ["retry", "reconnecting", "withdraw"],
            "{stopped:?}"
        );
    }
}

/// A failed link's peek names its latest refusal's recovery, read once as Failed arrives; another
/// failure with another reason says its own line, and a loss keeps the plain failure. Mutations:
/// the peek says the plain failure whatever the reason; one word for every link failure.
#[test]
fn a_failed_links_peek_says_its_latest_refusals_recovery() {
    let now = Instant::now();
    let link = LinkHandle::detached();
    let (mut shell, _) = placed(link.clone(), now);
    let strings = kumochi_shell_core::strings::Strings::english();
    for (reason, word) in [
        (Some(LinkRefusal::FolderUntrusted), Text::PeekFailedFolder),
        (Some(LinkRefusal::EraseOwed), Text::PeekFailedEraseOwed),
        (
            Some(LinkRefusal::StoreRetired),
            Text::PeekFailedStoreRetired,
        ),
        (Some(LinkRefusal::Lost), Text::Failed),
    ] {
        link.set_reason(reason);
        assert!(shell.apply(failed()).is_none(), "{reason:?}");
        link.set_reason(None);
        shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).1)), now);
        assert_eq!(
            shell.copy.status_word(),
            word,
            "{reason:?}: read as Failed arrived"
        );
        let expected = strings.get(word);
        assert_eq!(
            said(&mut shell),
            (vec![expected.clone()], Some(expected)),
            "{reason:?}: said in the same opening"
        );
    }
}

/// Where the link knows which folder stopped the start, the peek names it: the folder to fix when
/// someone else may change it, and the link when it is one. The line is shown and said whole
/// (OSC-2124: "Can't reach Kumochi's background process." named no cause). Mutations: keep the
/// line that calls it the data folder; one line for both; leave the path out.
#[test]
fn a_refused_data_folders_peek_names_the_folder_that_stopped_it() {
    let now = Instant::now();
    let link = LinkHandle::detached();
    let (mut shell, _) = placed(link.clone(), now);
    for (folder_link, word, line) in [
        (
            false,
            Text::PeekFailedFolderRights,
            r"Check the permissions of D:\Users",
        ),
        (
            true,
            Text::PeekFailedFolderLink,
            &*format!(
                r"{} can't use a linked folder: D:\Users",
                kumochi_protocol::constants::DISPLAY_NAME
            ),
        ),
    ] {
        link.set_refused_folder(RefusedFolder {
            path: r"D:\Users".to_owned(),
            link: folder_link,
        });
        assert!(shell.apply(failed()).is_none(), "{word:?}");
        link.set_reason(None);
        shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).1)), now);
        assert_eq!(shell.copy.status_word(), word);
        assert_eq!(
            said(&mut shell),
            (vec![line.to_owned()], Some(line.to_owned())),
            "{word:?}: shown and said whole"
        );
    }
}

/// A brain beside the shell that is another build is what a power cut between an install's two
/// renames leaves. Retry would start that same brain again, so none is offered, in the peek or
/// the tray: the root is asked for the box that says to run Setup. Any other failure of the
/// same link still offers Retry. Mutation: a mixed pair is one more failed link.
#[test]
fn a_mixed_pair_asks_for_the_repair_box_and_offers_no_retry() {
    let now = Instant::now();
    let link = LinkHandle::detached();
    let (mut shell, _) = placed(link.clone(), now);
    link.set_reason(Some(LinkRefusal::MixedPair));
    assert_eq!(name(shell.apply(failed()).as_ref()), "repair");
    assert_eq!(shell.offer, Offer::None, "no Retry");
    assert!(owed(&mut shell).iter().all(|owed| !owed.contains("offer")));

    let (mut shell, _) = placed(link.clone(), now);
    link.set_reason(Some(LinkRefusal::Connect));
    assert!(shell.apply(failed()).is_none(), "an ordinary failure");
    assert_ne!(shell.offer, Offer::None, "Retry is asked of the tray");
}

/// A link that can't retry, as the Mac's ships, doesn't quit on a failure that names a recovery:
/// a cold dock goes to its default place, a placed one stays, and the peek shows and says the
/// recovery, with nothing offered. Mutation: every failure of a link that can't retry quits.
#[test]
fn a_link_that_cannot_retry_shows_a_named_recovery_and_offers_nothing() {
    let now = Instant::now();
    let link = LinkHandle::detached_without_retry();
    let mut shell = Shell::new(link.clone());
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    link.set_reason(Some(LinkRefusal::FolderUntrusted));
    assert!(shell.apply(failed()).is_none(), "no quit");
    let place = std::mem::take(&mut shell.owed)
        .into_iter()
        .find_map(|owed| match owed {
            Owed::Next(Next::Post(post)) => Some(post),
            _ => None,
        })
        .expect("a placement");
    assert_eq!(place.request.op, Op::Place(DockPosition::default().into()));
    assert!(shell.native(answered(&place), now).is_none());
    assert_eq!(
        owed(&mut shell),
        ["waiting"],
        "nothing is offered, and the backstop waits for the user"
    );
    shell.native(NativeEvent::DockPlaced(Some(resting())), now);
    shell.native(NativeEvent::Tick, now);
    assert_eq!(
        owed(&mut shell),
        ["placed", "peek Some(Open)", "wake"],
        "the recovery's peek opens once the dock shows"
    );
    assert_eq!(shell.copy.status_word(), Text::PeekFailedFolder);
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).1)), now);
    let recovery = kumochi_shell_core::strings::Strings::english().get(Text::PeekFailedFolder);
    assert_eq!(
        said(&mut shell).0,
        std::slice::from_ref(&recovery),
        "said as it opens"
    );
    assert_eq!(shell.offer, Offer::None, "no Retry");

    let link = LinkHandle::detached_without_retry();
    let (mut shell, _) = placed(link.clone(), now);
    link.set_reason(Some(LinkRefusal::FolderUntrusted));
    assert!(shell.apply(failed()).is_none(), "placed: no quit");
    let waiting = |owed: &Owed| matches!(owed, Owed::Act(Act::Waiting));
    assert_eq!(
        shell.owed.iter().filter(|owed| waiting(owed)).count(),
        1,
        "placed: the backstop waits for the user"
    );
    shell.native(NativeEvent::DockPlaced(Some(peek_at(1.0).1)), now);
    assert_eq!(
        said(&mut shell),
        (vec![recovery.clone()], Some(recovery)),
        "placed: shown and said"
    );
    assert_eq!(shell.offer, Offer::None, "placed: no Retry");
}

type Recorded<T> = std::cell::RefCell<Vec<T>>;

/// The real pump on a link that can't retry, its reason a named recovery, with `acts` and `posts`
/// recording what it asks. Its link failed; returns the link's and the native route's senders.
fn placed_recovery<'a>(
    acts: &'a Recorded<&'static str>,
    posts: &'a Recorded<Post>,
) -> (
    impl Future<Output = ()> + 'a,
    async_channel::Sender<LinkEvent>,
    async_channel::Sender<NativeEvent>,
) {
    let link = LinkHandle::detached_without_retry();
    link.set_reason(Some(LinkRefusal::FolderUntrusted));
    let (links, link_events) = async_channel::unbounded();
    let (natives, native_events) = async_channel::unbounded();
    links.try_send(failed()).expect("unbounded");
    let running = serve(
        Some(link),
        chat::Chat::default(),
        CutView::default(),
        pull::KumoPull::default(),
        link_events,
        native_events,
        None::<NoDrawing>,
        WIRED,
        |act| acts.borrow_mut().push(name(Some(&act))),
        |next| {
            if let Next::Post(post) = next {
                posts.borrow_mut().push(post);
            }
        },
    );
    (running, links, natives)
}

fn polled(running: Pin<&mut impl Future<Output = ()>>) -> Poll<()> {
    running.poll(&mut Context::from_waker(Waker::noop()))
}

/// Answers the first post asking `op`, and returns its surface.
fn answer(
    posts: &Recorded<Post>,
    natives: &async_channel::Sender<NativeEvent>,
    op: Op,
) -> SurfaceId {
    let at = posts
        .borrow()
        .iter()
        .position(|post| post.request.op == op)
        .expect("asked");
    let post = posts.borrow_mut().remove(at);
    natives.try_send(answered(&post)).expect("unbounded");
    post.request.surface
}

/// Binds `running`'s dock, then answers the recovery's default placement.
fn to_placed(
    mut running: Pin<&mut impl Future<Output = ()>>,
    acts: &Recorded<&'static str>,
    posts: &Recorded<Post>,
    natives: &async_channel::Sender<NativeEvent>,
) -> SurfaceId {
    assert_eq!(polled(running.as_mut()), Poll::Pending);
    let bind = posts.borrow_mut().remove(0);
    natives.try_send(answered(&bind)).expect("unbounded");
    assert_eq!(
        polled(running.as_mut()),
        Poll::Pending,
        "the failure doesn't end the shell"
    );
    assert!(acts.borrow().is_empty(), "no quit: {:?}", acts.borrow());
    let dock = answer(posts, natives, Op::Place(DockPosition::default().into()));
    assert_eq!(polled(running.as_mut()), Poll::Pending);
    assert_eq!(
        *acts.borrow(),
        ["waiting"],
        "the backstop waits for the user"
    );
    dock
}

/// The Mac's link ends its channel right after a Failed that names a recovery. The pump keeps
/// serving the dock, which is placed, shows the recovery and tells the backstop to wait, until the
/// user's quit and its retire end the pump. Mutations: the channel's end quits whatever the shell
/// holds; the placed recovery leaves the backstop armed; the retire doesn't end the recovery.
#[test]
fn a_named_recovery_outlives_the_links_end_until_the_user_quits() {
    let (acts, posts) = (Recorded::default(), Recorded::default());
    let (running, links, natives) = placed_recovery(&acts, &posts);
    drop(links);
    let mut running = pin!(running);
    to_placed(running.as_mut(), &acts, &posts, &natives);
    natives
        .try_send(NativeEvent::Picked(Pick::Quit))
        .expect("unbounded");
    assert_eq!(
        polled(running.as_mut()),
        Poll::Pending,
        "the quit's retire is still to come"
    );
    assert_eq!(*acts.borrow(), ["waiting", "quit"]);
    let (told, _settled) = async_channel::bounded(1);
    natives
        .try_send(NativeEvent::Quitting(told))
        .expect("unbounded");
    assert_eq!(
        polled(running.as_mut()),
        Poll::Ready(()),
        "the retire ends the pump"
    );
}

/// A held recovery whose dock is destroyed has nothing left to show it: the shell quits and the
/// pump ends at once, with no deadline left to end it otherwise. So does a dock destroyed during
/// the user's quit, whose retire then has no dock to settle, and the native route's end. A dock
/// only hidden is still bound and is waited for, as the tests below show. Mutations: the dock's
/// loss leaves the recovery held; the native route's end does.
#[test]
fn a_named_recovery_that_loses_its_dock_quits_and_ends_the_pump() {
    for (lost, quit_first) in [
        ("destroyed", false),
        ("destroyed", true),
        ("the native route's end", false),
    ] {
        let (acts, posts) = (Recorded::default(), Recorded::default());
        let (running, links, natives) = placed_recovery(&acts, &posts);
        drop(links);
        let mut running = pin!(running);
        let dock = to_placed(running.as_mut(), &acts, &posts, &natives);
        if quit_first {
            natives
                .try_send(NativeEvent::Picked(Pick::Quit))
                .expect("unbounded");
            assert_eq!(polled(running.as_mut()), Poll::Pending, "the user quit");
        }
        match lost {
            "destroyed" => natives
                .try_send(NativeEvent::Destroyed(dock))
                .expect("unbounded"),
            _ => drop(natives),
        }
        assert_eq!(
            polled(running.as_mut()),
            Poll::Ready(()),
            "{lost}, quit first {quit_first}"
        );
        assert_eq!(
            *acts.borrow(),
            ["waiting", "quit"],
            "{lost}, quit first {quit_first}"
        );
        assert!(
            (posts.borrow().iter()).all(|post| !matches!(post.request.op, Op::Place(_))),
            "{lost}, quit first {quit_first}: the lost dock isn't asked back on the way out"
        );
    }
}

/// A held recovery's terminal can come before the link's channel ends: the dock destroyed, or the
/// native route ended. The recovery is held from the failure on, so that terminal ends the pump at
/// once, with the quit asked, and no later link end can hold it again. Mutation: only the link's
/// end makes the recovery held.
#[test]
fn a_terminal_before_the_links_end_still_ends_the_pump() {
    for lost in ["destroyed", "the native route's end"] {
        let (acts, posts) = (Recorded::default(), Recorded::default());
        let (running, links, natives) = placed_recovery(&acts, &posts);
        let mut running = pin!(running);
        let dock = to_placed(running.as_mut(), &acts, &posts, &natives);
        match lost {
            "destroyed" => natives
                .try_send(NativeEvent::Destroyed(dock))
                .expect("unbounded"),
            _ => drop(natives),
        }
        assert_eq!(
            polled(running.as_mut()),
            Poll::Ready(()),
            "{lost}: no wait for the link's end"
        );
        assert_eq!(*acts.borrow(), ["waiting", "quit"], "{lost}");
        assert!(
            (posts.borrow().iter()).all(|post| !matches!(post.request.op, Op::Place(_))),
            "{lost}: the lost dock isn't asked back on the way out"
        );
        drop(links);
    }
}

/// What `shell` owed since the last read: its acts and Retry offers by name, and the instants it
/// asked to be woken at.
fn acts_and_wakes(shell: &mut Shell) -> (Vec<String>, Vec<Instant>) {
    let (mut acts, mut wakes) = (Vec::new(), Vec::new());
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Act(act) => acts.push(name(Some(&act)).to_owned()),
            Owed::Next(Next::Offer(Some(id))) => acts.push(format!("offer {id}")),
            Owed::Next(Next::Wake(at)) => wakes.push(at),
            Owed::Next(_) => {}
        }
    }
    (acts, wakes)
}

/// A held recovery whose dock the system hides waits for it instead of quitting: the dock is
/// asked back once, as any dropped dock is, and a display change may place it again. Shown before
/// the bound, the recovery stays, with no quit, no Retry and no new attempt, and that hide's bound
/// is over. Still hidden at the bound, nothing shows the recovery and the shell quits. Its own
/// wake told early is asked for again, and a second word that the dock is hidden doesn't move the
/// bound. Mutations: a hidden dock quits at once; the wait never ends, or ends a tick late; a dock
/// shown again leaves its bound armed; an early wake is dropped; a second hide moves the bound.
#[test]
fn a_held_recovery_waits_a_bounded_time_for_its_hidden_dock() {
    let before = |at: Instant| {
        at.checked_sub(Duration::from_nanos(1))
            .expect("after the start")
    };
    let none: [&str; 0] = [];
    let start = Instant::now();
    let link = LinkHandle::detached_without_retry();
    let (mut shell, _) = placed(link.clone(), start);
    link.set_reason(Some(LinkRefusal::FolderUntrusted));
    assert!(shell.apply(failed()).is_none(), "no quit");
    assert_eq!(acts_and_wakes(&mut shell).0, ["waiting"]);

    let back = shell
        .native(NativeEvent::DockPlaced(None), start)
        .expect("nobody asked it hidden: its place is asked again");
    assert_eq!(back.request.op, Op::Place(Position::Center));
    let until = start + PLACED_BACK_BY;
    let (acts, wakes) = acts_and_wakes(&mut shell);
    assert_eq!(acts, none, "hidden: no quit");
    assert_eq!(
        wakes.iter().filter(|&&at| at == until).count(),
        1,
        "the pump wakes at the bound"
    );
    let refused = back.request.answer(Outcome::Failed(Failure::Os));
    assert!(shell.native(NativeEvent::Receipt(refused), start).is_none());
    let second = start + Duration::from_secs(1);
    assert!(
        shell
            .native(NativeEvent::DockPlaced(None), second)
            .is_none()
    );
    shell.native(NativeEvent::Tick, before(until));
    let (acts, wakes) = acts_and_wakes(&mut shell);
    assert_eq!(acts, none, "one tick short of the bound");
    assert!(
        !wakes.contains(&(second + PLACED_BACK_BY)),
        "a second word doesn't move the bound"
    );
    shell.native(NativeEvent::Woke(until), before(until));
    let (acts, wakes) = acts_and_wakes(&mut shell);
    assert_eq!(acts, none, "its wake came early");
    assert_eq!(
        wakes.iter().filter(|&&at| at == until).count(),
        1,
        "and is asked for again"
    );
    assert!(shell.link_ended(), "still held");

    shell.native(NativeEvent::DockPlaced(Some(resting())), before(until));
    assert_eq!(shell.placing.shown(), Shown::At(Position::Center));
    shell.native(NativeEvent::Woke(until), until);
    let later = until + PLACED_BACK_BY;
    shell.native(NativeEvent::Tick, later);
    assert_eq!(
        acts_and_wakes(&mut shell).0,
        none,
        "shown in time: no quit, no Retry and no new attempt, whatever the old bound"
    );
    assert!(shell.link_ended(), "the recovery is still held");
    assert_eq!(shell.copy.status_word(), Text::PeekFailedFolder);
    assert_eq!(shell.offer, Offer::None, "no Retry");

    assert!(
        shell.native(NativeEvent::DockPlaced(None), later).is_some(),
        "hidden again: asked back again"
    );
    shell.native(NativeEvent::Tick, before(later + PLACED_BACK_BY));
    assert_eq!(
        acts_and_wakes(&mut shell).0,
        none,
        "a new hide has a bound of its own"
    );
    let bound = later + PLACED_BACK_BY;
    shell.native(NativeEvent::Woke(bound), bound);
    assert_eq!(
        acts_and_wakes(&mut shell).0,
        ["quit"],
        "still hidden at the bound"
    );
    assert_eq!(shell.recovery, Recovery::Ended, "the pump ends");
    assert!(!shell.link_ended());
    shell.native(NativeEvent::DockPlaced(Some(resting())), bound);
    assert_eq!(
        shell.recovery,
        Recovery::Ended,
        "a dock shown after the quit holds nothing again"
    );
}

#[test]
fn re_placing_a_hidden_dock_at_or_after_the_bound_cannot_save_the_recovery() {
    for late in [Duration::ZERO, Duration::from_nanos(1)] {
        let start = Instant::now();
        let link = LinkHandle::detached_without_retry();
        let (mut shell, _) = placed(link.clone(), start);
        link.set_reason(Some(LinkRefusal::FolderUntrusted));
        assert!(shell.apply(failed()).is_none());
        assert_eq!(acts_and_wakes(&mut shell).0, ["waiting"]);

        let back = shell
            .native(NativeEvent::DockPlaced(None), start)
            .expect("asked back");
        let refused = back.request.answer(Outcome::Failed(Failure::Os));
        shell.native(NativeEvent::Receipt(refused), start);
        assert!(acts_and_wakes(&mut shell).0.is_empty(), "still waiting");

        let until = start + PLACED_BACK_BY;
        let now = until + late;
        shell.native(NativeEvent::DockPlaced(Some(resting())), now);
        assert_eq!(acts_and_wakes(&mut shell).0, ["quit"], "late by {late:?}");
        assert_eq!(shell.recovery, Recovery::Ended);
        shell.native(NativeEvent::Woke(until), now);
        assert!(acts_and_wakes(&mut shell).0.is_empty(), "no second quit");
        assert_eq!(shell.recovery, Recovery::Ended);
    }
}

/// The real pump keeps serving a held recovery whose dock is hidden: the hide asks no quit, and
/// the link's channel ending during the wait doesn't end the pump. A dock shown again leaves the
/// recovery up until the user quits. During the wait the dock's destruction, the user's quit and
/// the native route's end each still end the pump, with the quit asked and nothing placed after.
/// Mutations: a hidden dock ends the pump; the link's end during the wait does; a dock destroyed
/// during the wait waits out the bound; the quit's retire or the native route's end leaves a
/// waiting recovery held.
#[test]
fn a_named_recovery_is_served_while_its_hidden_dock_may_still_show() {
    for ends in [
        "shown",
        "destroyed",
        "the user's quit",
        "the native route's end",
    ] {
        let (acts, posts) = (Recorded::default(), Recorded::default());
        let (running, links, natives) = placed_recovery(&acts, &posts);
        let mut running = pin!(running);
        let dock = to_placed(running.as_mut(), &acts, &posts, &natives);
        natives
            .try_send(NativeEvent::DockPlaced(None))
            .expect("unbounded");
        assert_eq!(
            polled(running.as_mut()),
            Poll::Pending,
            "{ends}: a hidden dock is waited for"
        );
        let at = (posts.borrow().iter())
            .position(|post| post.request.op == Op::Place(DockPosition::default().into()))
            .expect("asked back");
        let back = posts.borrow_mut().remove(at);
        let refused = back.request.answer(Outcome::Failed(Failure::Os));
        natives
            .try_send(NativeEvent::Receipt(refused))
            .expect("unbounded");
        drop(links);
        assert_eq!(
            polled(running.as_mut()),
            Poll::Pending,
            "{ends}: the link's end during the wait doesn't end the pump"
        );
        assert_eq!(*acts.borrow(), ["waiting"], "{ends}: no quit");
        if ends == "shown" {
            natives
                .try_send(NativeEvent::DockPlaced(Some(resting())))
                .expect("unbounded");
            assert_eq!(polled(running.as_mut()), Poll::Pending, "shown again");
            assert_eq!(*acts.borrow(), ["waiting"], "shown again: no quit");
        }
        let (told, _settled) = async_channel::bounded(1);
        if matches!(ends, "shown" | "the user's quit") {
            natives
                .try_send(NativeEvent::Picked(Pick::Quit))
                .expect("unbounded");
            assert_eq!(polled(running.as_mut()), Poll::Pending, "{ends}");
            natives
                .try_send(NativeEvent::Quitting(told))
                .expect("unbounded");
        } else if ends == "destroyed" {
            natives
                .try_send(NativeEvent::Destroyed(dock))
                .expect("unbounded");
        } else {
            drop(natives);
        }
        assert_eq!(polled(running.as_mut()), Poll::Ready(()), "{ends}");
        assert_eq!(*acts.borrow(), ["waiting", "quit"], "{ends}");
        assert!(
            (posts.borrow().iter()).all(|post| !matches!(post.request.op, Op::Place(_))),
            "{ends}: nothing is placed on the way out"
        );
    }
}

/// A dock that can't be placed for Retry ends the shell, refused or late. Mutation: wait on.
#[test]
fn a_cold_stopped_link_quits_when_its_dock_cannot_be_placed() {
    let now = Instant::now();
    let (mut shell, place) = cold_stopped(LinkState::StoreFull, now);
    let refused = place.request.answer(Outcome::Failed(Failure::Refused));
    assert!(shell.native(NativeEvent::Receipt(refused), now).is_none());
    assert_eq!(owed(&mut shell), ["quit"]);

    let (mut shell, _) = cold_stopped(LinkState::StoreFull, now);
    let late = Instant::now() + ANSWER + Duration::from_secs(1);
    let hide = shell
        .native(NativeEvent::Due, late)
        .expect("the late place is undone");
    assert_eq!(hide.request.op, Op::Hide);
    assert_eq!(owed(&mut shell), ["quit"]);
}

/// One way a user asks for something while the link is stopped.
#[derive(Debug)]
enum Press {
    Native(Box<NativeEvent>),
    /// An item picked from the tray's menu, the route both trays send.
    Menu(Pick),
    /// The talk chord held down until it is recognized.
    Hold(GestureId),
}

fn press(shell: &mut Shell, press: Press, at: Instant) {
    match press {
        Press::Native(event) => assert!(shell.native(*event, at).is_none()),
        Press::Menu(pick) => {
            shell.native(
                NativeEvent::TrayMenu(crate::platform::test_tray_anchor([0, 0])),
                at,
            );
            let ticket = shell
                .owed
                .drain(..)
                .find_map(|owed| match owed {
                    Owed::Next(Next::Tray(tray::Ask::Menu(ticket, ..))) => Some(ticket),
                    _ => None,
                })
                .expect("the menu is asked");
            let closed = tray::Reply::MenuClosed(ticket, Some(pick));
            assert!(shell.native(NativeEvent::Tray(closed), at).is_none());
        }
        Press::Hold(gesture) => {
            hold_tests::warm(shell, gesture, at);
            assert!(
                !shell
                    .owed
                    .iter()
                    .any(|owed| matches!(owed, Owed::Next(Next::ChordDown))),
                "the chord's key-down asks no peek"
            );
            hold_tests::recognize(shell, gesture, None, at);
        }
    }
}

/// While the link is stopped nothing that needs the brain starts: the shortcut, typing, the
/// peek, the tray icon, the tray menu's Open and window items and a hold each show the failure's
/// line again instead. Retry still works. Mutation: drop the stopped check at the open or the
/// hold.
#[test]
fn a_stopped_link_arms_only_retry_and_quit() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.native(NativeEvent::DockPlaced(Some(resting())), now);
    assert!(
        shell
            .apply(LinkEvent::State(LinkState::StoreFull))
            .is_none()
    );
    shown(&mut shell, 1, now);
    owed(&mut shell);
    let later = now + Duration::from_secs(60);
    let presses = [
        Press::Native(Box::new(NativeEvent::Keys {
            stamp: 1,
            effect: KeyEffect::OpenInput,
        })),
        Press::Native(Box::new(NativeEvent::Keys {
            stamp: 1,
            effect: KeyEffect::CheckedOpen(ShortcutLease {
                serial: 1,
                epoch: 1,
            }),
        })),
        Press::Native(Box::new(NativeEvent::OpenTyping)),
        Press::Native(Box::new(NativeEvent::PeekClicked)),
        Press::Native(Box::new(NativeEvent::TrayClicked)),
        Press::Menu(Pick::Open),
        Press::Menu(Pick::Window(Tab::Chat)),
        Press::Menu(Pick::Window(Tab::Settings)),
        Press::Hold(GestureId(3)),
    ];
    for (n, each) in presses.into_iter().enumerate() {
        let name = format!("{each:?}");
        // A refused hold gives back the talk Esc its keys took before the line shows, as on the
        // welcome; one the owner heard shows its own notice first and gives the Esc back after.
        let expected: &[&str] = match each {
            Press::Hold(_) => &["talk escape GestureId(3)", "peek Some(Open)", "wake"],
            Press::Menu(_) => &["tray give back", "peek Some(Open)", "wake"],
            Press::Native(_) => &["peek Some(Open)", "wake"],
        };
        let at = later + Duration::from_secs(60) * u32::try_from(n).expect("few");
        shell.native(NativeEvent::Tick, at);
        owed(&mut shell);
        press(&mut shell, each, at);
        shell.native(NativeEvent::Tick, at);
        assert_eq!(owed(&mut shell), expected, "{name}");
        assert_eq!(shell.copy.status_word(), Text::PeekStoreFull, "{name}");
        assert!(shell.panel().is_none(), "{name}: nothing opened");
    }
    assert!(pick(&mut shell, Pick::Retry(1), later).is_none());
    assert_eq!(owed(&mut shell), ["retry", "reconnecting", "withdraw"]);
}

/// The user's own shortcut stays armed through a loss. While the link tries again it starts
/// nothing; once it failed, a double tap and a hold each show its line and send nothing, then or
/// after the brain is back. A quit lets go of it. Mutations: drop the shortcut with the pair; arm
/// the default; drop the unheard hold; answer it before the link failed; keep it through a quit.
#[test]
fn a_saved_shortcut_shows_a_failed_links_line_and_sends_nothing() {
    let chord = kumochi_protocol::message::ShortcutChord::new(1, Some(6)).unwrap();
    let now = Instant::now();
    let (link, heard) = recording();
    let (mut shell, _) = placed(link, now);
    shell.native(NativeEvent::DockPlaced(Some(resting())), now);
    let saved = |generation| {
        let mut settings = settings_at(generation, DockPosition::TopCenter);
        let LinkEvent::Settings { view, .. } = &mut settings else {
            unreachable!()
        };
        view.shortcut = ShortcutView::Custom(chord);
        settings
    };
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(saved(1));
    let mut at = now;
    let mut presses = |shell: &mut Shell, line: Option<Text>| {
        let route = shell.shortcut.route;
        assert_eq!(route.target, ShortcutTarget::Custom(chord));
        let checked = ShortcutEvent::Checked(route.serial, Listener::Ready);
        shell.native(NativeEvent::Shortcut(checked), at);
        let lease = ShortcutLease {
            serial: route.serial,
            epoch: 9,
        };
        for effect in [KeyEffect::CheckedOpen(lease), KeyEffect::HoldUnheard] {
            at += Duration::from_secs(60);
            shell.native(NativeEvent::Tick, at);
            owed(shell);
            shell.native(NativeEvent::Keys { stamp: 1, effect }, at);
            let opened = owed(shell).contains(&"peek Some(Open)".to_owned());
            assert_eq!(opened, line.is_some(), "{effect:?}");
            if let Some(line) = line {
                assert_eq!(shell.copy.status_word(), line, "{effect:?}");
            }
            assert!(shell.panel().is_none(), "{effect:?} opened nothing");
        }
    };
    controls(&heard);
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    presses(&mut shell, None);
    shell.apply(failed());
    presses(&mut shell, Some(Text::Failed));

    shell.apply(LinkEvent::Connected(session(2)));
    shell.apply(saved(2));
    assert_eq!(shell.shortcut.route.target, ShortcutTarget::Custom(chord));
    assert_eq!(controls(&heard), [], "nothing was kept to send");

    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.apply(failed());
    assert!(shell.ask_quit().is_some());
    assert_eq!(shell.shortcut.route.target, ShortcutTarget::Off);
}

/// A stopped shell under the user's own shortcut, its lease from before the brain comes back.
fn stopped_under_a_shortcut(now: Instant) -> (Shell, ShortcutLease) {
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.native(NativeEvent::DockPlaced(Some(resting())), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::TopCenter));
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.apply(failed());
    let serial = shell.shortcut.route.serial;
    let checked = ShortcutEvent::Checked(serial, Listener::Ready);
    shell.native(NativeEvent::Shortcut(checked), now);
    (shell, ShortcutLease { serial, epoch: 9 })
}

/// A press from before the brain came back opens nothing on the new pair, before its settings name
/// the shortcut or after. Mutation: let the lost pair's shortcut start something.
#[test]
fn a_press_from_a_lost_pair_opens_nothing_on_the_next() {
    let now = Instant::now();
    let (mut shell, lease) = stopped_under_a_shortcut(now);
    let _ratchet = crate::platform::shortcut::tests::Ratchet::at(lease.serial, lease.epoch);
    crate::platform::shortcut::CLOSED_THROUGH.store(0, std::sync::atomic::Ordering::SeqCst);
    assert!(lease.current(), "the keys still hold it");
    shell.apply(LinkEvent::Connected(session(2)));
    let open = KeyEffect::CheckedOpen(lease);
    keyed(&mut shell, 1, open);
    assert!(shell.panel().is_none(), "before the pair's settings");
    shell.apply(settings_at(2, DockPosition::TopCenter));
    keyed(&mut shell, 1, open);
    assert!(shell.panel().is_none(), "after them");
}

/// The system's quit lets go of a stopped shell's shortcut as it begins, and a press already queued
/// then shows nothing. Mutations: close it only for the tray's quit; show the line while quitting.
#[test]
fn a_begun_quit_closes_a_stopped_shells_shortcut() {
    let now = Instant::now();
    let (mut shell, lease) = stopped_under_a_shortcut(now);
    let later = now + Duration::from_secs(60);
    shell.native(NativeEvent::Tick, later);
    owed(&mut shell);
    assert!(shell.link.begin_quit(), "as `Quit::begin` does first");
    let (proved, _proof) = async_channel::bounded(1);
    shell.native(NativeEvent::QuitBegun(proved), later);
    assert_eq!(shell.shortcut.route.target, ShortcutTarget::Off);
    owed(&mut shell);
    for effect in [KeyEffect::CheckedOpen(lease), KeyEffect::HoldUnheard] {
        shell.native(NativeEvent::Keys { stamp: 1, effect }, later);
        assert!(owed(&mut shell).is_empty(), "{effect:?}");
    }
    press(&mut shell, Press::Hold(GestureId(3)), later);
    assert_eq!(owed(&mut shell), ["talk escape GestureId(3)"]);
}

/// A stop after the dock's placement already failed can't place it for Retry, so the shell
/// quits as before. Mutation: place it for Retry anyway, which waits on nothing.
#[test]
fn a_stopped_link_quits_when_the_dock_s_placement_already_failed() {
    let now = Instant::now();
    let mut shell = Shell::new(LinkHandle::detached());
    let bind = shell.start(WIRED, now).expect("wired");
    assert!(shell.native(answered(&bind), now).is_none(), "bound");
    let place = pick(&mut shell, Pick::Position(DockPosition::TopLeft), now).expect("placed");
    let refused = place.request.answer(Outcome::Failed(Failure::Refused));
    assert!(shell.native(NativeEvent::Receipt(refused), now).is_none());
    owed(&mut shell);
    assert_eq!(
        name(shell.apply(LinkEvent::State(LinkState::StoreFull)).as_ref()),
        "quit"
    );
}

/// Kumo's facts and the wakes the events so far owed the root, in order.
fn told(shell: &mut Shell) -> (Vec<Told>, Vec<Instant>) {
    let (mut facts, mut wakes) = (Vec::new(), Vec::new());
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::Kumo(told)) => facts.push(told),
            Owed::Next(Next::Wake(at)) => wakes.push(at),
            _ => {}
        }
    }
    (facts, wakes)
}

/// A run on the current pair: Kumo's chat is thread 1, a task thread 2.
fn run_phase(thread: u64, run: u64, phase: Phase) -> LinkEvent {
    LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(thread),
        phase,
        error: None,
        origin: None,
    }
}

/// A task's run on the current pair, beside Kumo's chat on thread 1.
fn task_phase(phase: Phase) -> LinkEvent {
    run_phase(2, 7, phase)
}

fn reply_data(message: DataToShell) -> LinkEvent {
    LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    }
}

/// Mutations: end Thinking at Answering, when hidden text arrives, or not at the reveal; keep it
/// past a work row, the answer's end, or a stop in either phase.
#[test]
fn thinking_lasts_until_the_answer_shows_something_or_ends() {
    use kumochi_protocol::message::{SegmentId, Tool, Work};

    let run = RunId(5);
    let text = |delta: &str| {
        reply_data(DataToShell::AssistantText {
            run,
            delta: delta.into(),
        })
    };
    let runs = |shell: &mut Shell| {
        let facts = told(shell).0.into_iter();
        facts.map(|told| told.facts.run).collect::<Vec<_>>()
    };
    let thinking = || {
        let mut link = LinkHandle::detached();
        let stops = link.record_controls();
        let (mut shell, _) = placed(link, Instant::now());
        shell.apply(LinkEvent::Connected(session(1)));
        shell.apply(settings_at(1, DockPosition::Center));
        shell.apply(run_phase(1, 5, Phase::Thinking));
        shell.chat_settle(Instant::now());
        assert_eq!(runs(&mut shell).last(), Some(&Run::Thinking));
        (shell, stops)
    };
    let answering = || {
        let (mut shell, stops) = thinking();
        shell.apply(run_phase(1, 5, Phase::Answering));
        shell.chat_settle(Instant::now());
        assert_eq!(runs(&mut shell), [], "no words yet");
        (shell, stops)
    };
    let hidden = || {
        let (mut shell, stops) = answering();
        for event in [
            reply_data(DataToShell::ReplySpeech { run, spoken: true }),
            text("One. "),
            reply_data(DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 5,
            }),
        ] {
            shell.apply(event);
            shell.chat_settle(Instant::now());
        }
        assert_eq!(runs(&mut shell), [], "the words wait for the voice");
        (shell, stops)
    };

    let (mut shell, _stops) = hidden();
    let due = shell
        .chat
        .runs()
        .pace_deadline()
        .expect("hidden words wait");
    shell.chat_settle(due);
    assert_eq!(runs(&mut shell), [Run::None], "the words show");

    let stopped = |shell: &mut Shell, why| {
        assert!(shell.stop_moving());
        shell.chat_settle(Instant::now());
        assert_eq!(runs(shell), [Run::None], "{why}");
    };
    let (mut shell, _stops) = hidden();
    stopped(&mut shell, "a stop shows the words");
    let (mut shell, _stops) = answering();
    stopped(&mut shell, "a stop before any words");
    let (mut shell, _stops) = thinking();
    stopped(&mut shell, "a stop before the answer began");

    for (event, why) in [
        (text("One."), "words nothing speaks"),
        (
            reply_data(DataToShell::Work {
                run,
                work: Work::CallStarted {
                    call: 0,
                    tool: Tool::Draw,
                },
            }),
            "a work row",
        ),
        (reply_data(DataToShell::RunEnd { run }), "no words"),
        (run_phase(1, 5, Phase::Done), "done"),
        (run_phase(1, 5, Phase::Interrupted), "stopped"),
    ] {
        let (mut shell, _stops) = answering();
        shell.apply(event);
        assert_eq!(runs(&mut shell), [Run::None], "{why}");
    }
    let (mut shell, _stops) = thinking();
    shell.apply(reply_data(DataToShell::RunEnd { run }));
    assert_eq!(runs(&mut shell), [Run::None], "its data ended first");
    let (mut shell, _stops) = answering();
    shell.apply(text("\n"));
    assert_eq!(runs(&mut shell), [], "a blank line shows no words");
    shell.apply(run_phase(1, 5, Phase::Failed));
    assert!(
        matches!(runs(&mut shell)[..], [Run::Failed(_)]),
        "a failure takes its place"
    );
}

#[test]
fn kumo_hears_each_change_of_the_link_and_of_a_task_once() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    assert_eq!(told(&mut shell).0, [], "unlinked, as the root starts");
    shell.apply(LinkEvent::Connected(session(1)));
    assert_eq!(told(&mut shell).0, [Told::only(Facts::READY)]);
    shell.apply(settings_at(1, DockPosition::Center));
    assert_eq!(told(&mut shell).0, [], "nothing Kumo shows changed");
    let thinking = Told::only(Facts {
        run: Run::Thinking,
        ..Facts::READY
    });
    let working = Told::only(Facts {
        run: Run::Working,
        ..Facts::READY
    });
    shell.apply(run_phase(1, 5, Phase::Thinking));
    shell.apply(run_phase(1, 5, Phase::Thinking));
    assert_eq!(
        told(&mut shell).0,
        [thinking],
        "Kumo's chat thinks, told once"
    );
    shell.apply(run_phase(1, 5, Phase::Answering));
    shell.apply(reply_data(DataToShell::AssistantText {
        run: RunId(5),
        delta: "Hello.".into(),
    }));
    assert_eq!(
        told(&mut shell).0,
        [Told::only(Facts::READY)],
        "its reply streams"
    );
    shell.apply(run_phase(1, 5, Phase::Done));
    assert_eq!(told(&mut shell).0, [], "nothing Kumo shows changed");
    shell.apply(task_phase(Phase::Thinking));
    shell.apply(task_phase(Phase::Thinking));
    assert_eq!(told(&mut shell).0, [thinking], "a task thinks, told once");
    shell.apply(task_phase(Phase::Answering));
    shell.apply(task_phase(Phase::Answering));
    assert_eq!(told(&mut shell).0, [working], "then works, told once");
    shell.apply(task_phase(Phase::Interrupted));
    assert_eq!(told(&mut shell).0, [Told::only(Facts::READY)]);
    let down = Told::only(Facts {
        link: LinkState::Reconnecting,
        ..Facts::READY
    });
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    assert_eq!(told(&mut shell).0, [down], "one reconnect, told once");
    shell.apply(LinkEvent::Connected(session(2)));
    assert_eq!(told(&mut shell).0, [Told::only(Facts::READY)]);
}

#[test]
fn a_standing_notice_is_told_once_with_nothing_after_it_and_no_wake() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::Center));
    told(&mut shell);
    let wall = UNIX_EPOCH.elapsed().expect("after 1970").as_millis();
    let ms = i64::try_from(wall).expect("this century");
    let notice = || LinkEvent::TaskAttention {
        generation: 1,
        task: Some(Box::new(ThreadRow {
            id: ThreadId(2),
            title: "A task".into(),
            updated_ms: ms,
            kind: ThreadKind::Thread,
            choice: None,
            task: Some(TaskFact {
                latest_run: Some(TaskRun {
                    id: RunId(7),
                    outcome: TaskRunOutcome::Failed,
                }),
                last_activity_ms: ms,
                state: TaskState::NeedsYou,
            }),
            last_line: String::new(),
            app: None,
        })),
        completed: None,
    };
    shell.apply(notice());
    let (facts, wakes) = told(&mut shell);
    assert!(
        matches!(
            facts[..],
            [Told {
                facts: Facts {
                    run: Run::NeedsYou(_),
                    link: LinkState::Connected,
                    ..
                },
                then: None,
            }]
        ),
        "the notice is told once, with nothing after it: {facts:?}"
    );
    assert!(wakes.is_empty(), "{wakes:?}");
    // Read again, it is the notice the root already shows.
    shell.apply(notice());
    assert_eq!(told(&mut shell), (vec![], vec![]));
}

#[test]
fn a_stopped_link_shows_one_failure_until_retry_begins() {
    let start = Instant::now();
    for stopped in [LinkState::Failed, LinkState::StoreFull, LinkState::Busy] {
        let (mut shell, _) = placed(LinkHandle::detached(), start);
        shell.apply(LinkEvent::State(stopped));
        let (reports, _) = told(&mut shell);
        let [report] = reports.as_slice() else {
            panic!("a stopped link publishes one presentation");
        };
        assert_eq!(report.at(start).mood(start), Mood::Failed);
        assert!(report.then.is_none());
        shell.apply(LinkEvent::State(stopped));
        assert!(
            told(&mut shell).0.is_empty(),
            "a repeated failure does not restart the rain"
        );
        shell.apply(LinkEvent::State(LinkState::Reconnecting));
        assert_eq!(
            told(&mut shell).0,
            [Told::only(Facts {
                link: LinkState::Reconnecting,
                ..Facts::READY
            })]
        );
    }
}

#[test]
fn a_chat_failure_changes_kumos_state_without_opening_a_surface() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::TopCenter));
    told(&mut shell);
    let failed = |generation| LinkEvent::RunState {
        generation,
        thread: ThreadId(1),
        run: RunId(2),
        phase: Phase::Failed,
        error: None,
        origin: None,
    };
    shell.apply(failed(2));
    assert!(shell.owed.is_empty());
    shell.apply(failed(1));
    assert!(matches!(
        shell.owed.as_slice(),
        [Owed::Next(Next::Kumo(Told {
            facts: Facts {
                run: Run::Failed(_),
                ..
            },
            then: None
        })), Owed::Next(Next::PeekCopy(lines))] if lines.destructive && lines.action.is_none()
    ));
    shell.owed.clear();
    shell.apply(failed(1));
    assert!(shell.owed.is_empty());
}

#[test]
fn a_completion_s_hop_is_told_once_with_what_follows_it_and_the_pump_arms_no_wake() {
    let now = Instant::now();
    let (mut shell, _) = placed(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    shell.apply(settings_at(1, DockPosition::Center));
    shell.apply(task_phase(Phase::Thinking));
    shell.apply(task_phase(Phase::Done));
    told(&mut shell);
    let wall = UNIX_EPOCH.elapsed().expect("after 1970").as_millis();
    let ms = i64::try_from(wall).expect("this century");
    let row = Box::new(ThreadRow {
        id: ThreadId(2),
        title: "A task".into(),
        updated_ms: ms,
        kind: ThreadKind::Thread,
        choice: None,
        task: Some(TaskFact {
            latest_run: Some(TaskRun {
                id: RunId(7),
                outcome: TaskRunOutcome::Done,
            }),
            last_activity_ms: ms,
            state: TaskState::Done,
        }),
        last_line: String::new(),
        app: None,
    });
    shell.apply(LinkEvent::TaskAttention {
        generation: 1,
        task: Some(row.clone()),
        completed: Some(row),
    });
    let (facts, wakes) = told(&mut shell);
    let [
        Told {
            facts: Facts {
                run: Run::Done(started),
                ..
            },
            then,
        },
    ] = facts[..]
    else {
        panic!("the hop is told once: {facts:?}");
    };
    // The hop goes with what follows it and when, so the view keeps its end and the pump no wake.
    let end = started + Duration::from_millis(1500);
    assert_eq!((then, wakes), (Some((end, Facts::READY)), vec![]));
    // An event before the end changes nothing the root holds.
    shell.apply(settings_at(1, DockPosition::Center));
    assert_eq!(told(&mut shell), (vec![], vec![]));
    // Nor does one at the end: the root already shows what followed.
    assert!(shell.native(NativeEvent::Tick, end).is_none());
    assert_eq!(told(&mut shell), (vec![], vec![]));
    // A later change is told as ever.
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let down = Told::only(Facts {
        link: LinkState::Reconnecting,
        ..Facts::READY
    });
    assert_eq!(told(&mut shell), (vec![down], vec![]));
}

#[test]
fn a_chat_reply_shows_its_mood_until_its_done_window_or_anything_that_ends_it() {
    use kumochi_protocol::message::ReplyMood;
    use kumochi_shell_core::presence::kumo::DONE;

    let pair = session(1);
    let mut shell = Shell::new(LinkHandle::detached());
    shell.apply(LinkEvent::Connected(pair.clone()));
    shell.apply(settings_at(1, DockPosition::Center));
    let state = |run, phase| LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(1),
        phase,
        error: None,
        origin: None,
    };
    let hint = |run, mood| LinkEvent::Data {
        generation: 1,
        message: DataToShell::ReplyMood {
            run: RunId(run),
            mood,
        },
        bytes: 17,
    };
    // Free, so the credit counted below is the hints' alone.
    let words = |run| LinkEvent::Data {
        generation: 1,
        message: DataToShell::AssistantText {
            run: RunId(run),
            delta: "Hello.".into(),
        },
        bytes: 0,
    };
    let shown = |shell: &Shell| shell.kumo.facts.reply_expression;

    shell.apply(state(7, Phase::Answering));
    shell.apply(words(7));
    shell.apply(hint(7, ReplyMood::Happy));
    assert_eq!(shown(&shell), Some(ReplyMood::Happy));
    assert_eq!(pair.granted(), 17, "a hint is credited once");
    assert_eq!(shell.kumo.then, None, "an answering reply has no deadline");
    let before = Instant::now();
    shell.apply(state(7, Phase::Done));
    let after = Instant::now();
    assert_eq!(shown(&shell), Some(ReplyMood::Happy));
    let (end, next) = shell.kumo.then.expect("the Done window ends with no event");
    assert!((before + DONE..=after + DONE).contains(&end));
    assert_eq!(
        next,
        Facts {
            reply_expression: None,
            ..shell.kumo.facts
        }
    );

    shell.apply(state(8, Phase::Answering));
    assert_eq!(
        shown(&shell),
        None,
        "a newer run ends the last reply's mood"
    );
    shell.apply(words(8));
    shell.apply(hint(8, ReplyMood::Sad));
    assert_eq!(shown(&shell), Some(ReplyMood::Sad));
    shell.apply(hint(8, ReplyMood::Neutral));
    assert_eq!(
        shown(&shell),
        None,
        "a withdrawn mood leaves the eyes plain"
    );
    shell.apply(hint(8, ReplyMood::Excited));
    assert_eq!(shown(&shell), Some(ReplyMood::Excited));
    shell.apply(state(8, Phase::Interrupted));
    assert_eq!(shown(&shell), None, "a stopped reply's mood goes");
    shell.apply(hint(8, ReplyMood::Happy));
    assert_eq!(shown(&shell), None, "and no late hint brings it back");

    shell.apply(state(9, Phase::Answering));
    shell.apply(words(9));
    shell.apply(hint(9, ReplyMood::Excited));
    assert_eq!(shown(&shell), Some(ReplyMood::Excited));
    shell.apply(state(9, Phase::Failed));
    assert_eq!(shown(&shell), None);

    shell.apply(state(10, Phase::Answering));
    shell.apply(words(10));
    shell.apply(hint(10, ReplyMood::Sad));
    assert_eq!(shown(&shell), Some(ReplyMood::Sad));
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    assert_eq!(shown(&shell), None);
    assert_eq!(
        pair.granted(),
        7 * 17,
        "every hint on the pair was credited once"
    );
    shell.apply(LinkEvent::Connected(session(2)));
    shell.apply(settings_at(2, DockPosition::Center));
    assert_eq!(shown(&shell), None, "the old pair's mood doesn't come back");
}

/// Mutations: open outside the lease; keep a drop once Kumochi's own window took it.
#[test]
fn a_seated_double_tap_keeps_its_lease_and_uses_the_drop_in_an_open_window_too() {
    let chord = kumochi_protocol::message::ShortcutChord::new(1, Some(6)).unwrap();
    let now = Instant::now();
    let mut shell = pullable(LinkHandle::detached(), now);
    shell.apply(LinkEvent::Connected(session(1)));
    let mut settings = settings_at(1, DockPosition::TopCenter);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!()
    };
    view.shortcut = ShortcutView::Custom(chord);
    shell.apply(settings);
    let serial = shell.shortcut.route.serial;
    let _ratchet = crate::platform::shortcut::tests::Ratchet::at(serial, 9);
    crate::platform::shortcut::CLOSED_THROUGH.store(0, std::sync::atomic::Ordering::SeqCst);
    let checked = ShortcutEvent::Checked(serial, Listener::Ready);
    shell.native(NativeEvent::Shortcut(checked), now);
    press_kumo(&mut shell, 7, pull::Origin::Dock, now);
    shell.native(NativeEvent::Pull(7, pointer::PullInput::Landed(SEAT)), now);
    shell.owed.clear();
    let open = KeyEffect::CheckedOpen(ShortcutLease { serial, epoch: 9 });
    keyed(&mut shell, 1, open);
    assert!(shell.owed.iter().any(|owed| matches!(
        owed,
        Owed::Next(Next::Typing(TypingAsk::NewTask {
            shortcut: Some(_),
            ..
        }))
    )));

    let mut shell = pullable(LinkHandle::detached(), now);
    assert!(shell.apply(LinkEvent::Connected(session(1))).is_some());
    profile(&mut shell, 1);
    shell.native(NativeEvent::Picked(Pick::Window(Tab::Chat)), now);
    let generation = shell.popout().expect("asked").generation;
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    press_kumo(&mut shell, 7, pull::Origin::Dock, now);
    shell.pulls.step(pointer::PullInput::Landed(SEAT), now);
    for landing in [Landing::NewTask, Landing::Tab(Tab::Chat)] {
        shell.owed.clear();
        keyed(&mut shell, 1, KeyEffect::OpenInput);
        assert!(
            shell.owed.iter().any(|owed| matches!(
                owed,
                Owed::Next(Next::Window(WindowAsk::Show { landing: shown, .. })) if *shown == landing
            )),
            "{landing:?}"
        );
    }
}

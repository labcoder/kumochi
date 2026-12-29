//! The pump's hold owner: a refused hold gives its talk Esc back once and stays refused, its gate
//! and inhibit retire, and a microphone refused before Listening shows in the peek for its linger.

use std::time::{Duration, Instant};

use kumochi_protocol::geometry::{PhysicalPoint, ReleasePointer};
use kumochi_protocol::message::{
    ControlToBrain, DataToShell, DockPosition, GestureId, HoldStatus, Incarnation, MicrophoneId,
    PartState, Phase, RunId, RunOrigin, SegmentId, ThreadId, ThreadOp, VoiceView,
};
use kumochi_shell_core::escape::Panel;
use kumochi_shell_core::input::TalkHeld;
use kumochi_shell_core::link::policy::{STOP_RETRY, Sent};
use kumochi_shell_core::link::{LinkEvent, LinkHandle, LinkState, Session};
use kumochi_shell_core::platform::microphone::{
    Finalization, MicError, MicOwner, Mode, Running, StopReceipt,
};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::navigation::{Row, SettingsTarget};
use kumochi_shell_core::presence::wanted::FAILED_LINGER;
use kumochi_shell_core::settings::VoiceModels;
use kumochi_shell_core::speaker::{Command, Frontier};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::Stamp;
use kumochi_shell_core::voice::gates::{After, RECHECK};
use kumochi_shell_core::voice::level::VoiceLevel;
use kumochi_shell_core::voice::owner::Step;

use super::super::capture_tests::connected;
use super::super::tests::{escape, settings_at};
use super::super::{
    Act, DockGeometry, HoldEnd, HoldKey, Join, MicEvent, NativeEvent, Next, Owed, Page, PeekCopy,
    Shell, SurfaceEvent,
};
use super::Start;

#[path = "stop_voice_tests.rs"]
mod stop_voice;

pub(in crate::platform::shell) const G1: GestureId = GestureId(1);
pub(in crate::platform::shell) const G2: GestureId = GestureId(2);

pub(super) fn stamp(link: &LinkHandle) -> Stamp {
    Stamp {
        target: (None, 0),
        session: 1,
        choice: link.choice_revision(),
    }
}

/// What the pump asked since the last call: the holds whose talk Esc goes back, the peek's copy
/// and the peek's visibility.
type Drained = (Vec<GestureId>, Vec<PeekCopy>, Vec<Option<Visibility>>);

pub(in crate::platform::shell) fn drained(shell: &mut Shell) -> Drained {
    let mut drained = Drained::default();
    for owed in shell.owed.drain(..) {
        match owed {
            Owed::Next(Next::TalkEscape(gesture)) => drained.0.push(gesture),
            Owed::Next(Next::PeekCopy(lines)) => drained.1.push(lines),
            Owed::Next(Next::Present(want)) => drained.2.push(want.peek),
            _ => {}
        }
    }
    drained
}

/// [`ready_on`] a fresh connection.
fn ready(now: Instant, settings: LinkEvent) -> (Shell, async_channel::Receiver<ControlToBrain>) {
    ready_on(connected(now), settings)
}

/// A connected shell with hold-to-talk on and speech input ready, under `settings`.
pub(in crate::platform::shell) fn ready_on(
    (mut shell, heard): (Shell, async_channel::Receiver<ControlToBrain>),
    settings: LinkEvent,
) -> (Shell, async_channel::Receiver<ControlToBrain>) {
    // Session 1's output, as a connection opens it with talk-back off: none.
    shell.link.output().begin_quiet(1);
    shell.voice_models = VoiceModels::BOTH;
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::Ready,
            spoken_replies: PartState::Ready,
            multilingual: None,
            gpu: None,
        },
    });
    shell.apply(settings);
    assert_eq!(
        shell.prefs.hold_to_talk_notice(shell.voice_models),
        None,
        "hold-to-talk is on"
    );
    shell.owed.clear();
    (shell, heard)
}

pub(in crate::platform::shell) fn key(shell: &mut Shell, key: HoldKey, now: Instant) {
    let stamp = stamp(&shell.link);
    shell.native(NativeEvent::Hold { stamp, key }, now);
}

pub(in crate::platform::shell) fn warm(shell: &mut Shell, gesture: GestureId, now: Instant) {
    let offer = shell.hold.gates.offer_now();
    key(
        shell,
        HoldKey::Warm {
            gesture,
            qpc: 1,
            offer,
        },
        now,
    );
}

/// `gesture`'s hold is recognized with a generation armed for it, as its keys took the Esc, with
/// the pointer where its keys saw it.
pub(in crate::platform::shell) fn recognize(
    shell: &mut Shell,
    gesture: GestureId,
    pointer: Option<ReleasePointer>,
    now: Instant,
) {
    let generation = shell.link.microphone_gate().arm(gesture);
    assert!(generation.is_ok(), "armed");
    let recognized = HoldKey::Recognized {
        gesture,
        released_at: std::sync::Arc::default(),
        generation,
        qpc: 2,
        checked: None,
        cut: None,
        pointer,
    };
    key(shell, recognized, now);
}

/// On the welcome a recognized hold is refused before the owner hears it: its gate ends with its
/// inhibit, and the next key-down's gate holds the inhibit again. Mutation: arm the refused gate.
#[test]
fn a_hold_refused_on_the_welcome_retires_its_gate_and_inhibit() {
    let now = Instant::now();
    let mut welcome = settings_at(1, DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut welcome else {
        unreachable!("the fixture sends settings")
    };
    view.onboarded = false;
    let (mut shell, _heard) = ready(now, welcome);
    assert!(matches!(shell.page, Page::Welcome(_)));
    warm(&mut shell, G1, now);
    assert_eq!(
        shell.hold.gates.held(G1),
        Some(true),
        "key-down took the inhibit"
    );
    recognize(&mut shell, G1, None, now);
    shell.native(NativeEvent::Tick, now);
    assert_eq!(
        drained(&mut shell).0,
        [G1],
        "the refusal gives the Esc back"
    );
    assert_eq!(shell.hold.gates.held(G1), None, "its gate ended");
    warm(&mut shell, G2, now);
    assert_eq!(
        shell.hold.gates.held(G2),
        Some(true),
        "the inhibit was released"
    );
}

/// A stop still owed refuses the recognized hold with no notice step, only a refresh: the Esc
/// still goes back, once. Mutation: give the Esc back only on a notice that says so.
#[test]
fn a_hold_refused_with_only_a_refresh_gives_its_talk_escape_back() {
    let now = Instant::now();
    let (mut shell, _heard) = ready(now, settings_at(1, DockPosition::Center));
    let session = shell.session.clone().expect("connected");
    let earlier = ControlToBrain::VoiceHoldRecognized {
        gesture: GestureId(9),
        thread: Some(ThreadId(1)),
        selection: 1,
    };
    assert!(shell.link.send_control(&session, earlier));
    assert!(
        shell.link.voice_stop_pending(),
        "the earlier hold's stop is owed"
    );
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, None, now);
    shell.native(NativeEvent::Tick, now);
    assert_eq!(shell.hold.state.status, Some(Text::TurnBusy));
    assert!(shell.hold.state.pending.is_none(), "no hold was begun");
    assert_eq!(
        drained(&mut shell).0,
        [G1],
        "the refusal gives the Esc back"
    );
    shell.native(NativeEvent::Tick, now);
    assert!(drained(&mut shell).0.is_empty(), "once");
}

/// The settings with `microphone` saved.
pub(in crate::platform::shell) fn saved(microphone: Option<&str>) -> LinkEvent {
    let mut settings = settings_at(1, DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!("the fixture sends settings")
    };
    view.microphone = microphone.map(|id| MicrophoneId::new(id).expect("a valid id"));
    settings
}

/// A microphone that won't start, telling which one it was asked for.
pub(in crate::platform::shell) fn asked() -> (Start, async_channel::Receiver<Option<MicrophoneId>>)
{
    let (tell, asked) = async_channel::bounded(1);
    let start: Start = Box::new(move |reserved, _| {
        tell.try_send(reserved.microphone_for_tests().cloned())
            .expect("asked once");
        Err(MicError::Unavailable)
    });
    (start, asked)
}

/// A hold opens the microphone saved as it starts, not the one saved at key-down. Mutations: start
/// without the choice; read it as the hold is recognized.
#[test]
fn a_hold_opens_the_microphone_saved_when_it_starts() {
    for (before, at_start) in [
        (None, None),
        (Some("usb"), Some("usb")),
        (Some("usb"), Some("headset")),
        (Some("usb"), None),
    ] {
        let now = Instant::now();
        let (mut shell, _heard) = ready(now, saved(before));
        warm(&mut shell, G1, now);
        recognize(&mut shell, G1, None, now);
        shell.apply(saved(at_start));
        let (start, asked) = asked();
        shell.hold.start = Some(start);
        shell.apply(LinkEvent::VoiceHold {
            generation: 1,
            gesture: G1,
            status: HoldStatus::Admitted,
        });
        shell.native(NativeEvent::Tick, now);
        let opened = asked.try_recv().expect("the microphone started");
        assert_eq!(opened.as_ref().map(MicrophoneId::as_str), at_start);
    }
}

/// A hold has the Voice row read its list again as it starts a saved microphone and when that never
/// runs, and never for the system default. Mutations: skip either; count whatever the choice.
#[test]
fn a_hold_asks_for_a_fresh_list_only_with_a_saved_microphone() {
    for (microphone, starts, fails) in [(Some("usb"), 1, 2), (None, 0, 0)] {
        let now = Instant::now();
        let (mut shell, _heard) = ready(now, saved(microphone));
        warm(&mut shell, G1, now);
        recognize(&mut shell, G1, None, now);
        assert_eq!(shell.microphone_view().opens, 0, "not before it opens");
        shell.hold.start = Some(Box::new(|reserved, alive| {
            MicOwner::start_reserved_with_for_tests(reserved, alive, |_, _, _, _| {
                Err(MicError::Unavailable)
            })
        }));
        shell.apply(LinkEvent::VoiceHold {
            generation: 1,
            gesture: G1,
            status: HoldStatus::Admitted,
        });
        shell.native(NativeEvent::Tick, now);
        assert_eq!(shell.microphone_view().opens, starts);
        shell.native(NativeEvent::Mic(MicEvent::Running(G1, None)), now);
        assert_eq!(shell.microphone_view().opens, fails);
    }
}

/// The brain admits the hold, and its microphone can't start: the Esc goes back, the gate and
/// inhibit retire, and the brain hears the hold stopped. Mutation: leave the refused start's steps
/// unapplied.
#[test]
fn an_admitted_hold_whose_start_is_refused_ends_and_tells_the_brain() {
    let now = Instant::now();
    let (mut shell, heard) = ready(now, settings_at(1, DockPosition::Center));
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, None, now);
    assert!(shell.hold.state.pending.is_some(), "the hold was begun");
    assert!(drained(&mut shell).0.is_empty(), "the hold keeps its Esc");
    let told: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
    assert_eq!(
        told,
        [
            ControlToBrain::KeyDown {
                gesture: G1,
                t_qpc: 1
            },
            ControlToBrain::VoiceHoldRecognized {
                gesture: G1,
                thread: Some(ThreadId(1)),
                selection: 1
            },
        ]
    );
    shell.hold.start = Some(Box::new(|_, _| Err(MicError::Unavailable)));
    shell.apply(LinkEvent::VoiceHold {
        generation: 1,
        gesture: G1,
        status: HoldStatus::Admitted,
    });
    shell.native(NativeEvent::Tick, now);
    assert!(shell.hold.state.pending.is_none(), "the hold ended");
    assert_eq!(
        shell.hold.state.status,
        Some(Text::HoldMicrophoneUnavailable)
    );
    assert_eq!(drained(&mut shell).0, [G1], "its Esc goes back");
    assert_eq!(shell.hold.gates.held(G1), None, "its gate retired");
    assert!(
        shell.link.microphone_gate().arm(G2).is_ok(),
        "its generation retired"
    );
    warm(&mut shell, G2, now);
    assert_eq!(
        shell.hold.gates.held(G2),
        Some(true),
        "its inhibit was released"
    );
    let told: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
    assert_eq!(
        told,
        [
            ControlToBrain::GestureCancel { gesture: G1 },
            ControlToBrain::VoiceHoldStopped { gesture: G1 },
        ]
    );
}

/// Hold-to-talk is off: the recognized hold is refused and its Esc goes back once. The brain's
/// later admission of that gesture starts nothing and asks nothing more. Mutations: give the Esc
/// back only on a notice that says so, or keep the held gesture once its Esc is given back.
#[test]
fn a_refused_hold_gives_its_talk_escape_back_once_and_stays_refused() {
    let (link, _data) = LinkHandle::recording();
    let gate = link.microphone_gate();
    let mut shell = Shell::new(link.clone());
    shell.voice_models = VoiceModels::BOTH;
    shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
    let mut off = settings_at(1, kumochi_protocol::message::DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut off else {
        unreachable!()
    };
    view.hold_to_talk = false;
    shell.apply(off);
    shell.owed.clear();
    let now = Instant::now();
    let warm = HoldKey::Warm {
        gesture: G1,
        qpc: 1,
        offer: None,
    };
    shell.native(
        NativeEvent::Hold {
            stamp: stamp(&link),
            key: warm,
        },
        now,
    );
    let generation = gate.arm(G1).expect("armed");
    let recognized = HoldKey::Recognized {
        gesture: G1,
        released_at: std::sync::Arc::default(),
        generation: Ok(generation),
        qpc: 2,
        checked: None,
        cut: None,
        pointer: None,
    };
    shell.native(
        NativeEvent::Hold {
            stamp: stamp(&link),
            key: recognized,
        },
        now,
    );
    assert_eq!(
        drained(&mut shell).0,
        [G1],
        "the refusal gives the Esc back"
    );
    assert_eq!(shell.hold.state.status, Some(Text::HoldDisabled));
    shell.apply(LinkEvent::VoiceHold {
        generation: 1,
        gesture: G1,
        status: HoldStatus::Admitted,
    });
    shell.native(NativeEvent::Tick, now + Duration::from_secs(1));
    let listens = shell.owed.iter();
    let listens = listens.filter(|owed| matches!(owed, Owed::Next(Next::Listen(_))));
    assert_eq!(listens.count(), 0, "no microphone opens");
    assert!(drained(&mut shell).0.is_empty(), "nothing more is asked");
    assert!(shell.hold.state.pending.is_none(), "no hold was begun");
    assert!(
        gate.arm(GestureId(2)).is_ok(),
        "the refused generation retired"
    );
}

/// The admitted hold's microphone can't start: the hold ends with its sentence, which is the
/// peek's line one in the destructive colour for the failure's linger, and no longer. Mutation:
/// tell the peek the turn ended failed in place of the failure.
#[test]
fn a_microphone_refused_before_listening_shows_in_the_peek_for_its_linger() {
    let now = Instant::now();
    let (mut shell, _heard) = connected(now);
    let area = [0, 0, 800, 600];
    let placed = DockGeometry::new(Position::TopCenter, area, 1.0, Some(Visibility::Rest));
    shell.native(NativeEvent::DockPlaced(placed), now);
    shell.owed.clear();
    let session = shell.session.clone().expect("connected");
    let token = shell.link.microphone_gate().arm(G1).expect("armed");
    let reserved = token.reserve().expect("one start");
    let at = stamp(&shell.link);
    shell
        .hold
        .state
        .begin(token, at, session, false, None, false);
    shell.hold.start = Some(Box::new(|_, _| Err(MicError::Unavailable)));
    shell.after(After::Start(reserved), now);
    assert!(shell.hold.state.pending.is_none(), "the hold ended");
    assert!(
        shell.link.microphone_gate().arm(GestureId(2)).is_ok(),
        "its reservation retired"
    );
    shell.native(NativeEvent::Tick, now);
    let (_, copy, peek) = drained(&mut shell);
    assert_eq!(peek, [Some(Visibility::Open)]);
    let line = copy.last().expect("changed copy");
    assert_eq!(
        (line.first.as_str(), line.destructive),
        (
            "Microphone unavailable. Check microphone access and your input device, then try again.",
            true
        )
    );
    let end = now + FAILED_LINGER;
    shell.native(
        NativeEvent::Tick,
        now + FAILED_LINGER.saturating_sub(Duration::from_millis(1)),
    );
    let (_, copy, peek) = drained(&mut shell);
    assert!(
        copy.is_empty() && peek.is_empty(),
        "still within its linger"
    );
    shell.native(NativeEvent::Tick, end);
    let (_, copy, peek) = drained(&mut shell);
    assert_eq!(peek, [Some(Visibility::Rest)], "its linger passed");
    assert!(
        copy.last().is_some_and(|line| !line.destructive),
        "the failure left line one"
    );
}

/// A host that can't start speech input refuses a hold though the brain says its model is ready
/// and hold-to-talk is on: the Esc goes back, nothing begins or listens, and Settings' sentence for
/// it is the peek's line one in the destructive colour for the failure's linger and no longer, with
/// no pointer on the dock. Mutations: ask the host only once the model's state refuses, or end
/// that notice `Dropped`.
#[test]
fn a_host_that_cannot_hear_refuses_a_hold_and_says_so_for_the_failure_s_linger() {
    let now = Instant::now();
    let (mut shell, _heard) = placed_ready(now);
    shell.voice_models = VoiceModels::NONE;
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, None, now);
    assert!(shell.hold.state.pending.is_none(), "no hold was begun");
    assert_eq!(shell.hold.state.status, Some(Text::VoiceInputUnsupported));
    let listens = shell.owed.iter();
    let listens = listens.filter(|owed| matches!(owed, Owed::Next(Next::Listen(_))));
    assert_eq!(listens.count(), 0, "no microphone opens");
    shell.native(NativeEvent::Tick, now);
    let (escapes, copy, peek) = drained(&mut shell);
    assert_eq!(escapes, [G1], "the refusal gives the Esc back");
    assert_eq!(peek, [Some(Visibility::Open)]);
    let line = copy.last().expect("changed copy");
    assert_eq!(
        (line.first.as_str(), line.destructive),
        ("Speech input isn’t available in this build.", true)
    );
    let end = now + FAILED_LINGER;
    shell.native(
        NativeEvent::Tick,
        now + FAILED_LINGER.saturating_sub(Duration::from_millis(1)),
    );
    let (_, copy, peek) = drained(&mut shell);
    assert!(
        copy.is_empty() && peek.is_empty(),
        "still within its linger"
    );
    shell.native(NativeEvent::Tick, end);
    let (_, copy, peek) = drained(&mut shell);
    assert_eq!(peek, [Some(Visibility::Rest)], "its linger passed");
    assert!(
        copy.last().is_some_and(|line| !line.destructive),
        "the failure left line one"
    );
}

/// A hold refused because no speech model is installed leaves an open Settings window as it was.
/// Mutation: hide the window when a hold is refused.
#[test]
fn a_hold_refused_for_no_speech_model_leaves_settings_open() {
    let now = Instant::now();
    let (mut shell, _heard) = placed_ready(now);
    let row = SettingsTarget::Row(Row::ShowScreen);
    shell.surface(SurfaceEvent::OpenSettings(row), now);
    let settings = shell.popout().expect("Settings is open");
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::NotInstalled,
            spoken_replies: PartState::Ready,
            multilingual: None,
            gpu: None,
        },
    });
    shell.owed.clear();
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, None, now);
    shell.native(NativeEvent::Tick, now);
    assert_eq!(shell.hold.state.status, Some(Text::VoiceNotInstalled));
    assert!(shell.hold.state.pending.is_none(), "no hold was begun");
    assert_eq!(shell.popout(), Some(settings), "Settings stays open");
    assert!(
        !(shell.owed.iter()).any(|owed| matches!(owed, Owed::Next(Next::Window(_)))),
        "its window is asked nothing"
    );
}

/// `gesture`'s hold, recognized and admitted, with a fake microphone that holds until the hold
/// stops collecting; returns its worker's running receipt as the root would watch it. The shell is
/// connected on session 1 with hold-to-talk on.
pub(in crate::platform::shell) fn admitted(
    shell: &mut Shell,
    gesture: GestureId,
    pointer: Option<ReleasePointer>,
    now: Instant,
) -> async_channel::Receiver<Running> {
    shell.link.output().begin_quiet(1);
    shell.voice_models = VoiceModels::BOTH;
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::Ready,
            spoken_replies: PartState::Ready,
            multilingual: None,
            gpu: None,
        },
    });
    warm(shell, gesture, now);
    recognize(shell, gesture, pointer, now);
    admit_pending(shell, gesture, now)
}

pub(super) fn admit_pending(
    shell: &mut Shell,
    gesture: GestureId,
    now: Instant,
) -> async_channel::Receiver<Running> {
    shell.hold.start = Some(Box::new(|reserved, session| {
        MicOwner::start_reserved_with_for_tests(reserved, session, |token, session, running, _| {
            token.running_for_tests()?;
            let receipt = Running::for_tests(token.gesture(), 8_000);
            running.try_send(receipt).map_err(|_| MicError::Stale)?;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline
                && matches!(
                    token.mode(session, Instant::now()),
                    Ok(Mode::Preparing | Mode::Collecting)
                )
            {
                std::thread::park_timeout(Duration::from_millis(1));
            }
            assert!(
                Instant::now() < deadline,
                "the fake worker's hold never ended"
            );
            Ok(Finalization::Discarded(MicError::Cancelled))
        })
    }));
    shell.apply(LinkEvent::VoiceHold {
        generation: 1,
        gesture,
        status: HoldStatus::Admitted,
    });
    shell.native(NativeEvent::Tick, now);
    let listen = shell.owed.iter().find_map(|owed| match owed {
        Owed::Next(Next::Listen(listen)) => Some(listen.running.clone()),
        _ => None,
    });
    listen.expect("its microphone started")
}

/// [`listening_at`] with no pointer read.
pub(in crate::platform::shell) fn listening(
    shell: &mut Shell,
    gesture: GestureId,
    now: Instant,
) -> Join {
    listening_at(shell, gesture, None, now)
}

/// [`admitted`], then its running receipt as the root tells it: the hold listens. Returns the
/// microphone the pump handed the root to join.
pub(super) fn listening_at(
    shell: &mut Shell,
    gesture: GestureId,
    pointer: Option<ReleasePointer>,
    now: Instant,
) -> Join {
    let running = admitted(shell, gesture, pointer, now);
    listening_from(shell, gesture, &running, now)
}

pub(super) fn listening_from(
    shell: &mut Shell,
    gesture: GestureId,
    running: &async_channel::Receiver<Running>,
    now: Instant,
) -> Join {
    let running = running.recv_blocking().expect("it runs");
    let running = MicEvent::Running(gesture, Some(running));
    shell.native(NativeEvent::Mic(running), now);
    assert_eq!(shell.hold.state.status, Some(Text::HoldListening));
    let mut owed = shell.owed.iter();
    let at = owed.position(|owed| matches!(owed, Owed::Next(Next::Join(_))));
    match shell.owed.remove(at.expect("its microphone collects")) {
        Owed::Next(Next::Join(join)) => *join,
        _ => unreachable!("found above"),
    }
}

/// `join`'s keys cancel its hold, and the root joins its microphone: its receipt, as the root
/// tells it, ends the hold.
pub(in crate::platform::shell) fn cancel(shell: &mut Shell, join: Join, now: Instant) {
    let gesture = join.token.gesture();
    let end = HoldKey::End {
        gesture,
        reason: HoldEnd::Cancelled,
        released_at: now,
        qpc: 3,
        pointer: None,
        display: None,
        held: TalkHeld::default(),
        continuous: false,
    };
    key(shell, end, now);
    finish_cancel(shell, join, now);
}

fn finish_cancel(shell: &mut Shell, join: Join, now: Instant) {
    let Join { mut mic, token, .. } = join;
    let gesture = token.gesture();
    let receipt = joined(&mut mic);
    shell.native(NativeEvent::Mic(MicEvent::Received(token)), now);
    let receipt = MicEvent::Receipt {
        gesture,
        receipt: receipt.map(|receipt| receipt.finalization),
        count: 0,
        stopped: None,
    };
    shell.native(NativeEvent::Mic(receipt), now);
}

#[test]
fn only_a_lost_release_tells_the_speaker_the_hold_was_cancelled() {
    use crate::platform::keys::tests::{
        Binding::{Custom, Default},
        after_missing_release,
    };
    use kumochi_shell_core::input::{Edge, Event, Key, PhysicalKey};

    let up = Event::Key {
        key: Key::ChordFirst,
        edge: Edge::Up,
    };
    let other = Event::Key {
        key: Key::Other(PhysicalKey::new(7).unwrap()),
        edge: Edge::Down,
    };
    for (binding, interrupt, notice) in [
        (Default, None, true),
        (Custom, None, true),
        (Default, Some(up), true),
        (Custom, Some(up), true),
        (Default, Some(other), false),
        (Custom, Some(other), false),
        (Default, Some(Event::Escape), false),
        (Custom, Some(Event::Reset), false),
    ] {
        let now = Instant::now();
        let (mut shell, heard) = placed_ready(now);
        let join = listening(&mut shell, G1, now);
        shell.owed.clear();
        key(&mut shell, after_missing_release(binding, interrupt), now);
        finish_cancel(&mut shell, join, now);
        shell.native(NativeEvent::Tick, now);
        assert_eq!(shell.hold.state.status, Some(Text::HoldCancelled));
        assert!(!shell.link.input_is(G1));
        assert_eq!(gesture_cancels(&heard), [G1]);
        let (_, copy, _) = drained(&mut shell);
        let shown = copy
            .last()
            .is_some_and(|line| line.first == "Speech input cancelled." && line.destructive);
        assert_eq!(shown, notice, "{binding:?}, interrupt={interrupt:?}");
        if notice {
            shell.native(NativeEvent::Tick, now + FAILED_LINGER);
            assert_eq!(drained(&mut shell).2, [Some(Visibility::Rest)]);
        }
    }
}

#[test]
fn a_cancelled_microphones_receipt_can_beat_the_lost_release_to_the_pump() {
    use crate::platform::keys::tests::{Binding::Default, after_missing_release};

    let now = Instant::now();
    let (mut shell, _heard) = placed_ready(now);
    let join = listening(&mut shell, G1, now);
    shell.link.microphone_gate().cancel(G1);
    finish_cancel(&mut shell, join, now);
    assert!(shell.hold.state.pending.is_none());
    assert!(shell.hold.failed.is_none());
    key(&mut shell, after_missing_release(Default, None), now);
    assert_eq!(shell.hold.failed, Some((now, Text::HoldCancelled)));
    let later = now + FAILED_LINGER;
    key(&mut shell, after_missing_release(Default, None), later);
    assert_eq!(shell.hold.failed(later), None);
    let now = Instant::now();
    let (mut shell, _heard) = placed_ready(now);
    let join = listening(&mut shell, G2, now);
    key(&mut shell, after_missing_release(Default, None), now);
    assert!(shell.hold.state.live(G2));
    assert_eq!(shell.hold.failed(now), None);
    cancel(&mut shell, join, now);
}

/// `mic`'s receipt once its worker is joined; one that doesn't come in 5 s fails the test.
#[expect(
    clippy::panic_in_result_fn,
    reason = "a receipt that never comes fails the test"
)]
pub(super) fn joined(mic: &mut MicOwner) -> Result<StopReceipt, MicError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut receipt = std::pin::pin!(mic.receipt());
    loop {
        let cx = &mut std::task::Context::from_waker(std::task::Waker::noop());
        if let std::task::Poll::Ready(receipt) = receipt.as_mut().poll(cx) {
            return receipt;
        }
        assert!(
            Instant::now() < deadline,
            "the microphone's receipt never came"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Hold 1 is released and its device joined while its forwarder still drains its tail; hold 2 is
/// recognized then and refused (no inhibit). Hold 1 keeps its input, so its tail still crosses,
/// and it finishes with its key-up. Mutation: track a hold's input at recognition.
#[test]
fn a_refused_newer_hold_leaves_the_older_hold_s_tail() {
    let now = Instant::now();
    let (mut shell, heard) = ready(now, settings_at(1, DockPosition::Center));
    let Join { mut mic, token, .. } = listening(&mut shell, G1, now);
    // As the keys' reducer does before the pump hears the release.
    shell.link.microphone_gate().release(G1);
    let end = HoldKey::End {
        gesture: G1,
        reason: HoldEnd::Released,
        released_at: now,
        qpc: 3,
        pointer: None,
        display: None,
        held: TalkHeld::default(),
        continuous: true,
    };
    key(&mut shell, end, now);
    assert!(joined(&mut mic).is_ok(), "its device joined");
    shell.native(NativeEvent::Mic(MicEvent::Received(token)), now);
    recognize(&mut shell, G2, None, now);
    assert!(
        shell.link.input_is(G1),
        "hold 2's refusal left hold 1's tail"
    );
    let receipt = MicEvent::Receipt {
        gesture: G1,
        receipt: Ok(Finalization::Released { packets: 2 }),
        count: 2,
        stopped: None,
    };
    shell.native(NativeEvent::Mic(receipt), now);
    let key_ups = std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|told| matches!(told, ControlToBrain::KeyUp { gesture: G1, .. }));
    assert_eq!(key_ups.count(), 1, "hold 1 finished");
}

/// The level the pump handed the root's Kumo since the last call, as long as it handed one.
fn heard_once(shell: &mut Shell, what: &str) -> VoiceLevel {
    let owed = shell.owed.drain(..);
    let heard: Vec<_> = owed
        .filter_map(|owed| match owed {
            Owed::Next(Next::Heard(level)) => Some(level),
            _ => None,
        })
        .collect();
    let [level] = <[_; 1]>::try_from(heard).expect(what);
    level
}

/// No level handed to the root's Kumo since the last call.
fn heard_none(shell: &mut Shell) -> bool {
    let mut owed = shell.owed.drain(..);
    !owed.any(|owed| matches!(owed, Owed::Next(Next::Heard(_))))
}

/// Kumo follows a pending hold's own level, told once as the hold begins and once as it ends,
/// and an ended hold leaves it at 0 though the hold's level wasn't cleared, whether its keys
/// cancel it while it listens or the brain is lost under it. Mutations: never hand the root a
/// silent level at a hold's end; tell the level on every turn; keep the ended hold as the one
/// told.
#[test]
fn an_ended_hold_leaves_kumo_s_heard_level_at_0() {
    const SHOUT: [i16; 64] = [i16::MAX; 64];
    let now = Instant::now();
    let (mut shell, _heard) = ready(now, settings_at(1, DockPosition::Center));
    let join = listening(&mut shell, G1, now);
    let level = join.route.level.clone();
    let shown = heard_once(&mut shell, "the hold's level, told once");
    level.hear_for_tests(&SHOUT);
    assert_eq!(shown.read(), 1.0, "the root follows the hold's own level");
    shell.native(NativeEvent::Tick, now);
    assert!(heard_none(&mut shell), "a later turn tells nothing");
    cancel(&mut shell, join, now);
    let ended = heard_once(&mut shell, "the hold's end, told once");
    assert_eq!((ended.read(), level.read()), (0.0, 1.0));
    shell.native(NativeEvent::Tick, now);
    assert!(heard_none(&mut shell), "nor after the end");

    let (mut shell, _heard) = ready(now, settings_at(1, DockPosition::Center));
    warm(&mut shell, G2, now);
    recognize(&mut shell, G2, None, now);
    let hold = shell
        .hold
        .state
        .pending
        .as_ref()
        .expect("the hold was begun");
    hold.level().hear_for_tests(&SHOUT);
    let shown = heard_once(&mut shell, "the lost hold's level, told once");
    assert_eq!(shown.read(), 1.0, "the lost hold's own level");
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.native(NativeEvent::Tick, now);
    assert!(shell.hold.state.pending.is_none(), "the hold ended");
    let ended = heard_once(&mut shell, "the lost hold's end, told once");
    assert_eq!(ended.read(), 0.0);
    shell.native(NativeEvent::Tick, now);
    assert!(heard_none(&mut shell), "nor after the loss");
}

/// A connected shell whose dock rests placed, so the peek's changes are told.
pub(in crate::platform::shell) fn placed_ready(
    now: Instant,
) -> (Shell, async_channel::Receiver<ControlToBrain>) {
    let (mut shell, heard) = ready(now, settings_at(1, DockPosition::Center));
    let area = [0, 0, 800, 600];
    let placed = DockGeometry::new(Position::TopCenter, area, 1.0, Some(Visibility::Rest));
    shell.native(NativeEvent::DockPlaced(placed), now);
    shell.owed.clear();
    (shell, heard)
}

/// The peek's turn begins at Listening, with the microphone's running receipt, not when the hold
/// begins or is admitted. Mutation: map the owner's `Step::TurnBegan` to `PeekEvent::TurnBegan`.
#[test]
fn the_peek_s_turn_begins_at_the_running_receipt_and_not_before() {
    let now = Instant::now();
    let (mut shell, _heard) = placed_ready(now);
    let running = admitted(&mut shell, G1, None, now);
    assert_eq!(shell.hold.state.status, Some(Text::HoldPreparing));
    assert!(
        drained(&mut shell).2.is_empty(),
        "no turn before the receipt"
    );
    let running = MicEvent::Running(G1, Some(running.recv_blocking().expect("it runs")));
    shell.native(NativeEvent::Mic(running), now);
    assert_eq!(shell.hold.state.status, Some(Text::HoldListening));
    let (_, copy, peek) = drained(&mut shell);
    assert_eq!(peek, [Some(Visibility::Open)]);
    let line = copy.last().expect("changed copy");
    assert_eq!(
        (line.first.as_str(), line.second.as_str(), line.destructive),
        ("Listening", "Voice on", false),
        "the peek reads Listening over the glance row"
    );
}

/// A running receipt whose claim is busy is checked again after `RECHECK`, which wakes the pump
/// then; the hold listens once the claim is free. Mutation: drop the recheck from the wake.
#[test]
fn a_busy_claim_wakes_the_pump_to_check_again() {
    let now = Instant::now();
    let (mut shell, _heard) = placed_ready(now);
    let running = admitted(&mut shell, G1, None, now).recv_blocking();
    shell.owed.clear();
    shell.link.output().refuse(1);
    let running = MicEvent::Running(G1, Some(running.expect("it runs")));
    shell.native(NativeEvent::Mic(running), now);
    assert_eq!(shell.hold.state.status, Some(Text::HoldPreparing));
    let at = now + RECHECK;
    let wakes = shell.owed.iter().filter_map(|owed| match owed {
        Owed::Next(Next::Wake(wake)) => Some(*wake),
        _ => None,
    });
    assert_eq!(wakes.collect::<Vec<_>>(), [at]);
    shell.native(NativeEvent::Tick, at);
    assert_eq!(shell.hold.state.status, Some(Text::HoldListening));
}

/// A microphone that opens or stops too slowly ends its hold with a notice, and keeps its
/// generation, so nothing else opens the device, until its late receipt, whose own ending the
/// notice then shows. Mutations: drop
/// `MicEvent::Unavailable`; retire the generation, or forget the hold, as the notice shows.
#[test]
fn a_stalled_microphone_says_so_and_keeps_its_device_until_its_receipt() {
    for opening in [true, false] {
        let now = Instant::now();
        let (mut shell, _heard) = placed_ready(now);
        let mut joining = None;
        if opening {
            let _running = admitted(&mut shell, G1, None, now);
        } else {
            joining = Some(listening(&mut shell, G1, now));
        }
        let token = (shell.hold.state.pending.as_ref())
            .expect("the hold is pending")
            .token()
            .clone();
        shell.native(NativeEvent::Mic(MicEvent::Unavailable(token.clone())), now);
        assert_eq!(shell.hold.state.status, Some(Text::HoldUnavailable));
        assert!(shell.hold.state.pending.is_some(), "its receipt is owed");
        assert!(!token.retired());
        assert!(shell.link.microphone_gate().arm(G2).is_err());

        if let Some(Join { mut mic, token, .. }) = joining {
            let receipt = joined(&mut mic).map(|receipt| receipt.finalization);
            shell.native(NativeEvent::Mic(MicEvent::Received(token)), now);
            let receipt = MicEvent::Receipt {
                gesture: G1,
                receipt,
                count: 0,
                stopped: None,
            };
            shell.native(NativeEvent::Mic(receipt), now);
            assert!(shell.hold.state.pending.is_none());
            assert_eq!(shell.hold.state.status, Some(Text::HoldCancelled));
            assert!(shell.link.microphone_gate().arm(G2).is_ok());
        }
    }
}

/// The run the brain answers G1 with.
pub(in crate::platform::shell) const ANSWER: RunId = RunId(2);

/// [`placed_ready`], then G1 listens and is released: its device joins and its key-up goes, so
/// the brain may answer it.
pub(in crate::platform::shell) fn released(
    now: Instant,
) -> (Shell, async_channel::Receiver<ControlToBrain>) {
    released_on(placed_ready(now), now)
}

/// The same on a shell already ready for holds.
pub(in crate::platform::shell) fn released_on(
    (mut shell, heard): (Shell, async_channel::Receiver<ControlToBrain>),
    now: Instant,
) -> (Shell, async_channel::Receiver<ControlToBrain>) {
    let Join { mut mic, token, .. } = listening(&mut shell, G1, now);
    shell.link.microphone_gate().release(G1);
    let end = HoldKey::End {
        gesture: G1,
        reason: HoldEnd::Released,
        released_at: now,
        qpc: 3,
        pointer: None,
        display: None,
        held: TalkHeld::default(),
        continuous: true,
    };
    key(&mut shell, end, now);
    assert!(joined(&mut mic).is_ok(), "its device joined");
    shell.native(NativeEvent::Mic(MicEvent::Received(token)), now);
    let receipt = MicEvent::Receipt {
        gesture: G1,
        receipt: Ok(Finalization::Released { packets: 2 }),
        count: 2,
        stopped: None,
    };
    shell.native(NativeEvent::Mic(receipt), now);
    shell.owed.clear();
    (shell, heard)
}

/// A hold in the shown box is released and its run named Thinking: Voice still owns it, its run
/// moves, and its input is tracked.
pub(in crate::platform::shell) fn thinking_in_chat(shell: &mut Shell) {
    thinking_in(shell, ThreadId(1));
}

/// Hold 1 listened, was released and is sent, with no run named for it yet.
pub(in crate::platform::shell) fn sent(shell: &mut Shell) {
    let now = Instant::now();
    let join = listening(shell, G1, now);
    let_go(shell, join, now);
}

/// `join`'s keys release hold 1, and its microphone's receipt sends it.
pub(in crate::platform::shell) fn let_go(shell: &mut Shell, join: Join, now: Instant) {
    keys_up(shell, now);
    collected(shell, join, now);
    assert!(shell.link.input_is(G1));
}

/// Hold 1's keys come up.
pub(in crate::platform::shell) fn keys_up(shell: &mut Shell, now: Instant) {
    keys_up_of(shell, G1, now);
}

/// `gesture`'s keys come up.
pub(in crate::platform::shell) fn keys_up_of(shell: &mut Shell, gesture: GestureId, now: Instant) {
    shell.link.microphone_gate().release(gesture);
    key(
        shell,
        HoldKey::End {
            gesture,
            reason: HoldEnd::Released,
            released_at: now,
            qpc: 3,
            pointer: None,
            display: None,
            held: TalkHeld::default(),
            continuous: true,
        },
        now,
    );
}

/// `join`'s microphone, released with hold 1's keys, hands over its receipt.
pub(in crate::platform::shell) fn collected(shell: &mut Shell, join: Join, now: Instant) {
    let Join { mut mic, token, .. } = join;
    assert!(joined(&mut mic).is_ok(), "the fake microphone joined");
    shell.native(NativeEvent::Mic(MicEvent::Received(token)), now);
    shell.native(
        NativeEvent::Mic(MicEvent::Receipt {
            gesture: G1,
            receipt: Ok(Finalization::Released { packets: 2 }),
            count: 2,
            stopped: None,
        }),
        now,
    );
}

/// As `thinking_in_chat`, with the hold's run named on `thread`.
pub(in crate::platform::shell) fn thinking_in(shell: &mut Shell, thread: ThreadId) {
    sent(shell);
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread,
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Hold { gesture: G1 }),
    });
    assert_eq!(shell.chat.runs().stoppable(), Some(RunId(5)));
    assert_eq!(shell.hold.state.status, Some(Text::HoldThinking));
    assert_eq!(shell.hold.state.escape_owner(), Some(G1));
    assert!(shell.link.input_is(G1));
}

/// The gestures of the `GestureCancel`s sent on `heard`.
pub(in crate::platform::shell) fn gesture_cancels(
    heard: &async_channel::Receiver<ControlToBrain>,
) -> Vec<GestureId> {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter_map(|message| match message {
            ControlToBrain::GestureCancel { gesture } => Some(gesture),
            _ => None,
        })
        .collect()
}

/// The thinking hold is over: exactly one cancel went, and neither Voice nor the link's input
/// still owns it.
pub(in crate::platform::shell) fn assert_chat_hold_retired(
    shell: &Shell,
    heard: &async_channel::Receiver<ControlToBrain>,
) {
    assert_eq!(gesture_cancels(heard), [G1]);
    assert!(!shell.hold.state.owns(G1));
    assert!(!shell.link.input_is(G1));
    assert_eq!(shell.chat.runs().stoppable(), None);
}

/// G1's run reaches `phase`.
pub(in crate::platform::shell) fn answer(shell: &mut Shell, phase: Phase) {
    answer_on(shell, ThreadId(1), phase);
}

/// The same with the run on `thread`.
pub(in crate::platform::shell) fn answer_on(shell: &mut Shell, thread: ThreadId, phase: Phase) {
    shell.apply(LinkEvent::RunState {
        generation: 1,
        run: ANSWER,
        thread,
        phase,
        error: None,
        origin: Some(RunOrigin::Hold { gesture: G1 }),
    });
}

/// G1's run tells `message` on the pair.
pub(in crate::platform::shell) fn tell(shell: &mut Shell, message: DataToShell) {
    shell.apply(LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    });
}

/// G1's run shows its reply's first text.
fn reply(shell: &mut Shell) {
    let delta = "Yes.".into();
    tell(shell, DataToShell::AssistantText { run: ANSWER, delta });
}

/// G1's run says its reply speaks, then shows its first text.
fn spoken_reply(shell: &mut Shell) {
    tell(
        shell,
        DataToShell::ReplySpeech {
            run: ANSWER,
            spoken: true,
        },
    );
    reply(shell);
}

/// The answer's one segment playing.
const PLAYING: Frontier = Frontier {
    run: ANSWER,
    started: Some(SegmentId(0)),
    finished: None,
    silent: false,
    heard: false,
    unspoken: [0; kumochi_shell_core::speaker::SEGMENT_WORDS],
};
/// Its playback stopped, or bound with talk-back off: no sound is coming, none of it heard.
const SILENCED: Frontier = Frontier {
    silent: true,
    ..PLAYING
};
/// It all played, and the pair's close silenced the run.
const HEARD: Frontier = Frontier {
    finished: Some(SegmentId(0)),
    silent: true,
    heard: true,
    ..PLAYING
};

/// The peek's visibility as the pump told it at `at`, if it changed.
pub(in crate::platform::shell) fn peek_at(
    shell: &mut Shell,
    at: Instant,
) -> Vec<Option<Visibility>> {
    shell.native(NativeEvent::Tick, at);
    drained(shell).2
}

/// A hold whose run answers keeps the peek's turn while the answer's speech plays, past its end
/// and the pair's close, and lingers 1.5 s once the run is done with all of it heard. Mutation:
/// end the answered turn at the answer, as before.
#[test]
fn an_answered_hold_lingers_spoken_once_its_whole_answer_was_heard() {
    let now = Instant::now();
    let (mut shell, _heard) = released(now);
    let speak = (shell.session.as_ref().expect("connected")).speak_for_tests(ANSWER);
    answer(&mut shell, Phase::Answering);
    assert!(
        shell.hold.state.pending.is_none(),
        "the run took the hold over"
    );
    assert_eq!(peek_at(&mut shell, now), [], "the answer keeps the turn");
    spoken_reply(&mut shell);
    assert_eq!(peek_at(&mut shell, now), [], "so does its announced reply");
    speak(PLAYING);
    assert_eq!(peek_at(&mut shell, now), [], "so does its speech");
    speak(HEARD);
    assert_eq!(
        peek_at(&mut shell, now),
        [],
        "and its end, until the run is done"
    );
    let before = Instant::now();
    answer(&mut shell, Phase::Done);
    let after = Instant::now();
    let linger = Duration::from_millis(1500);
    let almost = before + linger.saturating_sub(Duration::from_millis(1));
    assert_eq!(peek_at(&mut shell, almost), [], "lingering");
    assert_eq!(
        peek_at(&mut shell, after + linger),
        [Some(Visibility::Rest)]
    );
}

/// An answered hold whose speech can't end heard drops the turn with no linger: a stop, another run taking the output, a run done
/// before all of it played or failed or interrupted while it plays, or a lost pair. Mutations:
/// linger `Spoken` without reading `heard`; keep waiting on a silenced frontier, another run's
/// frontier or a failed run.
#[test]
fn an_answered_hold_whose_answer_was_not_all_heard_drops_its_turn() {
    type Case = (&'static str, fn(&mut Shell, &dyn Fn(Frontier)));
    let cases: [Case; 6] = [
        ("another run speaks", |shell, _| {
            let other = RunId(3);
            let session = shell.session.as_ref().expect("connected");
            session.speak_for_tests(other)(Frontier {
                run: other,
                ..PLAYING
            });
        }),
        ("failed", |shell, _| {
            answer(shell, Phase::Failed);
        }),
        ("interrupted", |shell, _| {
            answer(shell, Phase::Interrupted);
        }),
        ("stopped", |_, speak| {
            speak(SILENCED);
        }),
        ("done unheard", |shell, _| {
            answer(shell, Phase::Done);
        }),
        // The brain stores a held turn before it answers; an unstored one's loss says so.
        ("pair lost", |shell, _| {
            tell(shell, DataToShell::HoldStored { gesture: G1 });
            shell.apply(LinkEvent::State(LinkState::Reconnecting));
        }),
    ];
    for (name, then) in cases {
        let now = Instant::now();
        let (mut shell, _heard) = released(now);
        let speak = (shell.session.as_ref().expect("connected")).speak_for_tests(ANSWER);
        speak(PLAYING);
        answer(&mut shell, Phase::Answering);
        spoken_reply(&mut shell);
        assert_eq!(
            peek_at(&mut shell, now),
            [],
            "{name}: the answer keeps the turn"
        );
        then(&mut shell, &speak);
        let at = Instant::now();
        let told = peek_at(&mut shell, at);
        // A failed run then opens the peek again for its own failure.
        let failure = (name == "failed").then_some(Some(Visibility::Open));
        let want: Vec<_> = [Some(Some(Visibility::Rest)), failure]
            .into_iter()
            .flatten()
            .collect();
        assert_eq!((name, told), (name, want), "no linger");
    }
}

/// A newer hold takes the peek's turn from an older answer still speaking: that answer's end,
/// even all heard, leaves the newer turn open. The owner's `TurnBegan` stands in for the hold
/// that barges in, since a real one waits for the scripted speech to go quiet. Mutation: keep the
/// older answer's speech holding the turn when a newer hold begins.
#[test]
fn a_newer_hold_keeps_its_turn_when_the_older_answer_ends() {
    let now = Instant::now();
    let (mut shell, _heard) = released(now);
    let speak = (shell.session.as_ref().expect("connected")).speak_for_tests(ANSWER);
    speak(PLAYING);
    answer(&mut shell, Phase::Answering);
    spoken_reply(&mut shell);
    assert_eq!(peek_at(&mut shell, now), [], "the answer keeps the turn");
    shell.apply_hold([Step::TurnBegan], now);
    speak(HEARD);
    answer(&mut shell, Phase::Done);
    let at = Instant::now() + Duration::from_secs(2);
    assert_eq!(peek_at(&mut shell, at), [], "G2 still has the turn");
}

/// The root's `VoiceHoldStopped` the brain's queue refused on the open pair: the pump ends that
/// pair off the engine before the receipt's hold goes on. Mutation: drop the receipt's stop.
#[test]
fn a_refused_hold_stop_ends_its_pair_off_the_engine() {
    let now = Instant::now();
    let (mut shell, _heard) = placed_ready(now);
    let session = shell.session.clone().expect("connected");
    let receipt = MicEvent::Receipt {
        gesture: G1,
        receipt: Err(MicError::Cancelled),
        count: 0,
        stopped: Some((session, Sent::Seal(None))),
    };
    shell.native(NativeEvent::Mic(receipt), now);
    assert!(shell.session.is_none(), "the pair ended");
    let ended = shell
        .owed
        .iter()
        .filter(|owed| matches!(owed, Owed::Act(Act::End(_, ended)) if ended.generation() == 1));
    assert_eq!(ended.count(), 1);
}

/// A chord's key-down tells the root once, so Kumo's shader warms ahead of the peek it may open.
/// Mutation: drop the key-down's `ChordDown`.
#[test]
fn a_chord_s_key_down_tells_the_root_once() {
    let now = Instant::now();
    let (mut shell, _heard) = ready(now, settings_at(1, DockPosition::Center));
    warm(&mut shell, G1, now);
    let told = (shell.owed.iter())
        .filter(|owed| matches!(owed, Owed::Next(Next::ChordDown)))
        .count();
    assert_eq!(told, 1);
}

/// On the welcome, which refuses the chord's hold and typing panel, its key-down tells the root
/// nothing. Mutation: tell the root on every key-down.
#[test]
fn a_chord_s_key_down_on_the_welcome_tells_the_root_nothing() {
    let now = Instant::now();
    let mut welcome = settings_at(1, DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut welcome else {
        unreachable!("the fixture sends settings")
    };
    view.onboarded = false;
    let (mut shell, _heard) = ready(now, welcome);
    assert!(matches!(shell.page, Page::Welcome(_)));
    warm(&mut shell, G1, now);
    let told = (shell.owed.iter())
        .filter(|owed| matches!(owed, Owed::Next(Next::ChordDown)))
        .count();
    assert_eq!(told, 0);
}

/// A hold begins while an earlier failure lingers: the failure no longer leads the peek.
/// Mutation: don't clear the failure when a hold begins.
#[test]
fn a_newer_hold_clears_the_lingering_failure() {
    let now = Instant::now();
    let (mut shell, _heard) = placed_ready(now);
    shell.hold.failed = Some((now, Text::HoldMicrophoneUnavailable));
    let later = now + Duration::from_secs(1);
    assert!(shell.hold.failed(later).is_some(), "it lingers");
    warm(&mut shell, G1, later);
    recognize(&mut shell, G1, None, later);
    assert!(shell.hold.state.pending.is_some(), "the newer hold began");
    assert_eq!(shell.hold.failed(later), None);
}

/// The brain is lost under a hold that sent no words: it ends cancelled, with nothing to restore,
/// and its Esc goes back once. Mutation: drop the cancel after the loss.
#[test]
fn a_lost_brain_ends_a_pending_hold_and_gives_its_escape_back_once() {
    let now = Instant::now();
    let (mut shell, _heard) = ready(now, settings_at(1, DockPosition::Center));
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, None, now);
    assert!(shell.hold.state.pending.is_some(), "the hold was begun");
    shell.apply(LinkEvent::State(LinkState::Reconnecting));
    shell.native(NativeEvent::Tick, now);
    assert!(shell.hold.state.pending.is_none(), "the hold ended");
    assert_eq!(shell.hold.state.status, Some(Text::HoldCancelled));
    assert_eq!(drained(&mut shell).0, [G1], "its Esc goes back");
    shell.native(NativeEvent::Tick, now);
    assert!(drained(&mut shell).0.is_empty(), "once");
}

/// The dock's keys are lost under a pending hold: it ends cancelled, its Esc goes back and its
/// generation retires. Mutation: leave the hold to its deadline when the keys are lost.
#[test]
fn lost_keys_end_a_pending_hold_and_give_its_escape_back() {
    let now = Instant::now();
    let (mut shell, _heard) = ready(now, settings_at(1, DockPosition::Center));
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, None, now);
    assert!(shell.hold.state.pending.is_some(), "the hold was begun");
    shell.native(
        NativeEvent::KeysLost(crate::platform::shell::KeysLoss::Failed),
        now,
    );
    assert!(shell.hold.state.pending.is_none(), "the hold ended");
    assert_eq!(shell.hold.state.status, Some(Text::HoldCancelled));
    assert_eq!(drained(&mut shell).0, [G1], "its Esc goes back");
    assert!(
        shell.link.microphone_gate().arm(G2).is_ok(),
        "its generation retired"
    );
}

/// Where the pointer was is the user's: the event carrying it prints none of it, as text or as
/// its bytes. Mutation: print an end's pointer.
#[test]
fn no_debug_output_carries_a_hold_s_pointer() {
    let link = LinkHandle::detached();
    let pointer = Some(ReleasePointer(PhysicalPoint([31_337, 4_242])));
    let generation = link.microphone_gate().arm(G1);
    assert!(generation.is_ok(), "armed");
    let recognized = HoldKey::Recognized {
        gesture: G1,
        released_at: std::sync::Arc::default(),
        generation,
        qpc: 2,
        checked: None,
        cut: None,
        pointer,
    };
    let end = HoldKey::End {
        gesture: G1,
        reason: HoldEnd::Released,
        released_at: Instant::now(),
        qpc: 3,
        pointer,
        display: None,
        held: TalkHeld::default(),
        continuous: true,
    };
    for key in [recognized, end] {
        let event = NativeEvent::Hold {
            stamp: stamp(&link),
            key,
        };
        let text = format!("{event:?}");
        if let NativeEvent::Hold {
            key:
                HoldKey::Recognized {
                    generation: Ok(generation),
                    ..
                },
            ..
        } = event
        {
            generation.discard_unstarted().ok();
        }
        for marker in ["31337", "4242", "105, 122", "146, 16"] {
            assert!(!text.contains(marker), "{text} carries {marker}");
        }
    }
}

/// A hold's log lines name where it was and why, in fixed words: no key code, pointer, gesture or
/// spoken words, down to what a debug build logs. Mutation: log the gesture or the pointer.
#[test]
fn a_hold_s_log_lines_carry_only_fixed_words() {
    use kumochi_shell_core::input::{Edge, Event, Key, PhysicalKey};
    use kumochi_shell_core::presenter::fixture::logged_at;
    use kumochi_shell_core::voice::gates::CutView;

    use crate::platform::keys::Hold;
    use crate::platform::keys::tests::{Fake, chord, deliver};

    const WORDS: &str = "planted words";
    const KEYS: Fake = Fake { refuse: false };
    let now = Instant::now();
    let pointer = Some(ReleasePointer(PhysicalPoint([31_337, 4_242])));
    let settings = || settings_at(1, DockPosition::Center);
    let log = logged_at(tracing::Level::DEBUG, || {
        // Another key held down keeps the chord from being one; then a chord is recognized.
        for blocked in [true, false] {
            let (route, _told) = async_channel::unbounded();
            let keys = Hold::new(LinkHandle::recording().0, route, CutView::default(), || {});
            if blocked {
                let key = Key::Other(PhysicalKey::new(42).expect("a key"));
                let edge = Edge::Down;
                deliver(&keys, &KEYS, Event::Key { key, edge }, now);
            }
            if let Some(due) = chord(&keys, &KEYS, Edge::Down, now) {
                deliver(&keys, &KEYS, Event::Deadline, due);
            }
        }
        // Refused at admission, for a stop still owed.
        let (mut shell, _heard) = ready(now, settings());
        let session = shell.session.clone().expect("connected");
        let earlier = ControlToBrain::VoiceHoldRecognized {
            gesture: GestureId(9),
            thread: Some(ThreadId(1)),
            selection: 1,
        };
        assert!(shell.link.send_control(&session, earlier));
        warm(&mut shell, G1, now);
        recognize(&mut shell, G1, pointer, now);
        shell.native(NativeEvent::Tick, now);
        // Admitted, and its microphone can't start.
        let (mut shell, _heard) = ready(now, settings());
        warm(&mut shell, G1, now);
        recognize(&mut shell, G1, pointer, now);
        shell.hold.start = Some(Box::new(|_, _| Err(MicError::Unavailable)));
        shell.apply(LinkEvent::VoiceHold {
            generation: 1,
            gesture: G1,
            status: HoldStatus::Admitted,
        });
        // Heard and released, its words on their way back, and its microphone's receipt wrong.
        let (mut shell, _heard) = ready(now, settings());
        let join = listening_at(&mut shell, G1, pointer, now);
        keys_up(&mut shell, now);
        shell.apply(LinkEvent::Data {
            generation: 1,
            bytes: 40,
            message: DataToShell::HoldWords {
                gesture: G1,
                words: WORDS.into(),
            },
        });
        finish_cancel(&mut shell, join, now);
    });
    assert!(!log.contains(WORDS), "{log}");
    let lines: Vec<_> = (log.lines())
        .filter_map(|line| line.split_once("held speech input "))
        .map(|(_, line)| line)
        .collect();
    for stage in ["Gesture", "Admission", "CaptureStart", "CaptureReceipt"] {
        let stage = format!("stage={stage} ");
        assert!(lines.iter().any(|line| line.contains(&stage)), "{log}");
    }
    for line in lines {
        let fixed = (line.split_whitespace().skip(1)).all(|field| {
            field.split_once('=').is_some_and(|(name, value)| {
                ["stage", "reason", "by", "refused"].contains(&name)
                    && value.chars().all(char::is_alphabetic)
            })
        });
        assert!(fixed, "{line}");
    }
}

/// Moves the box to task 9's conversation, as a selection does, and settles the pump.
pub(in crate::platform::shell) fn leave_for_task(shell: &mut Shell, now: Instant) {
    assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    shell.chat_settle(now);
}

/// The speaker stops of G1's run the pump made so far, each true for a local one.
fn quieted(shell: &Shell) -> Vec<(RunId, bool)> {
    escape::speaker_stops(shell)
}

/// The `GestureCancel`s sent for `gesture`.
fn cancels(heard: &async_channel::Receiver<ControlToBrain>, gesture: GestureId) -> usize {
    std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|sent| *sent == ControlToBrain::GestureCancel { gesture })
        .count()
}

/// A listening hold is retired once when its conversation is left: one cancel goes, the hold
/// ends, and its keys coming up in an ordinary release send no `KeyUp`. Mutation: carry out no
/// retirement at the settle.
#[test]
fn a_listening_hold_is_cancelled_once_when_its_conversation_is_left() {
    let now = Instant::now();
    let (mut shell, heard) = placed_ready(now);
    let join = listening(&mut shell, G1, now);
    while heard.try_recv().is_ok() {}
    leave_for_task(&mut shell, now);
    assert!(!shell.hold.state.live(G1), "the hold ended");
    assert_eq!(cancels(&heard, G1), 1);
    // Its keys then come up as an ordinary release, and its device's receipt follows.
    let Join { mut mic, token, .. } = join;
    shell.link.microphone_gate().release(G1);
    let end = HoldKey::End {
        gesture: G1,
        reason: HoldEnd::Released,
        released_at: now,
        qpc: 3,
        pointer: None,
        display: None,
        held: TalkHeld::default(),
        continuous: true,
    };
    key(&mut shell, end, now);
    let receipt = joined(&mut mic).map(|receipt| receipt.finalization);
    shell.native(NativeEvent::Mic(MicEvent::Received(token)), now);
    let receipt = MicEvent::Receipt {
        gesture: G1,
        receipt,
        count: 2,
        stopped: None,
    };
    shell.native(NativeEvent::Mic(receipt), now);
    shell.chat_settle(now);
    let key_ups = std::iter::from_fn(|| heard.try_recv().ok()).filter(|sent| {
        matches!(
            sent,
            ControlToBrain::KeyUp { .. } | ControlToBrain::GestureCancel { .. }
        )
    });
    assert_eq!(key_ups.count(), 0, "nothing more for the retired hold");
}

/// A hold whose run is thinking, retired as its conversation is left: its cancel goes once, then
/// exactly that run's speaker is stopped. Mutation: drop custody's `Follow::Quiet`.
#[test]
fn leaving_an_adopted_holds_conversation_quiets_its_run_once() {
    let now = Instant::now();
    let (mut shell, heard) = released(now);
    escape::speak(&shell, Some((ANSWER.0, now + Duration::from_secs(600))));
    answer(&mut shell, Phase::Thinking);
    assert_eq!(quieted(&shell), []);
    while heard.try_recv().is_ok() {}
    leave_for_task(&mut shell, now);
    assert_eq!(cancels(&heard, G1), 1);
    assert_eq!(quieted(&shell), [(ANSWER, false)]);
}

/// A released hold retired before the brain named its run: the run named late is stopped as any
/// stop is, so its speaker stop follows. Mutation: send the late stop with a bare `send_control`.
#[test]
fn a_run_named_after_its_hold_was_retired_is_stopped_and_quieted() {
    let now = Instant::now();
    let (mut shell, heard) = released(now);
    escape::speak(&shell, Some((ANSWER.0, now + Duration::from_secs(600))));
    leave_for_task(&mut shell, now);
    assert_eq!(cancels(&heard, G1), 1);
    assert_eq!(quieted(&shell), [], "no run to quiet yet");
    answer(&mut shell, Phase::Thinking);
    let stops = std::iter::from_fn(|| heard.try_recv().ok())
        .filter(|sent| matches!(sent, ControlToBrain::Stop { run: ANSWER, .. }));
    assert_eq!(stops.count(), 1);
    assert_eq!(quieted(&shell), [(ANSWER, false)]);
}

/// Esc on a hold whose run is thinking cancels it once, then stops exactly that run's speaker
/// once. Mutation: drop custody's `Follow::Quiet`.
#[test]
fn escape_on_an_adopted_hold_quiets_its_run_once() {
    let now = Instant::now();
    let (mut shell, heard) = released(now);
    escape::speak(&shell, Some((ANSWER.0, now + Duration::from_secs(600))));
    answer(&mut shell, Phase::Thinking);
    while heard.try_recv().is_ok() {}
    // The press sends its cancel on the pair that tracked the hold, as a real link does.
    shell.link.set_recorded_generation(1);
    assert!(!shell.escape(Panel::Closed, now));
    assert_eq!(cancels(&heard, G1), 1);
    assert_eq!(quieted(&shell), [(ANSWER, false)]);
}

/// A model change queued G1's cancel while its run thinks; leaving its conversation, or Esc,
/// then retires G1 with no second cancel, and its run's speaker still stops exactly once, also
/// when the speaker is busy at first. Mutation: don't mark the model change's cancel as sent.
#[test]
fn a_model_changes_cancel_is_sent_once_and_still_quiets_the_adopted_run() {
    for (escape, busy) in [(false, false), (true, false), (false, true)] {
        let now = Instant::now();
        let (mut shell, heard) = released(now);
        let (commands, _tail) = shell.link.output().scripted(1);
        answer(&mut shell, Phase::Thinking);
        shell.link.set_recorded_generation(1);
        let session = shell.session.clone().expect("connected");
        let change = ControlToBrain::ThreadOp(ThreadOp::SetModel {
            request: 1,
            thread: ThreadId(1),
            choice: None,
        });
        while heard.try_recv().is_ok() {}
        assert!(shell.link.send_control(&session, change));
        if busy {
            shell.link.output().refuse(1);
        }
        if escape {
            assert!(!shell.escape(Panel::Closed, now));
        } else {
            leave_for_task(&mut shell, now);
        }
        // A busy speaker's retry is due `STOP_RETRY` after the offer, which read the clock.
        for tick in 1..=3 {
            shell.native(NativeEvent::Tick, Instant::now() + STOP_RETRY * 10 * tick);
        }
        assert_eq!(cancels(&heard, G1), 1, "escape {escape}, busy {busy}");
        let commands: Vec<_> = commands.try_iter().collect();
        assert_eq!(
            commands,
            [Command::Stop(ANSWER)],
            "escape {escape}, busy {busy}"
        );
        assert!(session.open(), "escape {escape}, busy {busy}");
    }
}

/// A retired hold whose cancel the pair refuses ends that pair: a cancel the brain never got
/// can't be undone locally. Mutation: `owner::enqueue` doesn't end the pair.
#[test]
fn a_refused_cancel_of_a_retired_hold_ends_its_pair() {
    let now = Instant::now();
    let (mut shell, heard) = released(now);
    answer(&mut shell, Phase::Thinking);
    let session = shell.session.clone().expect("connected");
    drop(heard);
    leave_for_task(&mut shell, now);
    assert!(!session.open(), "the pair ended");
}

/// Leaving an adopted hold's conversation while the speaker's owner is busy arms the stop's
/// retry in that same turn. Mutation: offer the retirement's stop only at the next event.
#[test]
fn leaving_an_adopted_hold_with_a_busy_speaker_arms_its_retry() {
    let now = Instant::now();
    let (mut shell, heard) = released(now);
    escape::speak(&shell, Some((ANSWER.0, now + Duration::from_secs(600))));
    answer(&mut shell, Phase::Thinking);
    while heard.try_recv().is_ok() {}
    shell.owed.clear();
    shell.link.output().refuse(1);
    leave_for_task(&mut shell, now);
    assert_eq!(cancels(&heard, G1), 1);
    assert_eq!(quieted(&shell), []);
    let retry = shell
        .hold
        .stop_retry
        .expect("the stop waits to be offered again");
    let woken =
        (shell.owed.iter()).any(|owed| matches!(owed, Owed::Next(Next::Wake(at)) if *at == retry));
    assert!(woken, "the pump wakes for the retry");
}

/// "Take me to that task", said with nothing open: input moves, the hold that asked goes on, and
/// the next hold goes to the task. Mutations: move only a typed request; cancel the asking hold.
#[test]
fn a_spoken_request_to_go_to_a_task_sends_the_next_hold_there() {
    let now = Instant::now();
    let (mut shell, heard) = placed_ready(now);
    shell.link.set_recorded_generation(1);
    thinking_in_chat(&mut shell);
    shell.owed.clear();
    shell.apply(LinkEvent::Focus {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(3),
    });
    assert_eq!(shell.hold.state.status, Some(Text::HoldThinking));
    assert!(shell.panel().is_none(), "nothing opens");
    for phase in [Phase::Answering, Phase::Done] {
        shell.apply(LinkEvent::RunState {
            generation: 1,
            run: RunId(5),
            thread: ThreadId(1),
            phase,
            error: None,
            origin: Some(RunOrigin::Hold { gesture: G1 }),
        });
    }
    assert!(!shell.hold.state.owns(G1), "the answer ended the hold");
    while let Ok(told) = heard.try_recv() {
        assert!(
            !matches!(told, ControlToBrain::GestureCancel { .. }),
            "{told:?}"
        );
    }
    let session = shell.session.clone().expect("connected");
    let stopped = ControlToBrain::VoiceHoldStopped { gesture: G1 };
    assert!(shell.link.send_control(&session, stopped));
    shell.link.accept_recorded_microphone_stop(1, G1);
    drop(admitted(&mut shell, G2, None, now));
    let threads: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok())
        .filter_map(|told| match told {
            ControlToBrain::VoiceHoldRecognized {
                gesture, thread, ..
            }
            | ControlToBrain::ScreenHoldRecognized {
                gesture, thread, ..
            } => Some((gesture, thread)),
            _ => None,
        })
        .collect();
    assert_eq!(threads, [(G2, Some(ThreadId(3)))]);
}

//! The pump's hold owner: a refused hold gives its talk Esc back once and stays refused, its gate
//! and inhibit retire, and a microphone refused before Listening shows in the peek for its linger.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    ControlToBrain, DockPosition, GestureId, HoldStatus, Incarnation, PartState, ThreadId,
    VoiceView,
};
use kumochi_shell_core::link::{LinkEvent, LinkHandle, Session};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::wanted::FAILED_LINGER;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::Stamp;
use kumochi_shell_core::voice::gates::After;

use super::super::capture_tests::connected;
use super::super::tests::settings_at;
use super::super::{DockGeometry, HoldKey, NativeEvent, Next, Owed, Page, PeekCopy, Shell};

const G1: GestureId = GestureId(1);
const G2: GestureId = GestureId(2);

fn stamp(link: &LinkHandle) -> Stamp {
    Stamp {
        target: (None, 0),
        session: 1,
        choice: link.choice_revision(),
    }
}

/// What the pump asked since the last call: the holds whose talk Esc goes back, the peek's copy
/// and the peek's visibility.
type Drained = (Vec<GestureId>, Vec<PeekCopy>, Vec<Option<Visibility>>);

fn drained(shell: &mut Shell) -> Drained {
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

/// A connected shell with hold-to-talk on and speech input ready, under `settings`.
fn ready(now: Instant, settings: LinkEvent) -> (Shell, async_channel::Receiver<ControlToBrain>) {
    let (mut shell, heard) = connected(now);
    // Session 1's output, as a connection opens it with talk-back off: none.
    shell.link.output().begin_quiet(1);
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::Ready,
            spoken_replies: PartState::Ready,
        },
    });
    shell.apply(settings);
    assert_eq!(
        shell.prefs.hold_to_talk_notice(),
        None,
        "hold-to-talk is on"
    );
    shell.owed.clear();
    (shell, heard)
}

fn key(shell: &mut Shell, key: HoldKey, now: Instant) {
    let stamp = stamp(&shell.link);
    shell.native(NativeEvent::Hold { stamp, key }, now);
}

fn warm(shell: &mut Shell, gesture: GestureId, now: Instant) {
    key(shell, HoldKey::Warm { gesture, qpc: 1 }, now);
}

/// `gesture`'s hold is recognized with a generation armed for it, as its keys took the Esc.
fn recognize(shell: &mut Shell, gesture: GestureId, now: Instant) {
    let generation = shell.link.microphone_gate().arm(gesture);
    assert!(generation.is_ok(), "armed");
    let recognized = HoldKey::Recognized {
        gesture,
        generation,
        qpc: 2,
        checked: None,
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
    recognize(&mut shell, G1, now);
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
    recognize(&mut shell, G1, now);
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

/// The brain admits the hold, and its microphone can't start here: the Esc goes back, the gate
/// and inhibit retire, and the brain hears the hold stopped. Mutation: leave the refused start's
/// steps unapplied.
#[test]
fn an_admitted_hold_whose_start_is_refused_ends_and_tells_the_brain() {
    let now = Instant::now();
    let (mut shell, heard) = ready(now, settings_at(1, DockPosition::Center));
    warm(&mut shell, G1, now);
    recognize(&mut shell, G1, now);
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
        generation: Ok(generation),
        qpc: 2,
        checked: None,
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
    assert!(drained(&mut shell).0.is_empty(), "nothing more is asked");
    assert!(shell.hold.state.pending.is_none(), "no hold was begun");
    assert!(
        gate.arm(GestureId(2)).is_ok(),
        "the refused generation retired"
    );
}

/// The admitted hold's microphone can't start here: the hold ends with its sentence, which is the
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

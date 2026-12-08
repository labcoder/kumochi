//! The pump's hold owner: a refused hold gives its talk Esc back once and stays refused, and a
//! microphone refused before Listening shows in the peek for its linger.

use std::time::{Duration, Instant};

use kumochi_protocol::message::{GestureId, HoldStatus, Incarnation};
use kumochi_shell_core::link::{LinkEvent, LinkHandle, Session};
use kumochi_shell_core::presence::geometry::Position;
use kumochi_shell_core::presence::geometry::peek::Visibility;
use kumochi_shell_core::presence::wanted::FAILED_LINGER;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::Stamp;
use kumochi_shell_core::voice::gates::After;

use super::super::capture_tests::connected;
use super::super::tests::settings_at;
use super::super::{DockGeometry, HoldKey, NativeEvent, Next, Owed, PeekCopy, Shell};

const G1: GestureId = GestureId(1);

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
        generation,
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

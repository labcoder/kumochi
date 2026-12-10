//! Welcome's microphone check in the pump: every way off the Voice step ends it, its join receipt
//! retires the gate however its owner goes, it and the sample exclude each other, and a chord
//! during it leaves it listening.

use std::cell::Cell;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{DockPosition, GestureId, PartState, VoiceView};
use kumochi_shell_core::input::hold::{Fence, Intent};
use kumochi_shell_core::input::{Edge, Event, Gesture, Key};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::platform::microphone::{
    Finalization, Generation, MicError, MicOwner, Mode, Running,
};
use kumochi_shell_core::voice::Stamp;

use super::super::capture_tests::connected;
use super::super::hold::Start;
use super::super::tests::settings_at;
use super::super::{HoldKey, NativeEvent, Next, Owed, Page, Shell};
use super::{CheckEvent, CheckView};
use crate::platform::check_source::{CheckAsk, CheckMic};
use crate::platform::erase::Press;
use crate::platform::settings_view::VoicePress;
use crate::platform::welcome_view::WelcomeInput;

/// A connected shell on Welcome's Voice step, its microphone available.
fn welcome_voice(now: Instant) -> Shell {
    let (mut shell, _controls) = connected(now);
    shell.link.output().begin_quiet(1);
    shell.apply(LinkEvent::Voice {
        generation: 1,
        view: VoiceView {
            speech_input: PartState::Ready,
            spoken_replies: PartState::Ready,
        },
    });
    let mut settings = settings_at(1, DockPosition::Center);
    let LinkEvent::Settings { view, .. } = &mut settings else {
        unreachable!("the fixture sends settings")
    };
    view.onboarded = false;
    shell.apply(settings);
    shell.show(Page::Welcome(Welcome::Voice));
    shell.owed.clear();
    shell
}

fn press(shell: &mut Shell, press: VoicePress, now: Instant) {
    let window = shell.window;
    shell.erase_pressed(
        Press::WelcomeVoice {
            window,
            generation: 1,
            press,
        },
        now,
    );
}

/// A worker that runs and holds on until its gate ends, then ends as the native adapter does.
fn scripted() -> Start {
    Box::new(|reserved, alive| {
        MicOwner::start_reserved_with_for_tests(reserved, alive, |token, session, running, _| {
            // As the native adapter does, an end before it runs is a discard, not a failure.
            if let Err(error) = token.running_for_tests() {
                return Ok(Finalization::Discarded(error));
            }
            let receipt = Running::for_tests(token.gesture(), 8_000);
            running.try_send(receipt).map_err(|_| MicError::Stale)?;
            let by = Instant::now() + Duration::from_secs(5);
            loop {
                match token.mode(session, Instant::now()) {
                    Ok(Mode::Preparing | Mode::Collecting) => {
                        assert!(Instant::now() < by, "the fake worker's check never ended");
                        std::thread::park_timeout(Duration::from_millis(1));
                    }
                    Ok(Mode::Release) => return Ok(Finalization::Released { packets: 0 }),
                    Err(error) => return Ok(Finalization::Discarded(error)),
                }
            }
        })
    })
}

/// Its running receipt, as the root would tell it.
fn running(shell: &mut Shell, now: Instant) -> GestureId {
    let listen = shell.owed.drain(..).find_map(|owed| match owed {
        Owed::Next(Next::Check(CheckAsk::Listen(gesture, running))) => Some((gesture, running)),
        _ => None,
    });
    let (gesture, running) = listen.expect("the check's microphone started");
    let running = running.recv_blocking().ok();
    shell.native(
        NativeEvent::Check(CheckEvent::Running(gesture, running)),
        now,
    );
    gesture
}

/// A check pressed open and listening, and its microphone as the root would join it.
fn listening(shell: &mut Shell, now: Instant) -> (GestureId, CheckMic) {
    shell.check.start = Some(scripted());
    press(shell, VoicePress::CheckMicrophone, now);
    let gesture = running(shell, now);
    let mic = shell.owed.drain(..).find_map(|owed| match owed {
        Owed::Next(Next::Check(CheckAsk::Join(joined, mic, _))) if joined == gesture => Some(mic),
        _ => None,
    });
    assert!(shell.check_view().listening);
    (gesture, mic.expect("its microphone goes to the root"))
}

/// The root's join: the receipt, told to the pump, and what it said.
fn joined(shell: &mut Shell, gesture: GestureId, mic: CheckMic, now: Instant) -> Finalization {
    let (_pcm, receipt) = mic.join().expect("the microphone");
    let receipt = receipt
        .recv_blocking()
        .expect("the receipt thread tells it");
    shell.native(
        NativeEvent::Check(CheckEvent::Receipt(gesture, receipt)),
        now,
    );
    receipt.expect("a confirmed stop").finalization
}

/// The next gesture the gate would take, armed: a hold after the check.
fn following(shell: &Shell) -> Result<Generation, MicError> {
    let gate = shell.link.microphone_gate();
    gate.arm(GestureId(
        u32::try_from(gate.latest()).expect("a gesture") + 1,
    ))
}

/// Every way off the Voice step ends the check by cancelling it; its receipt leaves the rows and
/// Kumo's level silent and the gate to the next hold. Mutation: drop `end` from
/// `left_welcome_voice`, then from `Shell::end`.
#[test]
fn leaving_the_voice_step_ends_the_check() {
    type Leave = fn(&mut Shell, Instant);
    let rows: [(&str, Leave, MicError); 7] = [
        (
            "Continue",
            |shell, _| {
                let window = shell.window;
                shell.welcome_pressed(window, 1, Welcome::Voice, WelcomeInput::Continue);
            },
            MicError::Cancelled,
        ),
        (
            "Back",
            |shell, _| {
                let window = shell.window;
                shell.welcome_pressed(window, 1, Welcome::Voice, WelcomeInput::Back);
            },
            MicError::Cancelled,
        ),
        (
            "Finish later",
            |shell, now| {
                let window = shell.window;
                shell.erase_pressed(Press::FinishLater { window }, now);
            },
            MicError::Cancelled,
        ),
        (
            "Esc",
            |shell, now| {
                let window = shell.window;
                shell.erase_pressed(Press::WelcomeEscape { window }, now);
            },
            MicError::Cancelled,
        ),
        (
            "Close",
            |shell, now| {
                let window = shell.window;
                shell.erase_pressed(Press::Close { window }, now);
            },
            MicError::Cancelled,
        ),
        (
            "quit",
            |shell, _| assert!(shell.ask_quit().is_some()),
            MicError::Cancelled,
        ),
        (
            "link lost",
            |shell, _| {
                let session = shell.session.as_ref().expect("connected");
                session
                    .alive()
                    .store(false, std::sync::atomic::Ordering::Release);
            },
            MicError::SessionLost,
        ),
    ];
    for (row, leave, reason) in rows {
        let now = Instant::now();
        let mut shell = welcome_voice(now);
        let (gesture, mic) = listening(&mut shell, now);
        assert!(
            following(&shell).is_err(),
            "{row}: the check holds the gate"
        );
        leave(&mut shell, now);
        if !matches!(row, "quit" | "link lost") {
            assert_ne!(shell.page, Page::Welcome(Welcome::Voice), "{row}");
        }
        if row != "link lost" {
            assert_eq!(shell.check_view(), CheckView::default(), "{row}");
        }
        shell.owed.clear();
        assert_eq!(
            joined(&mut shell, gesture, mic, now),
            Finalization::Discarded(reason),
            "{row}"
        );
        assert_eq!(shell.check_view(), CheckView::default(), "{row}");
        let heard: Vec<_> = (shell.owed.drain(..))
            .filter_map(|owed| match owed {
                Owed::Next(Next::Heard(level)) => Some(level.read()),
                _ => None,
            })
            .collect();
        assert_eq!(heard, [0.0], "{row}: Kumo's level goes silent");
        assert!(following(&shell).is_ok(), "{row}: a following hold arms");
    }
}

/// However the check's owner goes, before its running receipt was decided or after, without a
/// join, its generation retires and a following hold arms. Mutation: `CheckMic`'s drop doesn't
/// await the receipt.
#[test]
fn a_dropped_check_still_retires_its_gate() {
    for row in ["the pump with its microphone", "the root's join"] {
        let now = Instant::now();
        let mut shell = welcome_voice(now);
        let gate = shell.link.microphone_gate();
        if row == "the root's join" {
            let (_, mic) = listening(&mut shell, now);
            drop(mic);
        } else {
            shell.check.start = Some(scripted());
            press(&mut shell, VoicePress::CheckMicrophone, now);
            assert!(shell.check.mic.is_some(), "{row}: the pump holds it");
        }
        drop(shell);
        let next = GestureId(u32::try_from(gate.latest()).expect("a gesture") + 1);
        let by = Instant::now() + Duration::from_secs(2);
        while gate.arm(next).is_err() {
            assert!(Instant::now() < by, "{row}: the gate never retired");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Opening the check stops the sample, so Kumo's light never follows Kumo's own voice, and
/// playing the sample ends the check. Mutations: skip either line.
#[test]
fn the_check_and_the_sample_exclude_each_other() {
    let now = Instant::now();
    let mut shell = welcome_voice(now);
    shell.sample_plays();
    let (gesture, mic) = listening(&mut shell, now);
    assert!(shell.sample_view().stopping, "the check stopped the sample");
    press(&mut shell, VoicePress::PlaySample, now);
    assert_eq!(shell.check_view(), CheckView::default());
    assert_eq!(
        joined(&mut shell, gesture, mic, now),
        Finalization::Discarded(MicError::Cancelled)
    );
}

/// The keys number a chord during the check past it, so its arm is refused and its key-up
/// touches only its own number: the check listens on and ends cancelled, not released.
/// Mutation: the fence numbers from its own last gesture only.
#[test]
fn a_chord_during_the_check_leaves_it_listening() {
    let now = Instant::now();
    let mut shell = welcome_voice(now);
    let (gesture, mic) = listening(&mut shell, now);
    let level = shell.check.check.level().clone();
    level.hear_for_tests(&[8_192; 64]);
    let heard = level.read();
    let mut fence = Fence::new(shell.link.microphone_gate());
    let mut keys = Gesture::default();
    let mut chord = |event: Event, at: Instant| {
        fence
            .reduce(&mut keys, event, at, &Cell::new(false))
            .intents
    };
    let down = |key| Event::Key {
        key,
        edge: Edge::Down,
    };
    chord(down(Key::LeftControl), now);
    let warm = chord(down(Key::LeftAlt), now);
    let next = GestureId(gesture.0 + 1);
    assert!(matches!(warm, [Some(Intent::Warm(g)), None, None] if g == next));
    let at = now + Duration::from_millis(300);
    let [
        Some(Intent::Recognized {
            gesture: chord_id,
            generation,
        }),
        ..,
    ] = chord(Event::Deadline, at)
    else {
        panic!("the hold is recognized")
    };
    assert_eq!(
        (chord_id, generation.as_ref().err()),
        (next, Some(&MicError::Stale))
    );
    let stamp = Stamp {
        target: (None, 0),
        session: 1,
        choice: shell.link.choice_revision(),
    };
    let key = HoldKey::Recognized {
        gesture: chord_id,
        generation,
        qpc: 2,
        checked: None,
        pointer: None,
        cut: None,
    };
    shell.native(NativeEvent::Hold { stamp, key }, at);
    let up = Event::Key {
        key: Key::LeftAlt,
        edge: Edge::Up,
    };
    chord(up, at + Duration::from_millis(1));
    assert!(shell.check_view().listening, "the check listens on");
    assert_eq!(shell.check.check.level().read().to_bits(), heard.to_bits());

    press(&mut shell, VoicePress::StopCheck, now);
    assert_eq!(
        joined(&mut shell, gesture, mic, now),
        Finalization::Discarded(MicError::Cancelled)
    );
}

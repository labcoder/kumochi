//! Welcome's microphone check in the pump: every way off the Voice step ends it, its join receipt
//! retires the gate however its owner goes, it and the sample exclude each other, and a chord
//! during it leaves it listening.

use std::cell::Cell;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{DockPosition, GestureId, MicrophoneId, PartState, VoiceView};
use kumochi_shell_core::input::hold::{Fence, Intent};
use kumochi_shell_core::input::{Edge, Event, Key, NativeKeys};
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::onboarding::Welcome;
use kumochi_shell_core::platform::microphone::{
    Finalization, Generation, MicError, MicOwner, Mode, Running,
};
use kumochi_shell_core::settings::{MicrophoneAccess, MicrophoneDevice};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::Stamp;
use nsh_core::desktop::WindowState;
use nsh_core::element::{Component, Environment, IntoElement, NoEvent, Root, Scope, signal};
use nsh_core::{ApproxTextEngine, Core, MountItem, Points, Size};

use super::super::capture_tests::connected;
use super::super::erase_tests::microphone_check_ticket;
use super::super::hold::Start;
use super::super::hold::tests::{asked, saved};
use super::super::tests::settings_at;
use super::super::voice_settings::{Observation, Work};
use super::super::{HoldKey, NativeEvent, Next, Owed, Page, Shell};
use super::{CheckEvent, CheckView};
use crate::platform::check_source::CheckAsk;
use crate::platform::erase::{Press, Screen};
use crate::platform::settings_view::{self, VoicePress};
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
            multilingual: None,
            gpu: None,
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
    press(&mut shell, VoicePress::RefreshMicrophone, now);
    let ticket = microphone_check_ticket(&mut shell);
    shell.microphone_observed(
        ticket,
        Observation::Available {
            devices: std::sync::Arc::new([]),
            access: kumochi_shell_core::settings::MicrophoneAccess::Allowed,
        },
    );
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
fn listening(shell: &mut Shell, now: Instant) -> (GestureId, MicOwner) {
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
fn joined(shell: &mut Shell, gesture: GestureId, mut mic: MicOwner, now: Instant) -> Finalization {
    let by = Instant::now() + Duration::from_secs(5);
    let mut wait = std::pin::pin!(mic.receipt());
    let receipt = loop {
        let cx = &mut std::task::Context::from_waker(std::task::Waker::noop());
        if let std::task::Poll::Ready(receipt) = wait.as_mut().poll(cx) {
            break receipt;
        }
        assert!(Instant::now() < by, "the check's receipt never came");
        std::thread::sleep(Duration::from_millis(1));
    };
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

#[test]
fn a_lost_permission_cancels_the_check_when_its_stop_button_goes_away() {
    let now = Instant::now();
    let mut shell = welcome_voice(now);
    let (gesture, mic) = listening(&mut shell, now);
    press(&mut shell, VoicePress::RefreshMicrophone, now);
    let ticket = microphone_check_ticket(&mut shell);
    shell.microphone_observed(ticket, Observation::Blocked);
    assert!(!shell.microphone_view().can_check());
    assert!(!shell.check_view().listening);
    assert_eq!(
        joined(&mut shell, gesture, mic, now),
        Finalization::Discarded(MicError::Cancelled)
    );
    assert!(following(&shell).is_ok());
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
/// join, its generation retires and a following hold arms.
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

/// Mutation: start the check without the saved choice.
#[test]
fn the_check_opens_the_saved_microphone() {
    for microphone in [None, Some("usb")] {
        let now = Instant::now();
        let mut shell = welcome_voice(now);
        let mut settings = saved(microphone);
        let LinkEvent::Settings { view, .. } = &mut settings else {
            unreachable!("the fixture sends settings")
        };
        view.onboarded = false;
        shell.apply(settings);
        let (start, asked) = asked();
        shell.check.start = Some(start);
        press(&mut shell, VoicePress::CheckMicrophone, now);
        let opened = asked.try_recv().expect("the microphone started");
        assert_eq!(opened.as_ref().map(MicrophoneId::as_str), microphone);
    }
}

/// Welcome's Voice page over a live shell: the shell's screens go in, the row's presses come back,
/// and each list it asks for is answered with `connected`.
struct Row {
    core: Core<ApproxTextEngine>,
    screens: async_channel::Sender<Screen>,
    presses: async_channel::Receiver<VoicePress>,
    items: Vec<MountItem>,
    connected: bool,
    reads: usize,
}

impl Row {
    fn mount(shell: &mut Shell, connected: bool) -> Self {
        shell.erase_screen();
        let (screens, shown) = async_channel::unbounded();
        let (pressed, presses) = async_channel::unbounded();
        PAGE.set(Some((shell.screen.clone(), shown, pressed)));
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(440.0), Points(660.0)));
        let mut focused = WindowState::default();
        focused.visible = true;
        focused.focused = true;
        core.set_environment(Environment {
            window_state: Some(focused),
            ..Environment::default()
        });
        core.mount_root(&Root::new::<VoicePage>(|| ()));
        let items = core.commit().expect("the page mounted").items;
        Self {
            core,
            screens,
            presses,
            items,
            connected,
            reads: 0,
        }
    }

    /// Runs the page and the shell until neither asks for more: the saved row's line.
    fn settle(&mut self, shell: &mut Shell, now: Instant) -> String {
        loop {
            shell.erase_screen();
            self.screens.try_send(shell.screen.clone()).expect("open");
            self.core.run_component_tasks();
            self.items
                .extend(self.core.commit().into_iter().flat_map(|batch| batch.items));
            while let Ok(voice) = self.presses.try_recv() {
                press(shell, voice, now);
            }
            let ticket = shell.owed.iter().find_map(|owed| match owed {
                Owed::Next(Next::Microphone(Work::Observe(ticket))) => Some(*ticket),
                _ => None,
            });
            let Some(ticket) = ticket else { break };
            shell
                .owed
                .retain(|owed| !matches!(owed, Owed::Next(Next::Microphone(_))));
            self.reads += 1;
            shell.microphone_observed(ticket, listed(self.connected));
        }
        let lines = [
            Text::VoiceMicrophoneHelp,
            Text::VoiceMicrophoneSelectedUnavailable,
        ]
        .map(|line| crate::words::catalog().get(line));
        let shown = self.items.iter().rev().find_map(|item| match item {
            MountItem::Text { text, .. } => lines.iter().find(|line| text.text == **line).cloned(),
            _ => None,
        });
        shown.expect("the row has a line").to_string()
    }
}

type Wires = (
    Screen,
    async_channel::Receiver<Screen>,
    async_channel::Sender<VoicePress>,
);

thread_local! {
    static PAGE: Cell<Option<Wires>> = const { Cell::new(None) };
}

struct VoicePage;

impl Component for VoicePage {
    type Props = ();
    type Event = NoEvent;

    fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
        let (first, shown, pressed) = PAGE.take().expect("a page");
        let screen = signal(first);
        nsh_core::element::spawn(async move {
            while let Ok(next) = shown.recv().await {
                screen.set(next);
            }
        });
        settings_view::welcome_voice(
            screen,
            || true,
            move |press| pressed.try_send(press).expect("open"),
        )
    }
}

/// The devices listed, the saved one among them or not.
fn listed(connected: bool) -> Observation {
    let device = |id: &str| MicrophoneDevice {
        id: MicrophoneId::new(id).expect("a valid id"),
        name: id.to_owned(),
    };
    let devices = if connected {
        vec![device("built-in"), device("usb")]
    } else {
        vec![device("built-in")]
    };
    Observation::Available {
        devices: devices.into(),
        access: MicrophoneAccess::Allowed,
    }
}

/// With the Voice page open, a check brings the row's line up to date as the saved microphone
/// starts to open and again when that fails, both ways; the system default reads no list.
/// Mutations: ask at neither moment, or at one; ask whatever the choice.
#[test]
fn a_check_brings_the_saved_microphone_s_line_up_to_date() {
    let line = |connected| {
        crate::words::catalog()
            .get(if connected {
                Text::VoiceMicrophoneHelp
            } else {
                Text::VoiceMicrophoneSelectedUnavailable
            })
            .to_string()
    };
    let choose = |shell: &mut Shell, microphone| {
        let mut settings = saved(microphone);
        let LinkEvent::Settings { view, .. } = &mut settings else {
            unreachable!("the fixture sends settings")
        };
        view.onboarded = false;
        shell.apply(settings);
    };
    for before in [true, false] {
        let now = Instant::now();
        let mut shell = welcome_voice(now);
        choose(&mut shell, Some("usb"));
        let mut row = Row::mount(&mut shell, before);
        assert_eq!(row.settle(&mut shell, now), line(before));

        row.connected = !before;
        assert_eq!(row.settle(&mut shell, now), line(before), "nothing watches");
        shell.check.start = Some(scripted());
        press(&mut shell, VoicePress::CheckMicrophone, now);
        assert_eq!(row.settle(&mut shell, now), line(!before), "as it opens");

        row.connected = before;
        let gesture = shell.check.check.gesture().expect("the check opens");
        shell.native(NativeEvent::Check(CheckEvent::Running(gesture, None)), now);
        assert_eq!(row.settle(&mut shell, now), line(before), "as it fails");
    }

    let now = Instant::now();
    let mut shell = welcome_voice(now);
    choose(&mut shell, None);
    let mut row = Row::mount(&mut shell, true);
    row.settle(&mut shell, now);
    assert_eq!(row.reads, 1, "as the page opens");
    shell.check.start = Some(scripted());
    press(&mut shell, VoicePress::CheckMicrophone, now);
    row.settle(&mut shell, now);
    let gesture = shell.check.check.gesture().expect("the check opens");
    shell.native(NativeEvent::Check(CheckEvent::Running(gesture, None)), now);
    row.settle(&mut shell, now);
    assert_eq!(row.reads, 1, "the system default asks for none");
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
    let mut keys = NativeKeys::default();
    let mut chord = |event: Event, at: Instant| {
        fence
            .reduce(&mut keys, event, at, &Cell::new(false))
            .intents
    };
    let down = |key| Event::Key {
        key,
        edge: Edge::Down,
    };
    chord(down(Key::ChordFirst), now);
    let warm = chord(down(Key::ChordSecond), now);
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
        key: Key::ChordSecond,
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

/// A worker that ends at a deadline: before it runs, as a start that timed out, or once it
/// collects, as the 60-second limit.
fn deadline<const LISTENS: bool>() -> Start {
    Box::new(|reserved, alive| {
        MicOwner::start_reserved_with_for_tests(
            reserved,
            alive,
            move |token, session, running, _| {
                if !LISTENS {
                    return Ok(Finalization::Discarded(MicError::Deadline));
                }
                token.running_for_tests()?;
                let receipt = Running::for_tests(token.gesture(), 8_000);
                running.try_send(receipt).map_err(|_| MicError::Stale)?;
                let by = Instant::now() + Duration::from_secs(5);
                while token.mode(session, Instant::now()) == Ok(Mode::Preparing) {
                    assert!(Instant::now() < by, "the fake worker was never accepted");
                    std::thread::park_timeout(Duration::from_millis(1));
                }
                Ok(Finalization::Discarded(MicError::Deadline))
            },
        )
    })
}

/// A check whose start timed out before it listened says the microphone is unavailable; one the
/// 60-second limit ends after it listened ends quietly. Mutations: no notice for the timed-out
/// start; take every deadline for one that never listened.
#[test]
fn a_start_that_timed_out_says_so_and_the_hold_limit_ends_quietly() {
    let rows: [(bool, Start, Option<Text>); 2] = [
        (
            false,
            deadline::<false>(),
            Some(Text::HoldMicrophoneUnavailable),
        ),
        (true, deadline::<true>(), None),
    ];
    for (listens, start, notice) in rows {
        let now = Instant::now();
        let mut shell = welcome_voice(now);
        shell.check.start = Some(start);
        press(&mut shell, VoicePress::CheckMicrophone, now);
        let gesture = running(&mut shell, now);
        assert_eq!(shell.check_view().listening, listens);
        let mic = shell.owed.drain(..).find_map(|owed| match owed {
            Owed::Next(Next::Check(CheckAsk::Join(joined, mic, _))) if joined == gesture => {
                Some(mic)
            }
            _ => None,
        });
        let mic = mic.expect("its microphone goes to the root");
        assert_eq!(
            joined(&mut shell, gesture, mic, now),
            Finalization::Discarded(MicError::Deadline)
        );
        assert_eq!(
            shell.check_view(),
            CheckView {
                notice,
                ..CheckView::default()
            },
            "listened {listens}"
        );
    }
}

/// The check says it heard once its own `Heard` comes, not another check's. Mutation: `Heard`
/// sets nothing.
#[test]
fn the_check_hears_only_its_own_heard() {
    let now = Instant::now();
    let mut shell = welcome_voice(now);
    let (gesture, _mic) = listening(&mut shell, now);
    let other = GestureId(gesture.0 + 1);
    shell.native(NativeEvent::Check(CheckEvent::Heard(other)), now);
    assert!(!shell.check_view().heard);
    shell.native(NativeEvent::Check(CheckEvent::Heard(gesture)), now);
    assert!(shell.check_view().heard);
}

/// Nothing that carries the check prints its level: the root's ask, the pump's owner and the view.
/// Mutations: the ask's Debug, then the owner's, prints the level.
#[test]
fn no_check_carrier_prints_its_level() {
    let now = Instant::now();
    let mut shell = welcome_voice(now);
    let (gesture, mic) = listening(&mut shell, now);
    let level = shell.check.check.level().clone();
    level.hear_for_tests(&[3_000; 64]);
    let heard = level.read();
    let marker = heard.to_string();
    assert!(marker.len() > 6 && heard > 0.5, "{marker}");
    let ask = Next::Check(CheckAsk::Join(gesture, mic, level));
    let shown = format!("{ask:?} {:?} {:?}", shell.check, shell.check_view());
    assert!(!shown.contains(&marker[..6]), "{shown}");
    assert!(
        !shown.contains(&format!("{:?}", heard.to_le_bytes())),
        "{shown}"
    );
    assert!(!shown.contains(&heard.to_bits().to_string()), "{shown}");
}

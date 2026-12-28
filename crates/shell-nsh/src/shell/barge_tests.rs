//! A hold over queued speech, from the dock's keys to the pump: the keys read the pump's cut
//! view at key-down and send no warm, and the pump stops exactly that run's speech, then lets
//! the hold go on once the pair takes it, or ends it.

use std::time::{Duration, Instant};

use async_channel::Receiver;
use kumochi_protocol::message::{
    ControlToBrain, DataToBrain, DockPosition, GestureId, Incarnation, Phase, RunId, ThreadId,
};
use kumochi_shell_core::escape::Escape;
use kumochi_shell_core::input::{Edge, Event, TalkHeld};
use kumochi_shell_core::link::output::{ActiveRun, PairForTests, TurnBlock};
use kumochi_shell_core::link::{LinkEvent, LinkHandle, LinkState, Session};
use kumochi_shell_core::presence::tray::TrayPick;
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::Stamp;
use kumochi_shell_core::voice::barge::{RECHECK, WAIT};
use kumochi_shell_core::voice::gates::CutView;

use super::super::tests::ready_on;
use crate::platform::keys::Hold;
use crate::platform::keys::tests::{Fake, STAMP, chord, deliver, told};
use crate::platform::shell::capture_tests::connected_on;
use crate::platform::shell::chat::compose::{self, StopFor};
use crate::platform::shell::chat::{self, Host, Visit};
use crate::platform::shell::tests::{active, open, settings_at};
use crate::platform::shell::tray::{Ask, Reply};
use crate::platform::shell::{HoldEnd, HoldKey, NativeEvent, Next, Owed, Pick, Shell};
use crate::platform::tray_menu::picked;

const R7: RunId = RunId(7);
const G1: GestureId = GestureId(1);
const KEYS: Fake = Fake { refuse: false };

/// Pair 1 presenting run 7's speech, whose run already ended, so its tail is the speaker's to
/// stop; the dock's keys on the same link, reading the pump's cut view.
struct Speaking {
    shell: Shell,
    controls: Receiver<ControlToBrain>,
    keys: Hold<Fake>,
    told: Receiver<NativeEvent>,
    /// The data the pair carries, kept so a page or a turn it sends reaches it.
    _data: Receiver<DataToBrain>,
    t0: Instant,
}

impl Speaking {
    fn new() -> Self {
        let t0 = Instant::now();
        let ((link, data), cuts) = (LinkHandle::recording(), CutView::default());
        let connected = connected_on(t0, link.clone(), cuts.clone());
        let (shell, controls) = ready_on(connected, settings_at(1, DockPosition::Center));
        let (route, told) = async_channel::unbounded();
        let speaking = Self {
            shell,
            controls,
            keys: Hold::new(link, route, cuts, || {}),
            told,
            _data: data,
            t0,
        };
        speaking.present(Some(R7));
        speaking.pair(TurnBlock::Speech);
        let lease = Some((1, R7, t0));
        (speaking.shell.link.output()).speech_for_tests(|speech| speech.lease = lease);
        speaking
    }

    /// The same with Kumo's chat open and run 7 still answering, so a hold's cut fences it.
    fn answering() -> (Self, Visit) {
        let mut speaking = Self::new();
        open(&mut speaking.shell);
        active(&mut speaking.shell, 1);
        let visit = Visit::new(Host::Panel(1));
        let enter = NativeEvent::Chat(visit.clone(), chat::Input::Enter);
        speaking.shell.native(enter, speaking.t0);
        speaking.shell.apply(LinkEvent::RunState {
            generation: 1,
            run: R7,
            thread: ThreadId(1),
            phase: Phase::Answering,
            error: None,
            origin: None,
        });
        (speaking.shell.link.output()).speech_for_tests(|speech| {
            let pair = speech.pair.as_mut().expect("speech keeps the hold out");
            pair.active = Some(ActiveRun::Live(R7));
        });
        speaking.shell.chat_settle(speaking.t0);
        speaking.shell.owed.clear();
        (speaking, visit)
    }

    /// The Stop the box was last told to show, if any.
    fn shown(&self) -> Option<StopFor> {
        let composer = self.shell.composer_for_tests();
        composer.expect("the box was told").stop
    }

    /// The run's speech is over, so the pair takes a hold.
    fn quiet(&mut self, at: Instant) {
        self.present(None);
        self.pair(TurnBlock::Open);
        self.tick(at);
    }

    fn present(&self, run: Option<RunId>) {
        let session = self.shell.session.as_ref().expect("connected");
        session.present_for_tests(run);
    }

    /// What keeps a hold out of pair 1 now: its speech, with run 7 still queued, or none, and the
    /// pair takes it.
    fn pair(&self, block: TurnBlock) {
        let pair = PairForTests {
            session: 1,
            block,
            active: matches!(block, TurnBlock::Speech).then_some(ActiveRun::Ended(R7)),
            ready: matches!(block, TurnBlock::Open),
            turns: matches!(block, TurnBlock::Open),
        };
        (self.shell.link.output()).speech_for_tests(|speech| speech.pair = Some(pair));
    }

    /// The talk chord goes down and is recognized at its deadline; the pump hears what the keys
    /// told, there. Returns that deadline and what the keys told of the hold.
    fn hold(&mut self) -> (Instant, Vec<String>) {
        let due = chord(&self.keys, &KEYS, Edge::Down, self.t0).expect("a deadline");
        deliver(&self.keys, &KEYS, Event::Deadline, due);
        (due, self.pump(due))
    }

    /// The keys' events reach the pump at `now`, as their names.
    fn pump(&mut self, now: Instant) -> Vec<String> {
        let mut names = Vec::new();
        for event in told(&self.told) {
            if let NativeEvent::Hold { key, .. } = &event {
                names.push(match key {
                    HoldKey::Warm { .. } => "warm".to_owned(),
                    HoldKey::OverSpeech => "over speech".to_owned(),
                    HoldKey::Recognized {
                        generation, cut, ..
                    } => {
                        let cut = cut.map(|(run, classified, _)| (run, classified));
                        format!("recognized {cut:?} armed {}", generation.is_ok())
                    }
                    HoldKey::End { reason, .. } => {
                        format!("end cancelled {}", *reason != HoldEnd::Released)
                    }
                    HoldKey::Disengaged => "disengaged".to_owned(),
                });
            }
            self.shell.native(event, now);
        }
        names
    }

    fn tick(&mut self, now: Instant) {
        self.shell.native(NativeEvent::Tick, now);
    }

    /// The speaker stops of run 7's tail, each true for a local one.
    fn stops(&self) -> Vec<(RunId, bool)> {
        (self.shell.link.output()).speech_for_tests(|speech| speech.stops.clone())
    }

    fn key_downs(&self) -> Vec<(GestureId, u64)> {
        std::iter::from_fn(|| self.controls.try_recv().ok())
            .filter_map(|sent| match sent {
                ControlToBrain::KeyDown { gesture, t_qpc } => Some((gesture, t_qpc)),
                _ => None,
            })
            .collect()
    }

    fn wakes(&mut self) -> Vec<Instant> {
        (self.shell.owed.drain(..))
            .filter_map(|owed| match owed {
                Owed::Next(Next::Wake(at)) => Some(at),
                _ => None,
            })
            .collect()
    }
}

/// The failing-on-main case: a hold over queued speech took no warm and was refused. Now the
/// keys hold its warm back and tell the run they saw, the pump stops exactly that run's tail
/// once, waits while it speaks, and the hold goes on, its `KeyDown` sent, once the pair takes it.
/// Mutations: warm a cut chord; read no cut at the deadline; stop nothing; skip the resume.
#[test]
fn a_hold_over_queued_speech_stops_that_run_and_goes_on_once_the_pair_takes_it() {
    let mut speaking = Speaking::new();
    let (due, told) = speaking.hold();
    assert_eq!(
        told,
        [
            "over speech",
            "recognized Some((RunId(7), true)) armed true"
        ]
    );
    assert_eq!(speaking.stops(), [(R7, true)]);
    assert_eq!(speaking.key_downs(), []);
    assert_eq!(speaking.wakes(), [due + RECHECK]);
    assert_eq!(speaking.shell.hold.state.status, Some(Text::HoldPreparing));
    speaking.tick(due + RECHECK);
    assert_eq!(speaking.key_downs(), [], "its speech still keeps it out");
    speaking.present(None);
    speaking.pair(TurnBlock::Open);
    speaking.tick(due + RECHECK * 2);
    assert_eq!(speaking.key_downs(), [(G1, STAMP)]);
    assert_eq!(speaking.stops(), [(R7, true)], "stopped once");
    assert_eq!(speaking.shell.hold.state.status, Some(Text::HoldPreparing));
}

/// The talk keys pause a video as they go down, which the root hears as `ChordDown`, over speech too:
/// before the hold is recognized, stops anything or warms a microphone. Mutation: say nothing of a
/// key-down that warms nothing.
#[test]
fn a_press_over_speech_pauses_a_video_at_its_key_down_and_warms_nothing() {
    let mut speaking = Speaking::new();
    speaking.shell.owed.clear();
    chord(&speaking.keys, &KEYS, Edge::Down, speaking.t0);
    speaking.pump(speaking.t0);
    let downs =
        (speaking.shell.owed.iter()).filter(|owed| matches!(owed, Owed::Next(Next::ChordDown)));
    assert_eq!(downs.count(), 1);
    assert_eq!((speaking.key_downs(), speaking.stops()), (vec![], vec![]));
}

/// Esc in Kumochi's own window or another app ends a hold that waits for speech to stop, as it ends
/// one that listens: a video enlarged over the chat stays for the next press, and the hold never
/// goes on, though the speech it cut hasn't stopped yet. Mutations: ask only the owner, which hasn't
/// heard of it, whether a hold takes Esc; let another app's press only stop that speech.
#[test]
fn esc_ends_a_waiting_hold_before_it_closes_an_enlarged_video() {
    use kumochi_shell_core::escape::SpeechEscapeOwner::{Outside, Panel};

    for owner in [Panel, Outside] {
        let mut speaking = Speaking::new();
        speaking.shell.chat.expand(Some(1));
        let (due, _) = speaking.hold();
        let speaks = Some((1, R7, due + RECHECK));
        (speaking.shell.link.output()).speech_for_tests(|speech| speech.lease = speaks);
        speaking.tick(due);
        speaking.shell.key_escape(owner, due);
        assert_eq!(speaking.shell.chat.expanded(), Some(1), "{owner:?}");
        let status = speaking.shell.hold.state.status;
        assert_eq!(status, Some(Text::HoldCancelled), "{owner:?}");
        (speaking.shell.link.output()).speech_for_tests(|speech| speech.lease = None);
        speaking.present(None);
        speaking.pair(TurnBlock::Open);
        speaking.tick(due + RECHECK);
        assert_eq!(speaking.key_downs(), [], "{owner:?}");
        speaking.shell.key_escape(Panel, due + RECHECK);
        assert_eq!(speaking.shell.chat.expanded(), None, "{owner:?}");
    }
}

/// Esc while the hold waits ends that hold alone, and its Esc goes back; nothing more is
/// stopped and it never goes on. Mutation: leave a waiting hold to the owner at its end, for the
/// next wake's read to drop.
#[test]
fn esc_while_waiting_ends_only_the_hold() {
    let mut speaking = Speaking::new();
    let (due, _) = speaking.hold();
    deliver(&speaking.keys, &KEYS, Event::Escape, due);
    assert_eq!(speaking.pump(due), ["end cancelled true"]);
    assert_eq!(
        speaking.shell.hold.state.status,
        Some(Text::HoldCancelled),
        "at its end"
    );
    speaking.present(None);
    speaking.pair(TurnBlock::Open);
    speaking.tick(due + RECHECK);
    assert_eq!(speaking.key_downs(), []);
    assert_eq!(speaking.stops(), [(R7, true)]);
    assert_eq!(speaking.shell.hold.state.status, Some(Text::HoldCancelled));
}

/// Keys up before the quiet: the hold never goes on, so no microphone is asked for. Mutation:
/// drop the hold on `End` without ending its drain.
#[test]
fn letting_go_before_the_quiet_gives_no_microphone() {
    let mut speaking = Speaking::new();
    let (due, _) = speaking.hold();
    chord(&speaking.keys, &KEYS, Edge::Up, due);
    assert_eq!(speaking.pump(due), ["end cancelled false"]);
    assert_eq!(
        speaking.shell.hold.state.status,
        Some(Text::HoldCancelled),
        "at its end"
    );
    speaking.present(None);
    speaking.pair(TurnBlock::Open);
    speaking.tick(due + RECHECK);
    assert_eq!(speaking.key_downs(), []);
    assert!(
        speaking.shell.hold.barge.press().is_none(),
        "its drain ended"
    );
}

/// Speech that never lets the hold in ends it busy at exactly its deadline, not a tick before.
/// Mutation: never wake the pump for the drain's deadline.
#[test]
fn a_hold_kept_out_ends_busy_at_its_deadline() {
    let mut speaking = Speaking::new();
    let (due, _) = speaking.hold();
    let before = due + Duration::from_millis(2_999);
    speaking.tick(before);
    assert_eq!(speaking.shell.hold.state.status, Some(Text::HoldPreparing));
    assert_eq!(speaking.wakes().last(), Some(&(due + WAIT)));
    speaking.tick(due + WAIT);
    assert_eq!(speaking.shell.hold.state.status, Some(Text::TurnBusy));
    assert_eq!(speaking.key_downs(), []);
}

/// A key-down on pair 1 never cuts speech the view publishes for pair 2, though pair 1 would
/// call any run's speech its blocker: the chord is an ordinary hold the pair takes, warmed.
/// Mutation: read the view without the keys' pair.
#[test]
fn the_keys_cut_only_speech_on_their_own_pair() {
    let mut speaking = Speaking::new();
    let other = Session::detached(2, Incarnation(1));
    other.present_for_tests(Some(RunId(8)));
    speaking.present(None);
    let pair = PairForTests {
        session: 1,
        block: TurnBlock::Speech,
        active: None,
        ready: true,
        turns: true,
    };
    (speaking.shell.link.output()).speech_for_tests(|speech| speech.pair = Some(pair));
    speaking
        .shell
        .hold
        .gates
        .present(Some(other.presentation()));
    let (_, told) = speaking.hold();
    assert_eq!(told, ["warm", "recognized None armed true"]);
    assert_eq!(speaking.stops(), []);
}

/// A hold the ordinary hold would be refused, here with hold-to-talk turned off before it was
/// recognized, ends with that notice before anything stops, and its run drains no wait.
/// Mutation: skip the refusal in the wake's read.
#[test]
fn a_refused_cut_hold_stops_nothing() {
    let mut speaking = Speaking::new();
    let mut off = settings_at(1, DockPosition::Center);
    if let LinkEvent::Settings { view, .. } = &mut off {
        view.hold_to_talk = false;
    }
    speaking.shell.apply(off);
    let (due, told) = speaking.hold();
    assert_eq!(
        told,
        [
            "over speech",
            "recognized Some((RunId(7), true)) armed true"
        ]
    );
    assert_eq!(speaking.stops(), []);
    assert_eq!(speaking.key_downs(), []);
    assert_eq!(speaking.shell.hold.gates.draining(1), None);
    assert_eq!(speaking.shell.hold.state.status, Some(Text::HoldDisabled));
    speaking.tick(due + RECHECK);
    assert_eq!(speaking.stops(), []);
}

/// A hold for Kumo while another task works and speaks is refused before that speech stops, so the
/// task goes on aloud. Mutation: leave the working task out of the wake's read.
#[test]
fn a_hold_over_another_task_s_speech_is_refused_before_it_stops() {
    let mut speaking = Speaking::new();
    speaking.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: R7,
        thread: ThreadId(9),
        phase: Phase::Answering,
        error: None,
        origin: None,
    });
    let (due, told) = speaking.hold();
    assert_eq!(
        told,
        [
            "over speech",
            "recognized Some((RunId(7), true)) armed true"
        ]
    );
    assert_eq!(
        speaking.shell.hold.state.status,
        Some(Text::AnotherTaskWorking)
    );
    speaking.tick(due + RECHECK);
    assert_eq!(speaking.stops(), []);
    assert_eq!(speaking.key_downs(), []);
}

/// The wake's read refuses a hold on the Tasks overview, where no box would take it, so the
/// drain stops no speech for a hold custody would then refuse. Mutation: leave the overview out
/// of the wake's read.
#[test]
fn the_wake_s_read_refuses_a_hold_on_the_tasks_overview() {
    use kumochi_shell_core::presence::wanted::{Tab, WindowReport};

    use crate::platform::shell::WindowEvent;
    use crate::platform::shell::chat::{Host, TasksInput, Visit};
    use crate::platform::shell::tests::{active, open};

    let mut speaking = Speaking::new();
    let (shell, now) = (&mut speaking.shell, Instant::now());
    drop(open(shell));
    active(shell, 1);
    shell.window_event(WindowEvent::Open(1, Tab::Tasks), now);
    let generation = shell.popout().expect("the window was asked").generation;
    shell.window_event(WindowEvent::Report(generation, WindowReport::Shown), now);
    let enter = TasksInput::Enter(String::new());
    let visit = Visit::new(Host::Window(generation));
    assert!(
        shell
            .native(NativeEvent::Tasks(visit, enter), now)
            .is_none()
    );
    shell.chat_settle(now);
    assert_eq!(shell.hold_refusal(), Some(Text::HoldFailed));
}

/// A hold whose generation went before the pump heard of it ends silently: nothing stops, no
/// notice shows and its Esc goes back. Mutation: hand a stale hold to the drain, whose read
/// ends it cancelled.
#[test]
fn a_cut_hold_stale_by_the_pump_s_turn_ends_silently() {
    let mut speaking = Speaking::new();
    let due = chord(&speaking.keys, &KEYS, Edge::Down, speaking.t0).expect("a deadline");
    deliver(&speaking.keys, &KEYS, Event::Deadline, due);
    speaking.shell.link.microphone_gate().cancel(G1);
    speaking.shell.owed.clear();
    assert_eq!(
        speaking.pump(due),
        [
            "over speech",
            "recognized Some((RunId(7), true)) armed true"
        ]
    );
    assert_eq!(speaking.stops(), []);
    assert_eq!(speaking.shell.hold.state.status, None);
    assert!(
        speaking.shell.hold.barge.press().is_none(),
        "no drain began"
    );
    let escapes = (speaking.shell.owed.iter())
        .filter(|owed| matches!(owed, Owed::Next(Next::TalkEscape(G1))))
        .count();
    assert_eq!(escapes, 1);
}

/// The pump ends the waiting hold at its `End` itself, not by what the keys revoked or
/// discarded first: an `End` alone, its input still tracked and its generation unstarted, ends
/// it, and the quiet never lets it on. Mutation: leave a waiting hold to the owner at its end.
#[test]
fn a_waiting_hold_s_end_ends_it_whatever_the_keys_did_first() {
    for reason in [HoldEnd::Released, HoldEnd::Cancelled, HoldEnd::LostRelease] {
        let mut speaking = Speaking::new();
        let (due, _) = speaking.hold();
        let end = HoldKey::End {
            gesture: G1,
            reason,
            released_at: due,
            qpc: STAMP,
            pointer: None,
            display: None,
            held: TalkHeld::default(),
            continuous: true,
        };
        let stamp = Stamp {
            target: (None, 0),
            session: 1,
            choice: speaking.shell.link.choice_revision(),
        };
        speaking
            .shell
            .native(NativeEvent::Hold { stamp, key: end }, due);
        assert_eq!(speaking.shell.hold.state.status, Some(Text::HoldCancelled));
        assert_eq!(
            speaking.shell.hold.failed(due),
            (reason == HoldEnd::LostRelease).then_some((due, Text::HoldCancelled))
        );
        speaking.present(None);
        speaking.pair(TurnBlock::Open);
        speaking.tick(due + RECHECK);
        assert_eq!(speaking.key_downs(), []);
    }
}

/// Kumo's own run speaks and works while a hold recognized over that speech waits on
/// its drain. The box's Stop, pressed from the composer the view was told, names that hold: its
/// input goes at the press, and once the pair takes turns, before the press is delivered or
/// after, it sends no `KeyDown` and never listens. Mutation: leave a hold waiting on the drain
/// out of the press.
#[test]
fn a_box_stop_ends_a_hold_waiting_on_the_speech_it_cut() {
    use kumochi_protocol::message::{Phase, ThreadId};

    use crate::platform::shell::chat::{self, Host, Visit, compose};
    use crate::platform::shell::tests::{active, open};

    for opens_first in [false, true] {
        let mut speaking = Speaking::new();
        open(&mut speaking.shell);
        active(&mut speaking.shell, 1);
        let visit = Visit::new(Host::Panel(1));
        let enter = NativeEvent::Chat(visit.clone(), chat::Input::Enter);
        speaking.shell.native(enter, speaking.t0);
        speaking.shell.apply(LinkEvent::RunState {
            generation: 1,
            run: R7,
            thread: ThreadId(1),
            phase: Phase::Answering,
            error: None,
            origin: None,
        });
        let (due, _) = speaking.hold();
        assert_eq!(speaking.shell.hold.state.status, Some(Text::HoldPreparing));
        speaking.shell.chat_settle(due);
        let shown = speaking
            .shell
            .composer_for_tests()
            .expect("the box was told");
        let stop = shown.stop.expect("Kumo's run works, so Stop shows");
        let fence = speaking.shell.link.input_fence();
        let mut posted = None;
        compose::press_stop(stop, Some(&fence), |input| posted = Some(input));
        let posted = posted.expect("a Stop with its visit is posted");
        assert!(
            !speaking.shell.link.input_is(G1),
            "{opens_first}: G1's input goes at the press"
        );

        let open_pair = |speaking: &mut Speaking, at| {
            speaking.present(None);
            speaking.pair(TurnBlock::Open);
            speaking.tick(at);
        };
        if opens_first {
            open_pair(&mut speaking, due + RECHECK);
        }
        speaking
            .shell
            .native(NativeEvent::Compose(visit, posted), due + RECHECK);
        open_pair(&mut speaking, due + RECHECK * 2);
        assert_eq!(speaking.key_downs(), [], "{opens_first}: G1 never goes on");
        assert_eq!(speaking.shell.hold.barge.gesture(), None, "{opens_first}");
        assert!(!speaking.shell.hold.state.owns(G1), "{opens_first}");
        assert_ne!(
            speaking.shell.hold.state.status,
            Some(Text::HoldListening),
            "{opens_first}"
        );
    }
}

/// A hold cuts Kumo off mid-answer: from its recognition until it listens for words, the box is
/// never told to take Stop away, though the run it cut is fenced at once. Mutation: show Stop only
/// while a run works.
#[test]
fn stop_stays_in_the_box_while_a_hold_waits_on_the_answer_it_cut() {
    let (mut speaking, _) = Speaking::answering();
    let (due, _) = speaking.hold();
    speaking.shell.chat_settle(due);
    assert!(!speaking.shell.chat.runs().working(), "the cut fenced it");
    assert_eq!(speaking.key_downs(), [], "the hold waits");
    speaking.quiet(due + RECHECK);
    speaking.shell.chat_settle(due + RECHECK);
    assert_eq!(speaking.key_downs(), [(G1, STAMP)], "the hold goes on");
    assert!(speaking.shown().is_some());
    let gone = (speaking.shell.owed.iter())
        .any(|owed| matches!(owed, Owed::Next(Next::Composer(shown)) if !shown.working));
    assert!(!gone, "Stop left the box");
}

/// A Stop ends the hold that has just cut Kumo's answer, so it sends no `KeyDown`: pressed on the
/// box as it shows the waiting hold, or as it was before, once the pump heard of the hold or while
/// the keys' news of it is still on its way, ahead of the press or behind it, and whether Kumo goes
/// quiet before the press is delivered or after. Mutations: end only the holds the box had shown;
/// end only the hold whose input the pump tracked at the press; mark the holds the press ends only
/// once it is delivered.
#[test]
fn a_stop_ends_the_hold_that_just_cut_the_answer_whatever_the_box_had_shown() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Pressed {
        Shown,
        Heard,
        Ahead,
        Behind,
    }
    let cases = [
        Pressed::Shown,
        Pressed::Heard,
        Pressed::Ahead,
        Pressed::Behind,
    ];
    for (case, quiet_first) in cases
        .into_iter()
        .flat_map(|case| [(case, false), (case, true)])
    {
        let (mut speaking, visit) = Speaking::answering();
        let mut stop = speaking.shown();
        let due = chord(&speaking.keys, &KEYS, Edge::Down, speaking.t0).expect("a deadline");
        deliver(&speaking.keys, &KEYS, Event::Deadline, due);
        if matches!(case, Pressed::Shown | Pressed::Heard) {
            speaking.pump(due);
        }
        if case == Pressed::Shown {
            speaking.shell.chat_settle(due);
            stop = speaking.shown();
        }
        let (fence, mut posted) = (speaking.shell.link.input_fence(), None);
        let stop = stop.expect("the box offers Stop");
        compose::press_stop(stop, Some(&fence), |input| posted = Some(input));
        if quiet_first {
            speaking.present(None);
            speaking.pair(TurnBlock::Open);
        }
        if case == Pressed::Ahead {
            speaking.pump(due);
        }
        if quiet_first {
            speaking.tick(due);
        }
        let posted = NativeEvent::Compose(visit, posted.expect("a Stop is posted"));
        speaking.shell.native(posted, due);
        speaking.pump(due);
        speaking.quiet(due + RECHECK);
        let case = format!("{case:?} quiet first {quiet_first}");
        assert_eq!(speaking.key_downs(), [], "{case}: it never goes on");
        assert_eq!(speaking.shell.hold.barge.gesture(), None, "{case}");
        assert!(!speaking.shell.hold.state.owns(G1), "{case}");
    }
}

/// With plain Esc refused, a Stop shown on the peek or in the tray ends the hold that has just cut
/// Kumo off, whether the pump hears of the hold before the pick or after it. One shown for another
/// connection ends nothing, and the hold goes on. Mutations: drop the pick while a hold takes Esc;
/// end the hold whichever connection the Stop was for.
#[test]
fn a_peek_or_tray_stop_ends_the_hold_that_just_cut_the_speech() {
    for (pair, heard_first) in [(1, true), (1, false), (2, true)] {
        let case = format!("pair {pair} heard first {heard_first}");
        let mut speaking = Speaking::new();
        let speaks = Some((1, R7, speaking.t0 + Duration::from_secs(60)));
        (speaking.shell.link.output()).speech_for_tests(|speech| speech.lease = speaks);
        speaking.tick(speaking.t0);
        speaking.shell.plain_escape.refused = true;
        let shown = speaking.shell.escape_control(speaking.t0);
        assert_eq!(shown, Some((Escape::Stop, 1)), "{case}");

        let due = chord(&speaking.keys, &KEYS, Edge::Down, speaking.t0).expect("a deadline");
        deliver(&speaking.keys, &KEYS, Event::Deadline, due);
        speaking.shell.link.input_fence().stop_holds(pair);
        if heard_first {
            speaking.pump(due);
        }
        let pick = NativeEvent::Picked(Pick::Escape(Escape::Stop, pair));
        speaking.shell.native(pick, due);
        speaking.pump(due);
        (speaking.shell.link.output()).speech_for_tests(|speech| speech.lease = None);
        speaking.quiet(due + RECHECK);
        let goes_on = if pair == 1 { vec![] } else { vec![(G1, STAMP)] };
        assert_eq!(speaking.key_downs(), goes_on, "{case}");
        assert_eq!(speaking.shell.hold.state.owns(G1), pair != 1, "{case}");
    }
}

/// A tray menu left open over a reconnect still shows the old connection's Stop. Choosing it leaves
/// the new connection's speech going, though its own menu offers the same word, which ends it.
/// Mutation: compare only the word.
#[test]
fn an_old_connections_tray_stop_leaves_the_new_ones_speech_going() {
    let mut speaking = Speaking::new();
    let now = speaking.t0;
    speaking.shell.plain_escape.refused = true;
    let menu = |speaking: &mut Speaking, pair| {
        let speaks = Some((pair, R7, now + Duration::from_secs(60)));
        (speaking.shell.link.output()).speech_for_tests(|speech| speech.lease = speaks);
        speaking.tick(now);
        speaking.shell.owed.clear();
        let at = crate::platform::test_tray_anchor([0, 0]);
        speaking.shell.native(NativeEvent::TrayMenu(at), now);
        let asked = (speaking.shell.owed.drain(..)).find_map(|owed| match owed {
            Owed::Next(Next::Tray(Ask::Menu(ticket, _, shows))) => Some((ticket, shows.escape)),
            _ => None,
        });
        let (ticket, escape) = asked.expect("the menu opens");
        assert_eq!(escape, Some((Escape::Stop, pair)));
        NativeEvent::Tray(Reply::MenuClosed(
            ticket,
            picked(TrayPick::Escape, None, escape),
        ))
    };
    let reconnect = |shell: &mut Shell, pair| {
        shell.apply(LinkEvent::State(LinkState::Reconnecting));
        shell.link.set_recorded_generation(pair);
        shell.link.output().begin_quiet(pair);
        let session = Session::detached(pair, Incarnation(pair));
        shell.apply(LinkEvent::Connected(session));
    };
    reconnect(&mut speaking.shell, 2);
    let old = menu(&mut speaking, 2);
    reconnect(&mut speaking.shell, 3);
    let shell = &speaking.shell;
    let speaks = Some((3, R7, now + Duration::from_secs(60)));
    (shell.link.output()).speech_for_tests(|speech| speech.lease = speaks);
    speaking.tick(now);
    let offered = Some((Escape::Stop, 3));
    assert_eq!(speaking.shell.escape_control(now), offered);
    speaking.shell.native(old, now);
    assert_eq!(speaking.stops(), [], "the old Stop leaves it speaking");
    assert_eq!(speaking.shell.escape_control(now), offered);
    let new = menu(&mut speaking, 3);
    speaking.shell.native(new, now);
    assert_eq!(speaking.stops(), [(R7, true)], "its own Stop ends it");
}

/// Chat's Stop, taken as the box would post it while a hold waits on the drain of the speech it
/// cut, drops that hold: once the pair takes turns it sends no `KeyDown`. Mutation: leave the
/// waiting hold out of the press.
#[test]
fn chat_stop_while_a_hold_waits_on_its_drain_never_opens_the_microphone() {
    use crate::platform::shell::chat::{Host, Visit};

    let mut speaking = Speaking::new();
    let (due, _) = speaking.hold();
    assert!(
        speaking.shell.hold.barge.press().is_some(),
        "the hold waits on its drain"
    );
    assert_eq!(speaking.key_downs(), []);
    let stop = speaking.shell.stop_for_tests();
    let compose = NativeEvent::Compose(Visit::new(Host::Panel(1)), stop);
    speaking.shell.native(compose, due);
    speaking.present(None);
    speaking.pair(TurnBlock::Open);
    speaking.tick(due + RECHECK);
    assert_eq!(
        speaking.key_downs(),
        [],
        "after Stop the waiting hold never opens the microphone"
    );
}

/// A hold over an answer Kumo is still reading aloud tells that run's stop: one still being
/// written is fenced, and a fully written one goes on without its voice. Mutation: fence both.
#[test]
fn a_hold_over_a_written_answer_leaves_its_run_going() {
    use kumochi_protocol::message::{DataToShell, Phase, ThreadId};

    for written in [false, true] {
        let mut speaking = Speaking::new();
        speaking.shell.apply(LinkEvent::RunState {
            generation: 1,
            run: R7,
            thread: ThreadId(1),
            phase: Phase::Answering,
            error: None,
            origin: None,
        });
        if written {
            speaking.shell.apply(LinkEvent::Data {
                generation: 1,
                message: DataToShell::ReplyWritten { run: R7 },
                bytes: 2,
            });
        }
        (speaking.shell.link.output()).speech_for_tests(|speech| {
            let pair = speech.pair.as_mut().expect("speech keeps the hold out");
            pair.active = Some(ActiveRun::Live(R7));
        });
        speaking.hold();
        let told: Vec<_> = std::iter::from_fn(|| speaking.controls.try_recv().ok())
            .filter(|sent| {
                matches!(
                    sent,
                    ControlToBrain::Stop { .. } | ControlToBrain::StopSpeech { .. }
                )
            })
            .collect();
        let stop = if written {
            ControlToBrain::StopSpeech { run: R7 }
        } else {
            ControlToBrain::Stop {
                run: R7,
                revealed: Vec::new(),
            }
        };
        assert_eq!(told, [stop], "written={written}");
        assert_eq!(speaking.stops(), [(R7, false)], "written={written}");
        let live = speaking.shell.chat.runs().stoppable();
        assert_eq!(live, written.then_some(R7));
    }
}

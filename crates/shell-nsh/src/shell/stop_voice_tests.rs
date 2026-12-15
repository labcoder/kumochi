//! Chat Stop and the voice hold (OSC-1666): the box's Stop ends exactly the work it was pressed
//! for. Its hold's microphone and input are fenced from the press, before the pump hears it; its
//! own run stops once, with its own drawing and speaker; later work and other holds stay. Each
//! pump case runs with no drawing owner and with one, the two branches Stop takes.

use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use kumochi_protocol::message::{DataToBrain, MicPcm, RunId, SceneFailure, SceneId, ThreadOp};
use kumochi_render::fixture as stage;
use kumochi_shell_core::link::policy::STOP_RETRY;
use kumochi_shell_core::presenter::Completion;
use kumochi_shell_core::presenter::fixture as drawing;
use kumochi_shell_core::speaker::Command;
use kumochi_shell_core::voice::source::forward;

use super::super::super::chat::compose::Composer;
use super::super::super::chat::{self, Host, Visit, compose};
use super::super::super::tests::{active, open, placed};
use super::super::super::{Scenes, Session};
use super::*;
use crate::drawing::Drawings;
use crate::drawing::tests::{staged, system_dark};

const RUN: RunId = RunId(5);
const LATER: RunId = RunId(6);
const HOLD: Option<RunOrigin> = Some(RunOrigin::Hold { gesture: G1 });

#[derive(Clone, Copy, Debug)]
enum Branch {
    Typed,
    Drawn,
}

const BRANCHES: [Branch; 2] = [Branch::Typed, Branch::Drawn];

/// Kumo's chat open on pair 1 with hold-to-talk and talk-back off, its controls and data recorded.
struct VoiceBox {
    shell: Shell,
    visit: Visit,
    controls: async_channel::Receiver<ControlToBrain>,
    data: async_channel::Receiver<DataToBrain>,
}

impl VoiceBox {
    fn open(branch: Branch, now: Instant) -> Self {
        let (mut link, data) = LinkHandle::recording();
        let controls = link.record_controls();
        let (mut shell, _) = placed(link, now);
        shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        let (mut shell, controls) =
            ready_on((shell, controls), settings_at(1, DockPosition::Center));
        if let Branch::Drawn = branch {
            let (painter, _stage) = stage::painter();
            let mut drawings = Drawings::new(staged(), painter, Box::new(|_| {}), system_dark);
            drawings.cursor = || None;
            drawings.primary = || None;
            shell.scenes = Scenes::Drawn(Box::new(drawings));
        }
        open(&mut shell);
        active(&mut shell, 1);
        let visit = Visit::new(Host::Panel(1));
        shell.native(NativeEvent::Chat(visit.clone(), chat::Input::Enter), now);
        shell.chat_settle(now);
        shell.owed.clear();
        let voice = Self {
            shell,
            visit,
            controls,
            data,
        };
        drop(voice.controls());
        voice
    }

    /// Delivers `event` and settles the pump, as its loop does after every event.
    fn deliver(&mut self, event: NativeEvent, now: Instant) {
        self.shell.native(event, now);
        self.shell.chat_settle(now);
    }

    fn controls(&self) -> Vec<ControlToBrain> {
        std::iter::from_fn(|| self.controls.try_recv().ok()).collect()
    }

    /// The box's Stop as its button makes it now, from the composer the pump last told the view
    /// (settled first, as the pump settles after every event); the test delivers it later.
    fn press(&mut self, now: Instant) -> NativeEvent {
        self.shell.chat_settle(now);
        let shown: Composer = (self.shell)
            .composer_for_tests()
            .expect("the view was told a composer");
        assert!(shown.working, "the shown composer offers Stop");
        NativeEvent::Compose(self.visit.clone(), compose::Input::Stop)
    }

    /// A start that counts its attempts and starts nothing.
    fn count_starts(&mut self) -> Arc<AtomicUsize> {
        let starts = Arc::new(AtomicUsize::new(0));
        let attempts = Arc::clone(&starts);
        self.shell.hold.start = Some(Box::new(move |_, _| {
            attempts.fetch_add(1, Ordering::Relaxed);
            Err(MicError::Unavailable)
        }));
        starts
    }
}

fn state(shell: &mut Shell, generation: u64, run: RunId, phase: Phase, origin: Option<RunOrigin>) {
    shell.apply(LinkEvent::RunState {
        generation,
        run,
        thread: ThreadId(1),
        phase,
        error: None,
        origin,
    });
}

fn run_end(shell: &mut Shell, generation: u64, run: RunId) {
    shell.apply(LinkEvent::Data {
        generation,
        message: DataToShell::RunEnd { run },
        bytes: 1,
    });
}

fn admitted_status(shell: &mut Shell, gesture: GestureId, now: Instant) {
    shell.apply(LinkEvent::VoiceHold {
        generation: 1,
        gesture,
        status: HoldStatus::Admitted,
    });
    shell.native(NativeEvent::Tick, now);
}

fn stops(controls: &[ControlToBrain]) -> Vec<&ControlToBrain> {
    let stop = |message: &&ControlToBrain| {
        matches!(
            message,
            ControlToBrain::Stop { .. } | ControlToBrain::StopScenes { .. }
        )
    };
    controls.iter().filter(stop).collect()
}

fn cancellations(controls: &[ControlToBrain]) -> Vec<GestureId> {
    let cancel = |message: &ControlToBrain| match message {
        ControlToBrain::GestureCancel { gesture } => Some(*gesture),
        _ => None,
    };
    controls.iter().filter_map(cancel).collect()
}

fn plain_stop(run: RunId) -> ControlToBrain {
    ControlToBrain::Stop {
        run,
        revealed: Vec::new(),
    }
}

/// G1's hold is released and its device joined, so the brain may name its run.
fn released(voice: &mut VoiceBox, now: Instant) {
    let Join { mut mic, token, .. } = listening(&mut voice.shell, G1, now);
    voice.shell.link.microphone_gate().release(G1);
    let end = HoldKey::End {
        gesture: G1,
        cancelled: false,
        qpc: 3,
        pointer: None,
        held: TalkHeld::default(),
        continuous: true,
    };
    key(&mut voice.shell, end, now);
    assert!(joined(&mut mic).is_ok(), "the fake worker joined");
    let received = MicEvent::Received(token);
    voice.shell.native(NativeEvent::Mic(received), now);
    let receipt = MicEvent::Receipt {
        gesture: G1,
        receipt: Ok(Finalization::Released { packets: 2 }),
        count: 2,
        stopped: None,
    };
    voice.shell.native(NativeEvent::Mic(receipt), now);
    voice.shell.owed.clear();
}

/// G1's key-up after its hold was cancelled: its inhibit retires and the pair accepts its stop.
fn finish_cancelled(voice: &mut VoiceBox, now: Instant) {
    let end = HoldKey::End {
        gesture: G1,
        cancelled: false,
        qpc: 3,
        pointer: None,
        held: TalkHeld::default(),
        continuous: true,
    };
    key(&mut voice.shell, end, now);
    key(&mut voice.shell, HoldKey::Disengaged, now);
    voice.shell.native(NativeEvent::Tick, now);
    assert_eq!(voice.shell.hold.gates.held(G1), None, "G1's inhibit retired");
    let told = voice.controls();
    assert!(
        !told
            .iter()
            .any(|message| matches!(message, ControlToBrain::KeyUp { gesture: G1, .. })),
        "a cancelled hold sends no key-up"
    );
    if voice.shell.link.voice_stop_pending() {
        voice.shell.link.accept_recorded_microphone_stop(1, G1);
    }
}

fn pcm(seq: u32) -> MicPcm {
    MicPcm {
        gesture: G1,
        seq,
        rate: 8_000,
        last: false,
        samples: vec![0; 160],
    }
}

// --- The microphone and input, from the press ---

/// Stop delivered before G1 is admitted retires it: a late admission starts no microphone, one
/// cancel goes, and the next hold listens as usual. Control: custody's retirement already does.
#[test]
fn a_box_stop_before_admission_starts_no_microphone_and_the_next_hold_listens() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        warm(&mut voice.shell, G1, now);
        recognize(&mut voice.shell, G1, None, now);
        assert!(voice.shell.link.input_is(G1));
        let stop = voice.press(now);
        let starts = voice.count_starts();
        drop(voice.controls());

        voice.deliver(stop, now);
        let retired = !voice.shell.hold.state.owns(G1) && !voice.shell.link.input_is(G1);
        admitted_status(&mut voice.shell, G1, now);
        assert!(retired, "{branch:?}: Stop retired G1 before its admission");
        assert_eq!(starts.load(Ordering::Relaxed), 0, "{branch:?}: no late start");
        assert_eq!(cancellations(&voice.controls()), [G1], "{branch:?}");

        let now = now + RECHECK;
        finish_cancelled(&mut voice, now);
        let join = listening(&mut voice.shell, G2, now);
        assert!(voice.shell.link.input_is(G2), "{branch:?}: G2 listens");
        cancel(&mut voice.shell, join, now);
    }
}

/// H1: G1's admission reaches the pump between the press and its delivery: no microphone starts,
/// and Stop then retires G1 with one cancel.
#[test]
fn an_admission_between_the_press_and_its_delivery_starts_no_microphone() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        warm(&mut voice.shell, G1, now);
        recognize(&mut voice.shell, G1, None, now);
        let stop = voice.press(now);
        let starts = voice.count_starts();
        drop(voice.controls());

        admitted_status(&mut voice.shell, G1, now);
        voice.shell.chat_settle(now);
        let early = starts.load(Ordering::Relaxed);
        voice.deliver(stop, now);
        assert_eq!(early, 0, "{branch:?}: no start between the press and its delivery");
        assert_eq!(starts.load(Ordering::Relaxed), 0, "{branch:?}");
        assert!(!voice.shell.hold.state.owns(G1), "{branch:?}");
        assert_eq!(cancellations(&voice.controls()), [G1], "{branch:?}");
    }
}

/// H1: G1's running receipt found the output busy; its retry comes due as Stop is delivered. The
/// pump's own retry inside that delivery opens no collection.
#[test]
fn a_busy_receipt_due_as_stop_is_delivered_opens_no_collection() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        let running = admitted(&mut voice.shell, G1, None, now).recv_blocking();
        voice.shell.owed.clear();
        voice.shell.link.output().refuse(1);
        let running = MicEvent::Running(G1, Some(running.expect("it runs")));
        voice.shell.native(NativeEvent::Mic(running), now);
        assert_eq!(
            voice.shell.hold.state.status,
            Some(Text::HoldPreparing),
            "{branch:?}: G1 waits on the busy output"
        );
        let stop = voice.press(now);
        drop(voice.controls());
        voice.shell.owed.clear();

        voice.deliver(stop, now + RECHECK);
        let collects = (voice.shell.owed.iter()).any(|owed| matches!(owed, Owed::Next(Next::Join(_))));
        assert!(!collects, "{branch:?}: no collection opens at the retry");
        assert_ne!(voice.shell.hold.state.status, Some(Text::HoldListening), "{branch:?}");
        assert!(!voice.shell.hold.state.owns(G1), "{branch:?}");
        assert_eq!(cancellations(&voice.controls()), [G1], "{branch:?}");
    }
}

/// H1: a packet G1 captures after the press, before the pump hears it, never crosses.
#[test]
fn pcm_captured_after_the_press_never_crosses() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        let Join {
            mut mic,
            token,
            route,
            ..
        } = listening(&mut voice.shell, G1, now);
        while voice.data.try_recv().is_ok() {}
        let (packets, received) = async_channel::unbounded();
        let mut forwarding = pin!(forward(received, route));
        let mut cx = Context::from_waker(Waker::noop());
        packets.try_send(pcm(1)).expect("a live packet");
        assert!(forwarding.as_mut().poll(&mut cx).is_pending());
        assert_eq!(voice.data.try_recv(), Ok(DataToBrain::MicPcm(pcm(1))));

        let stop = voice.press(now);
        packets.try_send(pcm(2)).expect("a packet after the press");
        let _ = forwarding.as_mut().poll(&mut cx);
        let crossed = voice.data.try_recv().ok();
        voice.deliver(stop, now);
        drop(packets);
        let forwarded = forwarding.as_mut().poll(&mut cx);
        let receipt = joined(&mut mic).expect("the fake worker joined");
        voice
            .shell
            .native(NativeEvent::Mic(MicEvent::Received(token)), now);
        let receipt = MicEvent::Receipt {
            gesture: G1,
            receipt: Ok(receipt.finalization),
            count: 1,
            stopped: None,
        };
        voice.shell.native(NativeEvent::Mic(receipt), now);
        assert_eq!(crossed, None, "{branch:?}: the press fenced G1's input");
        assert_eq!(forwarded, Poll::Ready(1), "{branch:?}");
        assert_eq!(cancellations(&voice.controls()), [G1], "{branch:?}");
    }
}

/// Stop delivered while G1 collects ends collection; a packet buffered before it stays.
/// Control: custody's retirement already does.
#[test]
fn a_box_stop_while_collecting_drops_buffered_pcm_and_cancels_once() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        let Join {
            mut mic,
            token,
            route,
            session,
        } = listening(&mut voice.shell, G1, now);
        let stop = voice.press(now);
        drop(voice.controls());
        while voice.data.try_recv().is_ok() {}
        let (packets, received) = async_channel::unbounded();
        let mut forwarding = pin!(forward(received, route));
        let mut cx = Context::from_waker(Waker::noop());
        packets.try_send(pcm(1)).expect("a live packet");
        let _ = forwarding.as_mut().poll(&mut cx);
        let _ = voice.data.try_recv();
        packets.try_send(pcm(2)).expect("a packet buffered before delivery");

        voice.deliver(stop, now);
        let revoked = !voice.shell.link.input_is(G1);
        let collecting = token.mode(&session.alive(), now) == Ok(Mode::Collecting);
        drop(packets);
        let _ = forwarding.as_mut().poll(&mut cx);
        let stale = voice.data.try_recv().ok();
        let told = voice.controls();
        let receipt = joined(&mut mic).expect("the fake worker joined");
        voice
            .shell
            .native(NativeEvent::Mic(MicEvent::Received(token)), now);
        let receipt = MicEvent::Receipt {
            gesture: G1,
            receipt: Ok(receipt.finalization),
            count: 1,
            stopped: None,
        };
        voice.shell.native(NativeEvent::Mic(receipt), now);
        let told: Vec<_> = told.into_iter().chain(voice.controls()).collect();

        assert!(revoked && !collecting, "{branch:?}: Stop ends collection");
        assert_eq!(stale, None, "{branch:?}: the buffered packet stays");
        assert!(!voice.shell.hold.state.owns(G1), "{branch:?}: G1 retired");
        assert_eq!(cancellations(&told), [G1], "{branch:?}");
    }
}

// --- What the press names ---

/// A Stop pressed while G1 held, delivered once G1 is gone and G2 holds, leaves G2 alone.
#[test]
fn a_box_stop_pressed_for_one_hold_cannot_cancel_its_successor() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        warm(&mut voice.shell, G1, now);
        recognize(&mut voice.shell, G1, None, now);
        let stale = voice.press(now);
        voice.shell.hold_cancel();
        let now = now + RECHECK;
        finish_cancelled(&mut voice, now);
        warm(&mut voice.shell, G2, now);
        recognize(&mut voice.shell, G2, None, now);
        assert_eq!(voice.shell.hold.state.escape_owner(), Some(G2));
        drop(voice.controls());

        voice.deliver(stale, now);
        assert_eq!(voice.shell.hold.state.escape_owner(), Some(G2), "{branch:?}");
        assert!(voice.shell.link.input_is(G2), "{branch:?}: G2 keeps its input");
        assert_eq!(cancellations(&voice.controls()), [], "{branch:?}");
        voice.shell.hold_cancel();
    }
}

/// H2: typed R5 still answers when the Stop pressed for it is delivered, after a hold G2 began
/// beside it: R5 stops, and G2 keeps its input and its hold.
#[test]
fn a_typed_runs_stop_delivered_beside_a_new_hold_stops_the_run_and_leaves_the_hold() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        state(&mut voice.shell, 1, RUN, Phase::Answering, None);
        let stop = voice.press(now);
        warm(&mut voice.shell, G2, now);
        recognize(&mut voice.shell, G2, None, now);
        assert_eq!(voice.shell.hold.state.escape_owner(), Some(G2), "{branch:?}: G2 holds");
        drop(voice.controls());

        voice.deliver(stop, now);
        let told = voice.controls();
        assert_eq!(stops(&told), [&plain_stop(RUN)], "{branch:?}: R5 stops");
        assert_eq!(cancellations(&told), [], "{branch:?}");
        assert!(voice.shell.link.input_is(G2), "{branch:?}: G2 keeps its input");
        assert_eq!(voice.shell.hold.state.escape_owner(), Some(G2), "{branch:?}");
        voice.shell.hold_cancel();
    }
}

/// H2: a Stop pressed for G1's run, delivered after G1 answered and ended and later work began,
/// stops none of it: a typed R6 on the same Visit and pair, the same on a new pair, and a typed
/// R5 → R6 on the same Visit.
#[test]
fn a_stale_stop_cannot_stop_later_work() {
    #[derive(Clone, Copy, Debug)]
    enum Later {
        HeldThenTyped,
        NewPair,
        TypedThenTyped,
    }
    for branch in BRANCHES {
        for later in [Later::HeldThenTyped, Later::NewPair, Later::TypedThenTyped] {
            let now = Instant::now();
            let mut voice = VoiceBox::open(branch, now);
            let stop = if let Later::TypedThenTyped = later {
                state(&mut voice.shell, 1, RUN, Phase::Answering, None);
                voice.press(now)
            } else {
                released(&mut voice, now);
                state(&mut voice.shell, 1, RUN, Phase::Thinking, HOLD);
                let stop = voice.press(now);
                state(&mut voice.shell, 1, RUN, Phase::Answering, None);
                stop
            };
            state(&mut voice.shell, 1, RUN, Phase::Done, None);
            run_end(&mut voice.shell, 1, RUN);
            let generation = if let Later::NewPair = later {
                voice.shell.apply(LinkEvent::State(LinkState::Reconnecting));
                voice.shell.link.set_recorded_generation(2);
                let pair = Session::detached(2, Incarnation(2));
                voice.shell.apply(LinkEvent::Connected(pair));
                voice.shell.apply(settings_at(2, DockPosition::Center));
                let enter = NativeEvent::Chat(voice.visit.clone(), chat::Input::Enter);
                voice.deliver(enter, now);
                2
            } else {
                1
            };
            state(&mut voice.shell, generation, LATER, Phase::Answering, None);
            assert_eq!(voice.shell.chat.runs().stoppable(), Some(LATER));
            drop(voice.controls());

            voice.deliver(stop, now);
            let told = voice.controls();
            assert_eq!(stops(&told), Vec::<&ControlToBrain>::new(), "{branch:?} {later:?}");
            assert_eq!(
                voice.shell.chat.runs().stoppable(),
                Some(LATER),
                "{branch:?} {later:?}: the later run still moves"
            );
        }
    }
}

/// Stop on a hold whose run is thinking cancels the hold once, stops exactly that run once and
/// offers its speaker one stop, including when the speaker is busy at first (A-M6).
#[test]
fn a_box_stop_on_an_adopted_hold_stops_its_run_and_speaker_once() {
    for branch in BRANCHES {
        for busy in [false, true] {
            let now = Instant::now();
            let mut voice = VoiceBox::open(branch, now);
            released(&mut voice, now);
            state(&mut voice.shell, 1, RUN, Phase::Thinking, HOLD);
            assert_eq!(voice.shell.chat.runs().stoppable(), Some(RUN));
            let stop = voice.press(now);
            let (commands, _tail) = voice.shell.link.output().scripted(1);
            voice.shell.link.set_recorded_generation(1);
            if busy {
                voice.shell.link.output().refuse(1);
            }
            drop(voice.controls());

            voice.deliver(stop, now);
            for tick in 1..=3 {
                voice.deliver(NativeEvent::Tick, now + STOP_RETRY * tick);
            }
            let told = voice.controls();
            assert_eq!(stops(&told), [&plain_stop(RUN)], "{branch:?} busy {busy}");
            assert_eq!(cancellations(&told), [G1], "{branch:?} busy {busy}");
            let commands: Vec<_> = commands.try_iter().collect();
            assert_eq!(commands, [Command::Stop(RUN)], "{branch:?} busy {busy}: one offer");
            assert!(!voice.shell.hold.state.owns(G1), "{branch:?}");
        }
    }
}

/// CAPS-909: a model change already queued G1's cancel; Stop before its reply sends no second
/// one, and the pair stays open. Control: a local-only revoke still owes the cancel.
#[test]
fn a_box_stop_after_a_model_change_sends_no_second_cancel() {
    for model_change in [false, true] {
        let now = Instant::now();
        let mut voice = VoiceBox::open(Branch::Typed, now);
        warm(&mut voice.shell, G1, now);
        recognize(&mut voice.shell, G1, None, now);
        let stop = voice.press(now);
        let starts = voice.count_starts();
        let pair = voice.shell.open_session().expect("the hold's pair");
        drop(voice.controls());
        let change = ControlToBrain::ThreadOp(ThreadOp::SetModel {
            request: 1,
            thread: ThreadId(1),
            choice: None,
        });
        if model_change {
            assert!(voice.shell.link.send_control(&pair, change.clone()));
        } else {
            assert!(voice.shell.link.revoke_input_of(G1));
        }
        let before = voice.controls();

        voice.deliver(stop, now);
        admitted_status(&mut voice.shell, G1, now);
        let told: Vec<_> = before.into_iter().chain(voice.controls()).collect();
        assert_eq!(cancellations(&told), [G1], "model change: {model_change}");
        assert_eq!(starts.load(Ordering::Relaxed), 0, "no late start");
        assert!(pair.open(), "the pair stays open");
    }
}

// --- The drawing ---

/// A presenter on pair 1 with a first step shown for each of `runs`' scenes.
fn drawn(voice: &mut VoiceBox, runs: &[(RunId, SceneId)], late: &[SceneId], now: Instant) -> async_channel::Receiver<Completion> {
    let (mut presenter, _) = drawing::live();
    for scene in runs.iter().map(|(_, scene)| *scene).chain(late.iter().copied()) {
        drop(drawing::begin(&mut presenter, scene, now));
    }
    for (run, scene) in runs {
        let effects = drawing::commit_as(&mut presenter, *run, *scene, 0, drawing::rect("a"), now)
            .expect("a first step");
        let result = drawing::only_job(effects).run(&mut drawing::Shaper);
        drop(presenter.completed(result, now).expect("the first step prepared"));
        assert_eq!(drawing::held(&presenter, *scene), (1, 0));
    }
    let (painter, _stage) = stage::painter();
    let (done, work) = async_channel::unbounded();
    let mut drawings = Drawings::new(
        presenter,
        painter,
        Box::new(move |job| {
            assert!(done.try_send(job(&mut drawing::Shaper)).is_ok());
        }),
        system_dark,
    );
    drawings.cursor = || None;
    drawings.primary = || None;
    voice.shell.scenes = Scenes::Drawn(Box::new(drawings));
    work
}

/// H3: Stop on G1's adopted run cuts only that run's drawing: another run's moving drawing stays.
#[test]
fn a_box_stop_on_an_adopted_run_cuts_only_its_own_drawing() {
    let now = Instant::now();
    let mut voice = VoiceBox::open(Branch::Typed, now);
    released(&mut voice, now);
    state(&mut voice.shell, 1, RUN, Phase::Thinking, HOLD);
    let (owned, other) = (SceneId(20), SceneId(21));
    let _work = drawn(&mut voice, &[(RUN, owned), (LATER, other)], &[], now);
    let stop = voice.press(now);
    drop(voice.controls());

    voice.deliver(stop, now);
    let told = voice.controls();
    assert!(
        matches!(
            stops(&told).as_slice(),
            [ControlToBrain::StopScenes { run: RUN, cuts }]
                if cuts.iter().map(|cut| cut.scene).eq([owned])
        ),
        "only R5 and its own scene: {:?}",
        stops(&told)
    );
    assert_eq!(cancellations(&told), [G1]);
}

/// H3: G1 released and stopped before its run is named: the run named late is stopped with only
/// its own drawing, and its first late scene commit never shows.
#[test]
fn a_late_named_hold_stops_only_its_drawing_and_fences_its_late_commit() {
    let now = Instant::now();
    let mut voice = VoiceBox::open(Branch::Typed, now);
    released(&mut voice, now);
    let (owned, other, late) = (SceneId(20), SceneId(21), SceneId(22));
    let work = drawn(&mut voice, &[(RUN, owned), (LATER, other)], &[late], now);
    let stop = voice.press(now);
    drop(voice.controls());

    voice.deliver(stop, now);
    assert!(stops(&voice.controls()).is_empty(), "no stop before the run is known");
    state(&mut voice.shell, 1, RUN, Phase::Thinking, HOLD);
    voice.shell.chat_settle(now);
    let told = voice.controls();
    assert!(
        matches!(
            stops(&told).as_slice(),
            [ControlToBrain::StopScenes { run: RUN, cuts }]
                if cuts.iter().map(|cut| (cut.scene, &cut.cut)).eq([(owned, &drawing::zero_cut())])
        ),
        "only R5 and its own scene: {:?}",
        stops(&told)
    );

    voice.shell.apply(LinkEvent::SceneData {
        generation: 1,
        frame: kumochi_scene::deferred::Deferred::new(
            drawing::commit_frame(late, 0, drawing::rect("late")),
            0,
        ),
        bytes: drawing::FRAME,
    });
    if let Ok(admitted) = work.try_recv() {
        voice.deliver(NativeEvent::Prepared(Box::new(admitted)), now);
    }
    assert!(work.is_empty(), "the stopped run's step never prepares");
    let told = voice.controls();
    assert!(told.contains(&drawing::failed(late, 0, SceneFailure::Cancelled)));
    assert!(stops(&told).is_empty(), "no second run stop");
}

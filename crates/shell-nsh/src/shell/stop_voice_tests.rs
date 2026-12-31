//! Chat Stop and the voice hold (OSC-1666): the box's Stop ends exactly the work it was pressed
//! for. Its hold's microphone and input are fenced from the press, before the pump hears it; its
//! own run stops once, with its own drawing and speaker; later work and other holds stay. Each
//! pump case runs with no drawing owner and with one, the two branches Stop takes.

use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use kumochi_protocol::message::{
    Content, DataToBrain, MicPcm, RunId, SceneFailure, SceneId, ThreadOp,
};
use kumochi_render::fixture as stage;
use kumochi_shell_core::link::output::ActiveRun;
use kumochi_shell_core::link::policy::{STOP_RETRY, STOP_TRIES, Told};
use kumochi_shell_core::presence::role::{Report, Role};
use kumochi_shell_core::presenter::Completion;
use kumochi_shell_core::presenter::fixture as drawing;
use kumochi_shell_core::runs::RunDisposition;
use kumochi_shell_core::speaker::Command;
use kumochi_shell_core::voice::source::forward;

use super::super::super::chat::compose::Composer;
use super::super::super::chat::{self, Host, Visit, compose};
use super::super::super::tests::{active, open, placed};
use super::super::super::{KeyEffect, Scenes, Session};
use super::*;
use crate::drawing::Drawings;
use crate::drawing::tests::{staged, system_dark};
use crate::platform::shell::chat::attach::Seen;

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
            drawings.cursor = Box::new(|| None);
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
        self.pressed(shown.stop.expect("the shown composer offers Stop"))
    }

    /// The box's Stop as its button makes it now while it still shows `stop`.
    fn pressed(&self, stop: compose::StopFor) -> NativeEvent {
        let mut pressed = None;
        let fence = self.shell.link.input_fence();
        compose::press_stop(stop, Some(&fence), |input| {
            pressed = Some(NativeEvent::Compose(self.visit.clone(), input));
        });
        pressed.expect("a Stop with its visit is posted")
    }

    /// Kumo's box mounted as editor 9 and `words` sent from it: turn 1 goes.
    fn send(&mut self, words: &str, now: Instant) {
        let _source = self.send_as(9, None, words, now);
    }

    /// Kumo's box mounted as editor `editor`: the source a press from it names.
    fn enter(&mut self, editor: u64, now: Instant) -> kumochi_shell_core::custody::Source {
        use kumochi_shell_core::custody::{Answer, EditorId, Entered, SlotKey, Source};

        use super::super::super::chat::boxed::{BoxInput, BoxTold};

        let visit = self.visit.clone();
        let boxed = move |input| NativeEvent::Compose(visit.clone(), compose::Input::Box(input));
        let (editor, pane) = (EditorId(editor), self.shell.chat.box_pane_for_tests());
        let enter = boxed(BoxInput::Enter {
            editor,
            slot: SlotKey::Kumo,
            pane,
        });
        self.deliver(enter, now);
        let write = (self.shell.owed.drain(..))
            .find_map(|owed| match owed {
                Owed::Next(Next::Compose(compose::Told::Box(BoxTold::Entered {
                    entered: Entered::Took { write, .. },
                    ..
                }))) => Some(write),
                _ => None,
            })
            .expect("the box takes Kumo's slot");
        let at = Source {
            editor,
            basis: write.generation,
            edits: 0,
        };
        let answer = Answer::Applied(at);
        let id = write.id;
        self.deliver(boxed(BoxInput::Answered { id, answer }), now);
        at
    }

    /// Kumo's box mounted as editor `editor`, the slot's unsent item restored first when
    /// `restore`, and `words` sent from it: turn 1 goes. Returns the source it pressed from.
    fn send_as(
        &mut self,
        editor: u64,
        restore: Option<&str>,
        words: &str,
        now: Instant,
    ) -> kumochi_shell_core::custody::Source {
        use kumochi_shell_core::custody::{Answer, Source};

        use super::super::super::chat::boxed::{BoxInput, BoxTold};

        let mut at = self.enter(editor, now);
        let visit = self.visit.clone();
        let boxed = move |input| NativeEvent::Compose(visit.clone(), compose::Input::Box(input));
        if let Some(expected) = restore {
            let field = String::new();
            self.deliver(boxed(BoxInput::Restore { source: at, field }), now);
            let write = (self.shell.owed.drain(..))
                .find_map(|owed| match owed {
                    Owed::Next(Next::Compose(compose::Told::Box(BoxTold::Write(write)))) => {
                        Some(write)
                    }
                    _ => None,
                })
                .expect("the unsent item is restored");
            assert_eq!(write.words.as_str(), expected);
            at.basis = write.generation;
            let answer = Answer::Applied(at);
            let id = write.id;
            self.deliver(boxed(BoxInput::Answered { id, answer }), now);
        }
        let source = Source { edits: 1, ..at };
        let words = words.into();
        self.deliver(
            boxed(BoxInput::Press {
                seen: Seen::default(),
                source,
                words,
            }),
            now,
        );
        self.shell.owed.clear();
        let turns = std::iter::from_fn(|| self.data.try_recv().ok())
            .filter(|frame| matches!(frame, DataToBrain::TextSubmit { turn: 1, .. }))
            .count();
        assert_eq!(turns, 1, "turn 1 goes");
        source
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
        reason: HoldEnd::Released,
        released_at: now,
        qpc: 3,
        pointer: None,
        display: None,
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
        reason: HoldEnd::Released,
        released_at: now,
        qpc: 3,
        pointer: None,
        display: None,
        held: TalkHeld::default(),
        continuous: true,
    };
    key(&mut voice.shell, end, now);
    key(&mut voice.shell, HoldKey::Disengaged, now);
    voice.shell.native(NativeEvent::Tick, now);
    assert_eq!(
        voice.shell.hold.gates.held(G1),
        None,
        "G1's inhibit retired"
    );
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

/// Esc and Send wait in the pump's one queue and act in its order: an Esc queued before a message
/// leaves that message alone, and one queued after it stops it. Mutation: the pump takes a waiting
/// Esc after what was queued behind it.
#[test]
fn an_esc_queued_before_a_message_leaves_it_alone() {
    use super::super::super::chat::boxed::BoxInput;
    use super::super::super::pump::{NoStage, run};
    use kumochi_shell_core::custody::Source;
    use kumochi_shell_core::escape::SpeechEscapeOwner;

    for esc_first in [true, false] {
        let now = Instant::now();
        let mut voice = VoiceBox::open(Branch::Typed, now);
        // The panel's own Esc closes the enlarged picture first, so the panel stays to send.
        voice.shell.chat.expand(Some(1));
        let source = Source {
            edits: 1,
            ..voice.enter(9, now)
        };
        let send = NativeEvent::Compose(
            voice.visit.clone(),
            compose::Input::Box(BoxInput::Press {
                seen: Seen::default(),
                source,
                words: "a new message".into(),
            }),
        );
        let esc = NativeEvent::PlainEscape(KeyEffect::Escape(SpeechEscapeOwner::Panel));
        let queued = if esc_first { [esc, send] } else { [send, esc] };
        let VoiceBox {
            shell,
            controls,
            data,
            ..
        } = voice;
        let (links, link_events) = async_channel::unbounded();
        let (natives, native_events) = async_channel::unbounded();
        for event in queued {
            assert!(natives.try_send(event).is_ok());
        }
        let mut running = pin!(run(
            shell,
            link_events,
            native_events,
            None::<NoStage>,
            Report::wired(&[Role::Surfaces, Role::Keys, Role::Pointer, Role::Escape]),
            |_| {},
            |_| {},
        ));
        let mut turn = || {
            for _ in 0..4 {
                let polled = running
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()));
                assert_eq!(polled, Poll::Pending, "the pump keeps running");
            }
        };
        turn();
        assert!(natives.is_empty(), "the pump took both");
        let went = std::iter::from_fn(|| data.try_recv().ok())
            .filter(|frame| matches!(frame, DataToBrain::TextSubmit { turn: 1, .. }));
        assert_eq!(went.count(), 1, "the message went");
        let named = LinkEvent::RunState {
            generation: 1,
            run: RUN,
            thread: ThreadId(1),
            phase: Phase::Thinking,
            error: None,
            origin: Some(RunOrigin::Typed { turn: 1 }),
        };
        assert!(links.try_send(named).is_ok());
        turn();
        let stops = std::iter::from_fn(|| controls.try_recv().ok())
            .filter(|told| matches!(told, ControlToBrain::Stop { run: RUN, .. }));
        assert_eq!(
            stops.count(),
            usize::from(!esc_first),
            "esc first: {esc_first}"
        );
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
        assert_eq!(
            starts.load(Ordering::Relaxed),
            0,
            "{branch:?}: no late start"
        );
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
        assert_eq!(
            early, 0,
            "{branch:?}: no start between the press and its delivery"
        );
        assert_eq!(starts.load(Ordering::Relaxed), 0, "{branch:?}");
        assert!(!voice.shell.hold.state.owns(G1), "{branch:?}");
        assert_eq!(cancellations(&voice.controls()), [G1], "{branch:?}");
    }
}

/// H1: G1's running receipt found the output busy; its retry comes due as Stop is delivered. The
/// pump's own retry inside that delivery joins G1's microphone to end it, never to collect: its
/// input is fenced and nothing listens, and once its receipt is in, G1 is gone with one cancel.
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

        let at = now + RECHECK;
        voice.deliver(stop, at);
        let join = (voice.shell.owed.iter())
            .position(|owed| matches!(owed, Owed::Next(Next::Join(_))))
            .map(|at| voice.shell.owed.remove(at));
        let Some(Owed::Next(Next::Join(join))) = join else {
            panic!("{branch:?}: the retry joins G1's microphone");
        };
        let Join {
            mut mic,
            token,
            session,
            ..
        } = *join;
        assert!(
            !voice.shell.link.input_is(G1),
            "{branch:?}: G1's input is fenced"
        );
        assert_ne!(
            token.mode(&session.alive(), at),
            Ok(Mode::Collecting),
            "{branch:?}: no collection opens at the retry"
        );
        assert_ne!(
            voice.shell.hold.state.status,
            Some(Text::HoldListening),
            "{branch:?}"
        );
        let told = voice.controls();
        let receipt = joined(&mut mic).expect("the fake worker joined");
        voice
            .shell
            .native(NativeEvent::Mic(MicEvent::Received(token)), at);
        let receipt = MicEvent::Receipt {
            gesture: G1,
            receipt: Ok(receipt.finalization),
            count: 0,
            stopped: None,
        };
        voice.shell.native(NativeEvent::Mic(receipt), at);
        let told: Vec<_> = told.into_iter().chain(voice.controls()).collect();
        assert!(!voice.shell.hold.state.owns(G1), "{branch:?}: G1 retired");
        assert_eq!(cancellations(&told), [G1], "{branch:?}");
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
        packets
            .try_send(pcm(2))
            .expect("a packet buffered before delivery");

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
        assert_eq!(
            voice.shell.hold.state.escape_owner(),
            Some(G2),
            "{branch:?}"
        );
        assert!(
            voice.shell.link.input_is(G2),
            "{branch:?}: G2 keeps its input"
        );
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
        assert_eq!(
            voice.shell.hold.state.escape_owner(),
            Some(G2),
            "{branch:?}: G2 holds"
        );
        drop(voice.controls());

        voice.deliver(stop, now);
        let told = voice.controls();
        assert_eq!(stops(&told), [&plain_stop(RUN)], "{branch:?}: R5 stops");
        assert_eq!(cancellations(&told), [], "{branch:?}");
        assert!(
            voice.shell.link.input_is(G2),
            "{branch:?}: G2 keeps its input"
        );
        assert_eq!(
            voice.shell.hold.state.escape_owner(),
            Some(G2),
            "{branch:?}"
        );
        voice.shell.hold_cancel();
    }
}

/// A Stop pressed on a silent answer once G2 was recognized over it, before the box could show G2,
/// ends G2 with the answer, so none of its words are sent. Mutation: end only the holds the box had
/// shown.
#[test]
fn a_stop_ends_a_hold_recognized_before_the_box_could_show_it() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        state(&mut voice.shell, 1, RUN, Phase::Answering, None);
        voice.shell.chat_settle(now);
        let shown = voice.shell.composer_for_tests().and_then(|c| c.stop);
        warm(&mut voice.shell, G2, now);
        recognize(&mut voice.shell, G2, None, now);
        assert!(voice.shell.hold.state.owns(G2), "{branch:?}: G2 holds");
        drop(voice.controls());

        let stop = voice.pressed(shown.expect("the answer offers Stop"));
        assert!(!voice.shell.link.input_is(G2), "{branch:?}: at the press");
        voice.deliver(stop, now);
        let told = voice.controls();
        assert_eq!(stops(&told), [&plain_stop(RUN)], "{branch:?}");
        assert_eq!(cancellations(&told), [G2], "{branch:?}");
        assert!(!voice.shell.hold.state.owns(G2), "{branch:?}");
        let held = voice.shell.chat.custody(|custody| custody.holding());
        assert_eq!(held, None, "{branch:?}");
    }
}

/// Kumo reconnects while the box still shows the old connection's Stop: a press on it ends no hold
/// of the new connection, whether the pump had heard of that hold by the press or hears of it after.
/// Mutation: end holds without asking which connection the Stop was shown for.
#[test]
fn a_stop_still_shown_from_an_old_pair_ends_no_hold_of_the_new_one() {
    for branch in BRANCHES {
        for heard in [false, true] {
            let now = Instant::now();
            let mut voice = VoiceBox::open(branch, now);
            state(&mut voice.shell, 1, RUN, Phase::Answering, None);
            voice.shell.chat_settle(now);
            let shown = voice.shell.composer_for_tests().and_then(|c| c.stop);
            let shown = shown.expect("the answer offers Stop");
            voice.shell.apply(LinkEvent::State(LinkState::Reconnecting));
            voice.shell.link.set_recorded_generation(2);
            voice.shell.link.output().begin_quiet(2);
            let pair = Session::detached(2, Incarnation(2));
            voice.shell.apply(LinkEvent::Connected(pair));
            voice.shell.apply(LinkEvent::Voice {
                generation: 2,
                view: VoiceView {
                    speech_input: PartState::Ready,
                    spoken_replies: PartState::Ready,
                    multilingual: None,
                    gpu: None,
                },
            });
            voice.shell.apply(settings_at(2, DockPosition::Center));

            let keys = Stamp {
                session: 2,
                ..stamp(&voice.shell.link)
            };
            let warm = HoldKey::Warm {
                gesture: G2,
                qpc: 1,
                offer: voice.shell.hold.gates.offer_now(),
            };
            let recognized = HoldKey::Recognized {
                gesture: G2,
                released_at: Arc::default(),
                generation: voice.shell.link.microphone_gate().arm(G2),
                qpc: 2,
                checked: None,
                cut: None,
                pointer: None,
            };
            let early = (!heard).then(|| voice.pressed(shown));
            for key in [warm, recognized] {
                (voice.shell).native(NativeEvent::Hold { stamp: keys, key }, now);
            }
            let stop = early.unwrap_or_else(|| voice.pressed(shown));
            assert!(
                voice.shell.link.input_is(G2),
                "{branch:?} {heard}: at the press"
            );
            voice.deliver(stop, now);
            assert!(voice.shell.link.input_is(G2), "{branch:?} {heard}");
            assert!(voice.shell.hold.state.owns(G2), "{branch:?} {heard}");
        }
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
            assert_eq!(
                stops(&told),
                Vec::<&ControlToBrain>::new(),
                "{branch:?} {later:?}"
            );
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
            assert_eq!(
                commands,
                [Command::Stop(RUN)],
                "{branch:?} busy {busy}: one offer"
            );
            assert!(!voice.shell.hold.state.owns(G1), "{branch:?}");
        }
    }
}

/// A model change already queued G1's cancel; Stop before its reply sends no second
/// one, and the pair stays open. Control: a local-only revoke still owes the cancel. Each change
/// comes before the press, then after it: a press already fenced G1's input, so a later local
/// revoke finds none and a later model change cancels nothing.
#[test]
fn a_box_stop_after_a_model_change_sends_no_second_cancel() {
    for model_change in [false, true] {
        for pressed_first in [false, true] {
            let case = format!("model change {model_change}, pressed first {pressed_first}");
            let now = Instant::now();
            let mut voice = VoiceBox::open(Branch::Typed, now);
            warm(&mut voice.shell, G1, now);
            recognize(&mut voice.shell, G1, None, now);
            let starts = voice.count_starts();
            let pair = voice.shell.open_session().expect("the hold's pair");
            drop(voice.controls());
            let change = ControlToBrain::ThreadOp(ThreadOp::SetModel {
                request: 1,
                thread: ThreadId(1),
                choice: None,
            });
            let pressed = pressed_first.then(|| voice.press(now));
            if model_change {
                assert!(
                    voice.shell.link.send_control(&pair, change.clone()),
                    "{case}"
                );
            } else {
                assert_eq!(
                    voice.shell.link.revoke_input_of(G1),
                    !pressed_first,
                    "{case}"
                );
            }
            let before = voice.controls();
            let owed = if model_change && !pressed_first {
                vec![ControlToBrain::GestureCancel { gesture: G1 }, change]
            } else if model_change {
                vec![change]
            } else {
                vec![]
            };
            assert_eq!(before, owed, "{case}: before the delivery");
            let stop = pressed.unwrap_or_else(|| voice.press(now));

            voice.deliver(stop, now);
            admitted_status(&mut voice.shell, G1, now);
            let told: Vec<_> = before.into_iter().chain(voice.controls()).collect();
            assert_eq!(cancellations(&told), [G1], "{case}");
            assert_eq!(starts.load(Ordering::Relaxed), 0, "{case}: no late start");
            assert!(pair.open(), "{case}: the pair stays open");
        }
    }
}

// --- The drawing ---

/// A presenter on pair 1 with a first step shown for each of `runs`' scenes.
fn drawn(
    voice: &mut VoiceBox,
    runs: &[(RunId, SceneId)],
    late: &[SceneId],
    now: Instant,
) -> async_channel::Receiver<Completion> {
    let (mut presenter, _) = drawing::live();
    for scene in runs
        .iter()
        .map(|(_, scene)| *scene)
        .chain(late.iter().copied())
    {
        drop(drawing::begin(&mut presenter, scene, now));
    }
    for (run, scene) in runs {
        let effects = drawing::commit_as(&mut presenter, *run, *scene, 0, drawing::rect("a"), now)
            .expect("a first step");
        let result = drawing::only_job(effects).run(&mut drawing::Shaper);
        drop(
            presenter
                .completed(result, now)
                .expect("the first step prepared"),
        );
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
    drawings.cursor = Box::new(|| None);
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

/// H2: Stop pressed on G1 released and unnamed, then G1's run named and answering before delivery:
/// that run stops, by its hold. Mutation: drop the hold proof from `Runs::stoppable_for`.
#[test]
fn a_stop_pressed_before_its_hold_s_run_is_named_stops_that_run() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        released(&mut voice, now);
        let stop = voice.press(now);
        state(&mut voice.shell, 1, RUN, Phase::Thinking, HOLD);
        state(&mut voice.shell, 1, RUN, Phase::Answering, None);
        voice.shell.chat_settle(now);
        drop(voice.controls());

        voice.deliver(stop, now);
        assert_eq!(stops(&voice.controls()), [&plain_stop(RUN)], "{branch:?}");
    }
}

/// H1: the press is posted and its Visit is lost before delivery: delivery ends exactly the hold
/// it was pressed for, and stops no run.
#[test]
fn a_stop_whose_visit_is_lost_after_posting_ends_only_its_hold() {
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        state(&mut voice.shell, 1, RUN, Phase::Answering, None);
        warm(&mut voice.shell, G1, now);
        recognize(&mut voice.shell, G1, None, now);
        let stop = voice.press(now);
        let again = NativeEvent::Chat(Visit::new(Host::Panel(1)), chat::Input::Enter);
        voice.deliver(again, now);
        assert!(
            voice.shell.hold.state.owns(G1),
            "{branch:?}: a new Visit keeps G1"
        );
        drop(voice.controls());

        voice.deliver(stop, now);
        let told = voice.controls();
        assert_eq!(
            stops(&told),
            Vec::<&ControlToBrain>::new(),
            "{branch:?}: no run stops"
        );
        assert_eq!(cancellations(&told), [G1], "{branch:?}");
        assert!(!voice.shell.hold.state.owns(G1), "{branch:?}: G1 retired");
        assert_eq!(voice.shell.chat.runs().stoppable(), Some(RUN), "{branch:?}");
    }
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
    assert!(
        stops(&voice.controls()).is_empty(),
        "no stop before the run is known"
    );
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

/// H3: turn 1 cancelled by the box's Stop before it is named, then named late as R5 beside R6's
/// moving scene: one exact stop cuts R5's own scene alone. R5 stays stopped after either ending
/// alone, and its late commit is admitted, cancelled back and credited, never prepared; after
/// both endings the stop retires. R6's next step is admitted and prepared. Both ending orders.
/// Mutation: a cancelled typed turn named late records no owned stop.
#[test]
fn a_cancelled_turn_named_late_stops_only_its_drawing_and_cancels_its_late_commit() {
    for end_first in [false, true] {
        let now = Instant::now();
        let mut voice = VoiceBox::open(Branch::Typed, now);
        voice.send("draw it", now);
        let (owned, other, late) = (SceneId(20), SceneId(21), SceneId(22));
        let work = drawn(&mut voice, &[(RUN, owned), (LATER, other)], &[late], now);
        let stop = voice.press(now);
        drop(voice.controls());

        voice.deliver(stop, now);
        assert!(
            stops(&voice.controls()).is_empty(),
            "{end_first}: no run is known yet"
        );
        state(
            &mut voice.shell,
            1,
            RUN,
            Phase::Thinking,
            Some(RunOrigin::Typed { turn: 1 }),
        );
        voice.shell.chat_settle(now);
        let told = voice.controls();
        assert!(
            matches!(
                stops(&told).as_slice(),
                [ControlToBrain::StopScenes { run: RUN, cuts }]
                    if cuts.iter().map(|cut| (cut.scene, &cut.cut)).eq([(owned, &drawing::zero_cut())])
            ),
            "{end_first}: only R5 and its own scene: {:?}",
            stops(&told)
        );
        drop(voice.controls());

        let pair = voice.shell.session.clone().expect("pair 1");
        let late_commit = |voice: &mut VoiceBox| {
            let granted = pair.granted();
            voice.shell.apply(LinkEvent::SceneData {
                generation: 1,
                frame: kumochi_scene::deferred::Deferred::new(
                    drawing::commit_frame(late, 0, drawing::rect("late")),
                    0,
                ),
                bytes: drawing::FRAME,
            });
            let admitted = work.try_recv().expect("the late commit is admitted");
            voice.deliver(NativeEvent::Prepared(Box::new(admitted)), now);
            assert!(work.is_empty(), "{end_first}: R5's step is never prepared");
            let told = voice.controls();
            let failed: Vec<_> = (told.iter())
                .filter(|sent| matches!(sent, ControlToBrain::StepFailed { .. }))
                .collect();
            assert_eq!(
                failed,
                [&drawing::failed(late, 0, SceneFailure::Cancelled)],
                "{end_first}: {told:?}"
            );
            assert_eq!(
                pair.granted(),
                granted + drawing::FRAME,
                "{end_first}: credited"
            );
        };
        let disposition = |voice: &VoiceBox| voice.shell.chat.runs().owned_disposition(RUN);
        // A commit is legal only before R5's `RunEnd`; the stop holds until both endings are in.
        if end_first {
            late_commit(&mut voice);
            run_end(&mut voice.shell, 1, RUN);
            assert_eq!(
                disposition(&voice),
                RunDisposition::Stopped,
                "after RunEnd alone"
            );
            state(&mut voice.shell, 1, RUN, Phase::Done, None);
        } else {
            state(&mut voice.shell, 1, RUN, Phase::Done, None);
            assert_eq!(
                disposition(&voice),
                RunDisposition::Stopped,
                "after Done alone"
            );
            late_commit(&mut voice);
            run_end(&mut voice.shell, 1, RUN);
        }
        assert_eq!(
            disposition(&voice),
            RunDisposition::Live,
            "{end_first}: retired after both"
        );
        voice.shell.chat_settle(now);
        assert!(
            stops(&voice.controls()).is_empty(),
            "{end_first}: no second stop"
        );

        prepare_next_step(&mut voice, &work, other, now);
    }
}

fn prepare_next_step(
    voice: &mut VoiceBox,
    work: &async_channel::Receiver<Completion>,
    other: SceneId,
    now: Instant,
) {
    let next = DataToShell::SceneStepCommit {
        run: LATER,
        scene: other,
        index: 1,
        step: drawing::rect("next"),
        speech: None,
    };
    voice.shell.apply(LinkEvent::SceneData {
        generation: 1,
        frame: kumochi_scene::deferred::Deferred::new(next, 0),
        bytes: drawing::FRAME,
    });
    assert!(work.is_empty(), "R6 waits for its own registration");
    state(
        &mut voice.shell,
        1,
        LATER,
        Phase::Thinking,
        Some(RunOrigin::Typed { turn: 2 }),
    );
    let admitted = work.try_recv().expect("R6's next step is admitted");
    voice.deliver(NativeEvent::Prepared(Box::new(admitted)), now);
    let prepared = work.try_recv().expect("and then prepared");
    voice.deliver(NativeEvent::Prepared(Box::new(prepared)), now);
    assert!(work.is_empty(), "R6's step needs nothing more");
}

/// A Stop pressed on pair 1 for typed turn 1's R5, delivered on pair 2 after R5 ended, while pair
/// 2's own typed turn 1 answers as R6, stops nothing: R6 still moves. Mutation: drop the stop's
/// pair filter (`session.generation() == stop.pair`).
#[test]
fn a_stop_from_an_old_pair_leaves_the_new_pair_s_turn_of_the_same_number() {
    let typed = Some(RunOrigin::Typed { turn: 1 });
    for branch in BRANCHES {
        let now = Instant::now();
        let mut voice = VoiceBox::open(branch, now);
        let first = voice.send_as(9, None, "first", now);
        state(&mut voice.shell, 1, RUN, Phase::Answering, typed);
        let stop = voice.press(now);
        state(&mut voice.shell, 1, RUN, Phase::Done, None);
        run_end(&mut voice.shell, 1, RUN);
        voice.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        voice.shell.link.set_recorded_generation(2);
        let pair = Session::detached(2, Incarnation(2));
        voice.shell.apply(LinkEvent::Connected(pair));
        voice.shell.apply(settings_at(2, DockPosition::Center));
        let enter = NativeEvent::Chat(voice.visit.clone(), chat::Input::Enter);
        voice.deliver(enter, now);
        let left = chat::boxed::BoxInput::Leave {
            source: first,
            words: Content::default(),
        };
        let left = NativeEvent::Compose(voice.visit.clone(), compose::Input::Box(left));
        voice.deliver(left, now);
        let _second = voice.send_as(10, Some("first"), "second", now);
        state(&mut voice.shell, 2, LATER, Phase::Answering, typed);
        assert_eq!(voice.shell.chat.runs().stoppable(), Some(LATER));
        drop(voice.controls());

        voice.deliver(stop, now);
        let told = voice.controls();
        assert_eq!(stops(&told), Vec::<&ControlToBrain>::new(), "{branch:?}");
        assert_eq!(
            voice.shell.chat.runs().stoppable(),
            Some(LATER),
            "{branch:?}: pair 2's turn still moves"
        );
    }
}

fn speech_pair(voice: &VoiceBox, active: Option<ActiveRun>) {
    use kumochi_shell_core::link::output::{PairForTests, TurnBlock};

    let session = voice.shell.open_session().expect("pair 1");
    session.present_for_tests(active.map(ActiveRun::run));
    voice.shell.link.output().speech_for_tests(|speech| {
        speech.pair = Some(PairForTests {
            session: 1,
            block: if active.is_some() {
                TurnBlock::Speech
            } else {
                TurnBlock::Open
            },
            active,
            ready: active.is_none(),
            turns: active.is_none(),
        });
    });
}

fn overlapping(
    branch: Branch,
    now: Instant,
    active: ActiveRun,
    refusals: u32,
) -> (VoiceBox, std::sync::mpsc::Receiver<Command>) {
    let mut voice = VoiceBox::open(branch, now);
    released(&mut voice, now);
    let session = voice.shell.open_session().expect("pair 1");
    let stopped = ControlToBrain::VoiceHoldStopped { gesture: G1 };
    assert!(voice.shell.link.send_control(&session, stopped));
    voice.shell.link.accept_recorded_microphone_stop(1, G1);
    assert!(!voice.shell.link.voice_stop_pending());
    let released = voice
        .controls()
        .into_iter()
        .filter(|sent| matches!(sent, ControlToBrain::KeyUp { gesture: G1, .. }));
    assert_eq!(released.count(), 1, "G1 was released");
    state(&mut voice.shell, 1, RUN, Phase::Thinking, HOLD);
    assert_eq!(voice.shell.chat.runs().stoppable(), Some(RUN));
    let (commands, _tail) = voice.shell.link.output().scripted(1);
    voice.shell.link.set_recorded_generation(1);
    speech_pair(&voice, Some(active));
    voice
        .shell
        .link
        .output()
        .speech_for_tests(|s| s.lease = Some((1, RUN, now)));
    let generation = voice
        .shell
        .link
        .microphone_gate()
        .arm(G2)
        .expect("G1 joined");
    let recognized = HoldKey::Recognized {
        gesture: G2,
        released_at: Arc::default(),
        generation: Ok(generation),
        qpc: 4,
        checked: None,
        pointer: None,
        cut: Some((RUN, true, None)),
    };
    voice.shell.link.output().refuse(refusals);
    key(&mut voice.shell, recognized, now);
    voice.shell.chat_settle(now);
    let held = voice.shell.chat.custody(|custody| custody.holding());
    assert_eq!(held, Some((G1, 1)), "G1 is still custody's");
    assert_eq!(voice.shell.hold.barge.gesture(), Some(G2), "G2 waits");
    assert!(voice.shell.link.input_is(G2), "G2 owns the input");
    (voice, commands)
}

#[test]
fn a_stop_during_the_barge_speaker_retry_keeps_one_stop() {
    for branch in BRANCHES {
        let now = Instant::now();
        let (mut voice, commands) = overlapping(branch, now, ActiveRun::Live(RUN), 1);
        assert!(!voice.shell.hold.stops.is_empty());
        assert_eq!(
            commands.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        );
        let stop = voice.press(now);
        voice.deliver(stop, now);
        for tick in 1..=3 {
            voice.deliver(NativeEvent::Tick, now + STOP_RETRY * tick);
        }
        assert_eq!(
            commands.try_iter().collect::<Vec<_>>(),
            [Command::Stop(RUN)]
        );
        assert_eq!(
            voice.shell.open_session().map(|pair| pair.generation()),
            Some(1)
        );
    }
}

#[test]
fn a_terminal_barge_owns_the_speaker_even_before_the_pump_hears_the_end() {
    for branch in BRANCHES {
        for visit_lost in [true, false] {
            let now = Instant::now();
            let (mut voice, commands) = overlapping(branch, now, ActiveRun::Ended(RUN), 0);
            assert_eq!(quieted(&voice.shell), [(RUN, true)]);
            let stop = voice.press(now);
            if visit_lost {
                voice.deliver(
                    NativeEvent::Chat(Visit::new(Host::Panel(1)), chat::Input::Enter),
                    now,
                );
            }
            escape::speak(&voice.shell, Some((RUN.0, now)));
            voice.deliver(stop, now);
            voice.deliver(NativeEvent::Tick, now + RECHECK);
            let told = voice.controls();
            assert_eq!(cancellations(&told), [G1]);
            if visit_lost {
                assert_eq!(stops(&told), Vec::<&ControlToBrain>::new());
            } else {
                assert_eq!(stops(&told), [&plain_stop(RUN)]);
            }
            assert_eq!(quieted(&voice.shell), [], "{branch:?}, lost {visit_lost}");
            assert_eq!(
                commands.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Empty)
            );
        }
    }
}

#[test]
fn a_half_closed_typed_reply_cut_by_escape_still_owes_only_the_wire_stop() {
    use kumochi_shell_core::escape::SpeechEscapeOwner;

    for speech_first in [false, true] {
        let now = Instant::now();
        let mut voice = VoiceBox::open(Branch::Typed, now);
        voice.send("speak", now);
        let answer = |voice: &mut VoiceBox| {
            state(
                &mut voice.shell,
                1,
                RUN,
                Phase::Answering,
                Some(RunOrigin::Typed { turn: 1 }),
            );
            state(&mut voice.shell, 1, RUN, Phase::Done, None);
            voice.shell.chat_settle(now);
        };
        let stop = voice.press(now);
        if !speech_first {
            answer(&mut voice);
        }
        let (commands, _tail) = voice.shell.link.output().scripted(1);
        voice.shell.link.set_recorded_generation(1);
        escape::speak(&voice.shell, Some((RUN.0, now + Duration::from_secs(60))));
        voice.deliver(NativeEvent::Tick, now);
        let effect = crate::platform::shell::KeyEffect::Escape(SpeechEscapeOwner::Outside);
        voice.deliver(NativeEvent::Keys { stamp: 1, effect }, now);
        assert_eq!(quieted(&voice.shell), [(RUN, true)]);
        assert_eq!(stops(&voice.controls()), Vec::<&ControlToBrain>::new());
        if speech_first {
            answer(&mut voice);
        }
        voice.deliver(stop, now);
        voice.deliver(NativeEvent::Tick, now + RECHECK);
        assert_eq!(stops(&voice.controls()), [&plain_stop(RUN)]);
        assert_eq!(
            commands.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty),
            "speech first: {speech_first}"
        );
    }
}

fn cut_speech(voice: &mut VoiceBox, run: RunId, now: Instant) {
    use kumochi_shell_core::escape::SpeechEscapeOwner;

    escape::speak(&voice.shell, Some((run.0, now + Duration::from_secs(60))));
    voice.deliver(NativeEvent::Tick, now);
    let effect = crate::platform::shell::KeyEffect::Escape(SpeechEscapeOwner::Outside);
    voice.deliver(NativeEvent::Keys { stamp: 1, effect }, now);
    assert_eq!(quieted(&voice.shell), [(run, true)]);
    assert_eq!(stops(&voice.controls()), Vec::<&ControlToBrain>::new());
}

#[test]
fn an_early_successor_keeps_its_own_speaker_stop() {
    early_successors(Branch::Typed, &[LATER]);
}

#[test]
fn an_early_successor_keeps_its_own_speaker_stop_and_drawing_cut() {
    early_successors(Branch::Drawn, &[LATER]);
}

#[test]
fn a_second_early_successor_neither_evicts_nor_covers_the_first() {
    for branch in BRANCHES {
        early_successors(branch, &[LATER, RunId(7)]);
        early_successors(branch, &[RunId(7)]);
    }
}

#[test]
fn early_speaker_stops_follow_the_pending_turn_limit_and_retire_at_naming() {
    use kumochi_protocol::message::{AudioSession, MAX_PENDING_TURNS};
    use kumochi_shell_core::runs::Refused;

    let now = Instant::now();
    let mut voice = VoiceBox::open(Branch::Typed, now);
    let pair = voice.shell.open_session().expect("pair 1");
    let (commands, _tail) = voice.shell.link.output().scripted(1);
    let submit = |voice: &VoiceBox| {
        voice.shell.chat.runs_mut().submit_with_audio(
            "next",
            AudioSession::QueuedRequired,
            |message| voice.shell.link.send_data(&pair, message),
        )
    };
    let turns = 1..u32::try_from(MAX_PENDING_TURNS).expect("turn limit");
    for turn in turns.clone() {
        assert_eq!(submit(&voice), Ok(()));
        cut_speech(&mut voice, RunId(u64::from(turn)), now);
    }
    assert_eq!(submit(&voice), Err(Refused::Busy));
    let stop = voice.press(now);
    voice.deliver(stop, now);
    for turn in turns {
        let run = RunId(u64::from(turn));
        state(
            &mut voice.shell,
            1,
            run,
            Phase::Thinking,
            Some(RunOrigin::Typed { turn }),
        );
        voice.deliver(NativeEvent::Tick, now);
        assert_eq!(stops(&voice.controls()), [&plain_stop(run)]);
    }
    assert_eq!(
        commands.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    );
    assert_eq!(voice.shell.hold.quieted, []);
}

#[test]
fn a_voice_sample_names_its_own_early_cut_without_a_chat_run_state() {
    use kumochi_protocol::message::VoicePreviewState;
    use kumochi_shell_core::escape::SpeechEscapeOwner;

    for branch in BRANCHES {
        for started_first in [true, false] {
            let now = Instant::now() + Duration::from_secs(60);
            let mut voice = VoiceBox::open(branch, now);
            let pair = voice.shell.open_session().expect("pair 1");
            voice.shell.sample_plays();
            let receipt = |voice: &mut VoiceBox, generation, request, state| {
                voice.shell.apply(LinkEvent::VoicePreview {
                    generation,
                    request,
                    state,
                });
                voice.shell.chat_settle(now);
            };
            let started = VoicePreviewState::Started(RUN);
            if started_first {
                receipt(&mut voice, 1, 0, started);
            }
            let until = now + Duration::from_secs(1);
            escape::speak(&voice.shell, Some((RUN.0, until)));
            voice.deliver(NativeEvent::Tick, now);
            let press = |voice: &mut VoiceBox| {
                assert_eq!(voice.shell.speaking(now), Some((RUN, until)));
                let effect = crate::platform::shell::KeyEffect::Escape(SpeechEscapeOwner::Outside);
                voice.deliver(NativeEvent::Keys { stamp: 1, effect }, now);
            };
            voice.shell.link.output().refuse(1);
            press(&mut voice);
            if !started_first {
                receipt(&mut voice, 1, 0, started);
            }
            receipt(&mut voice, 2, 0, VoicePreviewState::Finished);
            receipt(&mut voice, 1, 1, VoicePreviewState::Unavailable);
            press(&mut voice);
            let front = |shell: &Shell| {
                shell
                    .hold
                    .stops
                    .front()
                    .map(|(s, r, t)| (s.generation(), r, t))
            };
            for tick in 1..u32::from(STOP_TRIES) {
                assert_eq!(front(&voice.shell), Some((1, RUN, Told::SpeakerOnly)));
                voice.shell.link.output().refuse(2);
                voice.shell.drain_stops(now + STOP_RETRY * tick);
            }
            assert_eq!(
                front(&voice.shell),
                None,
                "{branch:?}, started first {started_first}"
            );
            assert!(pair.open());
            assert_eq!(voice.shell.hold.quieted, [(1, RUN)]);
            assert_eq!(quieted(&voice.shell), []);
            assert_eq!(stops(&voice.controls()), Vec::<&ControlToBrain>::new());
            assert_eq!(voice.shell.chat.runs().newest_run(), RunId(0));
            let terminal = if started_first {
                VoicePreviewState::Finished
            } else {
                VoicePreviewState::Unavailable
            };
            receipt(&mut voice, 1, 0, terminal);
            assert_eq!(voice.shell.hold.quieted, []);
            assert_eq!(voice.shell.sample.last_run(), RUN);
        }
    }

    let now = Instant::now();
    let mut voice = VoiceBox::open(Branch::Typed, now);
    voice.shell.sample_plays();
    cut_speech(&mut voice, RUN, now);
    voice.shell.apply(LinkEvent::VoicePreview {
        generation: 1,
        request: 0,
        state: VoicePreviewState::Started(RUN),
    });
    voice.shell.chat_settle(now);
    assert_eq!(voice.shell.hold.quieted, [(1, RUN)]);
    assert_eq!(voice.shell.chat.runs().newest_run(), RunId(0));
    voice.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    voice.shell.chat_settle(now);
    assert_eq!(voice.shell.hold.quieted, []);
    assert_eq!(voice.shell.sample.last_run(), RunId(0));
}

fn early_successors(branch: Branch, cuts: &[RunId]) {
    use kumochi_protocol::message::AudioSession;

    let now = Instant::now();
    let mut voice = VoiceBox::open(branch, now);
    let pair = voice.shell.open_session().expect("pair 1");
    let (commands, _tail) = voice.shell.link.output().scripted(1);
    let named = |voice: &mut VoiceBox, run, turn| {
        state(
            &mut voice.shell,
            1,
            run,
            Phase::Answering,
            Some(RunOrigin::Typed { turn }),
        );
        voice.shell.chat_settle(now);
    };
    voice.send("first", now);
    named(&mut voice, RUN, 1);
    state(&mut voice.shell, 1, RUN, Phase::Done, None);
    let first = voice.press(now);
    cut_speech(&mut voice, RUN, now);
    let third = cuts.contains(&RunId(7));
    for (turn, run) in [(2, LATER)]
        .into_iter()
        .chain(third.then_some((3, RunId(7))))
    {
        speech_pair(&voice, None);
        voice
            .shell
            .chat
            .runs_mut()
            .submit_with_audio("next", AudioSession::QueuedRequired, |message| {
                voice.shell.link.send_data(&pair, message)
            })
            .expect("the quiet pair takes the next typed turn");
        assert!(
            matches!(voice.data.try_recv(), Ok(DataToBrain::TextSubmit { turn: sent, .. }) if sent == turn)
        );
        assert_eq!(voice.shell.chat.runs().stoppable(), Some(RUN));
        if cuts.contains(&run) {
            cut_speech(&mut voice, run, now);
        }
    }

    let scenes = [
        (RUN, SceneId(20)),
        (LATER, SceneId(21)),
        (RunId(7), SceneId(22)),
    ];
    let _work = match branch {
        Branch::Typed => None,
        Branch::Drawn => Some(drawn(
            &mut voice,
            &scenes[..2 + usize::from(third)],
            &[],
            now,
        )),
    };
    let check = |voice: &mut VoiceBox, (target, scene)| {
        voice.deliver(NativeEvent::Tick, now + RECHECK);
        let told = voice.controls();
        match branch {
            Branch::Typed => assert_eq!(stops(&told), [&plain_stop(target)]),
            Branch::Drawn => assert!(
                matches!(
                    stops(&told).as_slice(),
                    [ControlToBrain::StopScenes { run, cuts }]
                        if *run == target && cuts.iter().map(|cut| cut.scene).eq([scene])
                ),
                "{:?}",
                stops(&told)
            ),
        }
        let expected = if target == LATER && !cuts.contains(&LATER) {
            vec![Command::Stop(LATER)]
        } else {
            Vec::new()
        };
        assert_eq!(
            commands.try_iter().collect::<Vec<_>>(),
            expected,
            "{target:?}"
        );
    };
    voice.deliver(first, now);
    check(&mut voice, scenes[0]);
    run_end(&mut voice.shell, 1, RUN);
    named(&mut voice, LATER, 2);
    let next = voice.press(now);
    voice.deliver(next, now);
    check(&mut voice, scenes[1]);
    if third {
        named(&mut voice, RunId(7), 3);
        check(&mut voice, scenes[2]);
    }
    assert!(pair.open());
}

#[test]
fn an_early_cut_does_not_cover_the_same_run_number_on_the_next_pair() {
    let now = Instant::now();
    let mut voice = VoiceBox::open(Branch::Typed, now);
    voice.send("first", now);
    cut_speech(&mut voice, LATER, now);
    voice.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    voice.shell.link.set_recorded_generation(2);
    let (commands, _tail) = voice.shell.link.output().scripted(2);
    voice
        .shell
        .apply(LinkEvent::Connected(Session::detached(2, Incarnation(2))));
    voice.shell.apply(settings_at(2, DockPosition::Center));
    voice.deliver(
        NativeEvent::Chat(voice.visit.clone(), chat::Input::Enter),
        now,
    );
    state(&mut voice.shell, 2, LATER, Phase::Answering, None);
    let stop = voice.press(now);
    voice.deliver(stop, now);
    voice.deliver(NativeEvent::Tick, now + RECHECK);
    assert_eq!(stops(&voice.controls()), [&plain_stop(LATER)]);
    assert_eq!(
        commands.try_iter().collect::<Vec<_>>(),
        [Command::Stop(LATER)]
    );
}

#[test]
fn a_half_closed_run_keeps_its_local_stop() {
    half_closed(Branch::Typed, 0);
}

#[test]
fn a_half_closed_drawing_keeps_its_local_stop() {
    half_closed(Branch::Drawn, 0);
}

#[test]
fn a_half_closed_run_keeps_its_original_busy_budget() {
    for branch in BRANCHES {
        half_closed(branch, 1);
    }
}

fn half_closed(branch: Branch, refusals: u32) {
    let now = Instant::now() + Duration::from_secs(60);
    let (mut voice, commands) = overlapping(branch, now, ActiveRun::Ended(RUN), refusals);
    let pair = voice.shell.open_session().expect("pair 1");
    let (owned, other) = (SceneId(20), SceneId(21));
    let _work = match branch {
        Branch::Typed => None,
        Branch::Drawn => Some(drawn(&mut voice, &[(RUN, owned), (LATER, other)], &[], now)),
    };
    let check = |told: &[ControlToBrain], target: RunId, scene: SceneId, activated| {
        assert_eq!(cancellations(told), []);
        let cut = kumochi_scene::StopCut {
            activated,
            ..drawing::zero_cut()
        };
        match branch {
            Branch::Typed => assert_eq!(stops(told), [&plain_stop(target)]),
            Branch::Drawn => assert!(
                matches!(
                    stops(told).as_slice(),
                    [ControlToBrain::StopScenes { run, cuts }]
                        if *run == target && cuts.iter().map(|c| (c.scene, &c.cut))
                            .eq([(scene, &cut)])
                ),
                "{:?}",
                stops(told)
            ),
        }
    };
    let stop = voice.press(now);
    state(&mut voice.shell, 1, RUN, Phase::Done, None);
    voice.shell.chat_settle(now);
    assert!(!voice.shell.hold.state.owns(G1));
    assert_eq!(voice.shell.chat.runs().stoppable(), Some(RUN));
    if refusals == 0 {
        assert_eq!(quieted(&voice.shell), [(RUN, true)]);
        escape::speak(&voice.shell, Some((RUN.0, now)));
    }
    voice.deliver(stop, now);
    check(&voice.controls(), RUN, owned, 0);
    if refusals == 0 {
        voice.deliver(NativeEvent::Tick, now + RECHECK);
        assert_eq!(quieted(&voice.shell), []);
    } else {
        for tick in 1..u32::from(STOP_TRIES) {
            let front = voice.shell.hold.stops.front();
            assert_eq!(
                front.map(|(s, r, t)| (s.generation(), r, t)),
                Some((1, RUN, Told::SpeakerOnly))
            );
            voice.shell.link.output().refuse(2);
            voice.shell.drain_stops(now + STOP_RETRY * tick);
        }
        voice.shell.link.output().refuse(0);
    }
    assert_eq!(voice.shell.hold.stops.front().map(|(_, r, t)| (r, t)), None);
    assert!(pair.open());
    assert_eq!(
        commands.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    );

    let at = now + Duration::from_secs(1);
    run_end(&mut voice.shell, 1, RUN);
    state(
        &mut voice.shell,
        1,
        LATER,
        Phase::Thinking,
        Some(RunOrigin::Typed { turn: 2 }),
    );
    assert_eq!(voice.shell.chat.runs().stoppable(), Some(LATER));
    let next = voice.press(at);
    voice.deliver(next, at);
    voice.deliver(NativeEvent::Tick, at + RECHECK);
    check(&voice.controls(), LATER, other, 1);
    assert_eq!(
        commands.try_iter().collect::<Vec<_>>(),
        [Command::Stop(LATER)]
    );
}

#[test]
fn a_busy_terminal_barge_spends_only_its_local_retry_budget() {
    let now = Instant::now() + Duration::from_secs(60);
    let (mut voice, commands) = overlapping(Branch::Typed, now, ActiveRun::Ended(RUN), 1);
    let pair = voice.shell.open_session().expect("pair 1");
    let front = |shell: &Shell| {
        shell
            .hold
            .stops
            .front()
            .map(|(pair, run, told)| (pair.generation(), run, told))
    };
    assert_eq!(front(&voice.shell), Some((1, RUN, Told::SpeakerOnly)));
    let stop = voice.press(now);
    voice.deliver(
        NativeEvent::Chat(Visit::new(Host::Panel(1)), chat::Input::Enter),
        now,
    );
    voice.deliver(stop, now);
    let told = voice.controls();
    assert_eq!(cancellations(&told), [G1]);
    assert_eq!(stops(&told), Vec::<&ControlToBrain>::new());
    for tick in 1..u32::from(STOP_TRIES) {
        assert_eq!(front(&voice.shell), Some((1, RUN, Told::SpeakerOnly)));
        voice.shell.link.output().refuse(2);
        voice.shell.drain_stops(now + STOP_RETRY * tick);
    }
    assert!(pair.open());
    assert_eq!(front(&voice.shell), None);
    assert_eq!(
        commands.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    );
}

#[test]
fn a_stop_shown_while_waiting_follows_the_hold_into_custody() {
    for visit_lost in [false, true] {
        let now = Instant::now();
        let (mut voice, commands) = overlapping(Branch::Typed, now, ActiveRun::Live(RUN), 0);
        let shown = voice.shell.composer_for_tests().expect("open chat");
        let stop = shown.stop.expect("G1 is still working");
        speech_pair(&voice, None);
        let at = now + RECHECK;
        voice.deliver(NativeEvent::Tick, at);
        assert_eq!(voice.shell.chat.custody(|c| c.holding()), Some((G2, 1)));
        assert_eq!(cancellations(&voice.controls()), [G1]);
        assert!(voice.shell.link.input_is(G2));
        let fence = voice.shell.link.input_fence();
        let mut posted = None;
        compose::press_stop(stop, Some(&fence), |input| posted = Some(input));
        assert!(!voice.shell.link.input_is(G2));
        if visit_lost {
            voice.deliver(
                NativeEvent::Chat(Visit::new(Host::Panel(1)), chat::Input::Enter),
                at,
            );
        }
        let stop = NativeEvent::Compose(voice.visit.clone(), posted.expect("Stop posted"));
        voice.deliver(stop, at);
        assert_eq!(cancellations(&voice.controls()), [G2]);
        assert_eq!(voice.shell.chat.custody(|c| c.holding()), None);
        assert!(!voice.shell.hold.state.owns(G2));
        assert_eq!(
            commands.try_iter().collect::<Vec<_>>(),
            [Command::Stop(RUN), Command::Pause(2)]
        );
    }
}

#[test]
fn a_stop_names_both_a_released_hold_and_the_hold_waiting_on_its_speech() {
    const G3: GestureId = GestureId(3);
    for branch in BRANCHES {
        for quiet_first in [false, true] {
            for visit_lost in [false, true] {
                let case = format!("{branch:?} quiet first {quiet_first} visit lost {visit_lost}");
                let now = Instant::now();
                let (mut voice, commands) = overlapping(branch, now, ActiveRun::Live(RUN), 0);
                let starts = voice.count_starts();
                let stop = voice.press(now);
                assert!(
                    !voice.shell.link.input_is(G2),
                    "{case}: G2's input goes at the press"
                );
                let NativeEvent::Compose(_, compose::Input::Stop(snapshot)) = &stop else {
                    unreachable!("a Stop");
                };
                assert_eq!(snapshot.hold, Some(G1), "{case}");
                assert!(voice.shell.link.hold_stopped(G2), "{case}");
                let replay =
                    NativeEvent::Compose(voice.visit.clone(), compose::Input::Stop(*snapshot));
                if visit_lost {
                    let again = NativeEvent::Chat(Visit::new(Host::Panel(1)), chat::Input::Enter);
                    voice.deliver(again, now);
                }
                if quiet_first {
                    speech_pair(&voice, None);
                    voice.deliver(NativeEvent::Tick, now + RECHECK);
                }
                voice.deliver(stop, now + RECHECK);
                speech_pair(&voice, None);
                let at = now + RECHECK * 2;
                voice.deliver(NativeEvent::Tick, at);
                let told = voice.controls();
                assert!(
                    !told
                        .iter()
                        .any(|sent| matches!(sent, ControlToBrain::KeyDown { .. })),
                    "{case}: G2 never goes on"
                );
                assert_eq!(starts.load(Ordering::Relaxed), 0, "{case}: no microphone");
                assert_eq!(voice.shell.hold.barge.gesture(), None, "{case}");
                assert!(!voice.shell.hold.state.owns(G2), "{case}");
                assert_eq!(
                    stops(&told),
                    [&plain_stop(RUN)],
                    "{case}: the cut already stopped R5"
                );
                assert_eq!(cancellations(&told), [G1], "{case}");
                assert_eq!(
                    voice.shell.chat.custody(|c| c.holding()),
                    None,
                    "{case}: G1 retired"
                );
                assert_eq!(
                    commands.try_iter().collect::<Vec<_>>(),
                    [Command::Stop(RUN)],
                    "{case}"
                );

                warm(&mut voice.shell, G3, at);
                recognize(&mut voice.shell, G3, None, at);
                assert!(voice.shell.link.input_is(G3), "{case}: G3 starts");
                voice.deliver(replay, at);
                assert!(voice.shell.hold.state.owns(G3), "{case}: G3 holds");
                assert!(voice.shell.link.input_is(G3), "{case}: G3 keeps its input");
                assert!(cancellations(&voice.controls()).is_empty(), "{case}");
                voice.shell.hold_cancel();
            }
        }
    }
}

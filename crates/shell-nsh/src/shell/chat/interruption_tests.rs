//! Where a message's words are after every interruption, as the pump leaves them.

use kumochi_protocol::message::{
    ClearChatOutcome, EraseState, ErrorKey, HoldFailure, HoldStatus, UserError,
};
use kumochi_shell_core::key_paste::KeyPaste;
use kumochi_shell_core::runs::Models;

use super::*;

const WORDS: &str = "the words";
const RUN: RunId = RunId(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Kumo,
    Task,
    New,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Typed,
    Spoken,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Moment {
    Submitted,
    Named,
    Stored,
    Answering,
    Done,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Happens {
    Stop,
    Esc,
    StopThenRefused,
    StopThenFailed,
    StopThenLost,
    Refused,
    HoldRefused,
    Failed(Option<ErrorKey>),
    Interrupted,
    Lost,
    ReplacedThenFailed,
    ReplacedThenLost,
    Cleared,
    ClearUnansweredLost,
    Erased,
    EraseUnansweredLost,
    Deleted,
    LeftThenLost,
    LeftThenFailed,
    HoldChanged,
    ReplacedDone,
    ErasedThenLost,
    DeleteUnansweredLostThenHidden,
    RefusedThenLeft(ErrorKey),
    LateText,
    LateFailed,
}

struct Cell {
    chat: Opened,
    place: Place,
    field: Source,
}

impl Cell {
    fn thread(&self) -> ThreadId {
        match self.place {
            Place::Kumo => ThreadId(1),
            Place::Task => ThreadId(9),
            Place::New => ThreadId(7),
        }
    }
    fn new(place: Place, kind: Kind, moment: Moment) -> Self {
        let mut chat = chat_open();
        match place {
            Place::Kumo => {}
            Place::Task => assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9)))),
            Place::New => assert!(chat.shell.chat.runs_mut().select_thread(None)),
        }
        let (field, _) = chat.mount(1);
        let mut cell = Self { chat, place, field };
        match kind {
            Kind::Typed => {
                cell.field = cell.chat.sent(field, WORDS);
            }
            Kind::Spoken => {
                hold_tests::sent(&mut cell.chat.shell);
                held_words(&mut cell.chat, WORDS);
            }
        }
        let origin = match kind {
            Kind::Typed => RunOrigin::Typed { turn: 1 },
            Kind::Spoken => RunOrigin::Hold {
                gesture: GestureId(1),
            },
        };
        if moment >= Moment::Named {
            cell.state(Phase::Thinking, None, Some(origin));
        }
        if moment >= Moment::Stored && kind == Kind::Spoken {
            held_stored(&mut cell.chat);
        }
        if moment >= Moment::Answering {
            cell.state(Phase::Answering, None, None);
            cell.text("half an");
        }
        if moment >= Moment::Done {
            cell.state(Phase::Done, None, None);
            cell.end();
        }
        drop(cell.chat.box_told());
        cell
    }
    fn state(&mut self, phase: Phase, error: Option<ErrorKey>, origin: Option<RunOrigin>) {
        let _ = self.chat.shell.apply(LinkEvent::RunState {
            generation: 1,
            run: RUN,
            thread: self.thread(),
            phase,
            error: error.map(|key| UserError::new(key, Vec::new(), Vec::new()).expect("bounded")),
            origin,
        });
    }
    fn data(&mut self, message: DataToShell) {
        let _ = self.chat.shell.apply(LinkEvent::Data {
            generation: 1,
            message,
            bytes: 8,
        });
    }
    fn text(&mut self, delta: &str) {
        self.data(DataToShell::AssistantText {
            run: RUN,
            delta: delta.into(),
        });
    }
    fn end(&mut self) {
        self.data(DataToShell::RunEnd { run: RUN });
    }
    fn refused(&mut self) {
        let thread = (self.place != Place::New).then(|| self.thread());
        let _ = self.chat.shell.apply(LinkEvent::TurnRefused {
            generation: 1,
            turn: 1,
            thread,
            reason: None,
        });
    }
    fn lose(&mut self) {
        let _ = self
            .chat
            .shell
            .apply(LinkEvent::State(LinkState::Reconnecting));
    }
    fn stop(&mut self) {
        let s = self.chat.shell.stop_for_tests();
        self.chat.ask(s);
    }
    fn next(&mut self) -> bool {
        let typed = Source {
            edits: self.field.edits + 1,
            ..self.field
        };
        let told = self.chat.boxed(BoxInput::Press {
            seen: Seen::default(),
            source: typed,
            words: "newer".into(),
        });
        if let [BoxTold::Clear { write, .. }] = told.as_slice() {
            self.chat.apply(write);
            true
        } else {
            false
        }
    }
    fn clear(&mut self) -> bool {
        let mut runs = self.chat.shell.chat.runs_mut();
        runs.confirm_clear_main_chat(|_| true).is_ok()
    }
    fn cleared(&mut self) {
        let _ = self.chat.shell.apply(LinkEvent::MainChatCleared {
            generation: 1,
            request: 1,
            thread: ThreadId(1),
            outcome: ClearChatOutcome::CleanupPending {
                last_run: Some(RUN),
            },
        });
    }
    fn erase(&mut self) -> bool {
        let mut runs = self.chat.shell.chat.runs_mut();
        runs.confirm_erase(Models::Keep, &KeyPaste::default(), |_| true)
            .is_ok()
    }
    fn erased(&mut self) {
        let _ = self.chat.shell.apply(LinkEvent::ProfileErase {
            generation: 1,
            request: Some(1),
            state: EraseState::Restarting,
            maintenance: false,
        });
    }
    #[expect(clippy::too_many_lines, reason = "one arm per event")]
    fn event(&mut self, event: Happens, kind: Kind, moment: Moment) -> bool {
        let early = moment < Moment::Stored;
        let live = moment < Moment::Done;
        match event {
            Happens::Stop if live => self.stop(),
            Happens::Esc if live => {
                let _ = self
                    .chat
                    .shell
                    .escape(kumochi_shell_core::escape::Panel::Open, Instant::now());
            }
            Happens::StopThenRefused if moment == Moment::Submitted && kind == Kind::Typed => {
                self.stop();
                self.refused();
            }
            Happens::StopThenFailed if moment == Moment::Named => {
                self.stop();
                self.state(Phase::Interrupted, None, None);
                self.end();
                self.state(Phase::Failed, None, None);
            }
            Happens::StopThenLost if live => {
                self.stop();
                drop(self.chat.step());
                self.lose();
            }
            Happens::Refused if moment == Moment::Submitted && kind == Kind::Typed => {
                self.refused();
            }
            Happens::HoldRefused if moment == Moment::Submitted && kind == Kind::Spoken => {
                let _ = self.chat.shell.apply(LinkEvent::VoiceHold {
                    generation: 1,
                    gesture: GestureId(1),
                    status: HoldStatus::Failed(HoldFailure::Busy),
                });
            }
            Happens::Failed(key) if live && moment >= Moment::Named => {
                self.state(Phase::Failed, key, None);
                self.end();
            }
            Happens::Interrupted if live && moment >= Moment::Named => {
                self.state(Phase::Interrupted, None, None);
                self.end();
            }
            Happens::Lost => self.lose(),
            Happens::ReplacedThenFailed if moment == Moment::Named => {
                if !self.next() {
                    return false;
                }
                self.state(Phase::Interrupted, None, None);
                self.end();
                self.state(Phase::Failed, None, None);
            }
            Happens::ReplacedThenLost if moment == Moment::Named => {
                if !self.next() {
                    return false;
                }
                self.lose();
            }
            Happens::Cleared if self.place == Place::Kumo => {
                if !self.clear() {
                    return false;
                }
                self.cleared();
            }
            Happens::ClearUnansweredLost if self.place == Place::Kumo => {
                if !self.clear() {
                    return false;
                }
                self.lose();
            }
            Happens::Erased => {
                if !self.erase() {
                    return false;
                }
                self.erased();
            }
            Happens::EraseUnansweredLost => {
                if !self.erase() {
                    return false;
                }
                self.lose();
            }
            Happens::Deleted if self.place == Place::Task => {
                if !self.chat.shell.chat.runs_mut().confirm_delete(ThreadId(9)) {
                    return false;
                }
                let _ = self.chat.shell.apply(LinkEvent::ThreadDeleted {
                    generation: 1,
                    thread: ThreadId(9),
                    outcome: Deleted::Hidden,
                    last_run: Some(RUN),
                });
            }
            Happens::LeftThenLost if live => {
                self.leave();
                self.lose();
            }
            Happens::LeftThenFailed if early && moment == Moment::Named => {
                self.leave();
                self.state(Phase::Failed, Some(ErrorKey::LocalMoved), None);
            }
            Happens::HoldChanged if moment == Moment::Submitted && kind == Kind::Spoken => {
                let _ = self.chat.shell.apply(LinkEvent::VoiceHold {
                    generation: 1,
                    gesture: GestureId(1),
                    status: HoldStatus::Failed(HoldFailure::ChoiceChanged),
                });
            }
            Happens::ReplacedDone if moment >= Moment::Named && live => {
                if !self.next() {
                    return false;
                }
                self.state(Phase::Interrupted, None, None);
                self.end();
                let thread = self.thread();
                for phase in [Phase::Thinking, Phase::Answering, Phase::Done] {
                    let _ = self.chat.shell.apply(LinkEvent::RunState {
                        generation: 1,
                        run: RunId(6),
                        thread,
                        phase,
                        error: None,
                        origin: (phase == Phase::Thinking).then_some(RunOrigin::Typed {
                            turn: if kind == Kind::Typed { 2 } else { 1 },
                        }),
                    });
                }
                self.data(DataToShell::RunEnd { run: RunId(6) });
            }
            Happens::ErasedThenLost => {
                if !self.erase() {
                    return false;
                }
                self.erased();
                self.lose();
            }
            Happens::DeleteUnansweredLostThenHidden if self.place == Place::Task => {
                if !self.chat.shell.chat.runs_mut().confirm_delete(ThreadId(9)) {
                    return false;
                }
                self.lose();
                self.reconnect();
                let _ = self.chat.shell.apply(LinkEvent::ThreadDeleted {
                    generation: 2,
                    thread: ThreadId(9),
                    outcome: Deleted::Hidden,
                    last_run: Some(RUN),
                });
            }
            Happens::RefusedThenLeft(key) if moment == Moment::Named && kind == Kind::Typed => {
                self.state(Phase::Failed, Some(key), None);
                self.end();
                let told = self.chat.box_told();
                let [BoxTold::Write(write)] = told.as_slice() else {
                    panic!("home: {told:?}")
                };
                self.field = self.chat.apply(write);
                let _ = self.chat.boxed(BoxInput::Leave {
                    source: self.field,
                    words: WORDS.into(),
                });
                assert!(
                    self.chat
                        .shell
                        .chat
                        .runs_mut()
                        .select_thread(Some(ThreadId(20)))
                );
                drop(self.chat.step());
            }
            Happens::LateText if !live => {
                self.text(" more");
            }
            Happens::LateFailed if !live => {
                self.state(Phase::Failed, None, None);
            }
            _ => return false,
        }
        true
    }
    fn reconnect(&mut self) {
        let _ = self.chat.shell.apply(LinkEvent::Connected(session(2)));
        let _ = self.chat.shell.apply(settings_at(2, DockPosition::Center));
        drop(self.chat.step());
    }
    fn leave(&mut self) {
        let _ = self.chat.boxed(BoxInput::Leave {
            source: self.field,
            words: "".into(),
        });
        assert!(
            self.chat
                .shell
                .chat
                .runs_mut()
                .select_thread(Some(ThreadId(20)))
        );
        drop(self.chat.step());
    }
    /// The words a box on the message's own conversation has or is offered.
    fn boxed_words(&mut self, event: Happens) -> Vec<String> {
        if matches!(
            event,
            Happens::LeftThenLost
                | Happens::LeftThenFailed
                | Happens::RefusedThenLeft(_)
                | Happens::DeleteUnansweredLostThenHidden
        ) {
            if event == Happens::LeftThenLost {
                self.reconnect();
            }
            let thread = match self.place {
                Place::Kumo => Some(ThreadId(1)),
                Place::Task => Some(ThreadId(9)),
                Place::New => None,
            };
            self.chat.shell.chat.runs_mut().select_thread(thread);
            let words = self.chat.mount(3).1;
            return if words.is_empty() {
                Vec::new()
            } else {
                vec![words]
            };
        }
        self.chat
            .box_told()
            .iter()
            .filter_map(|told| match told {
                BoxTold::Write(write) | BoxTold::Fill(write) => {
                    Some(write.words.as_str().to_owned())
                }
                _ => None,
            })
            .collect()
    }
}

/// Whether the brain stored the message, as its own table shows for the same moment.
fn saved(moment: Moment) -> bool {
    moment >= Moment::Stored
}

/// Ended by the user, so nothing may come back.
fn dropped(event: Happens) -> bool {
    use Happens as E;
    matches!(
        event,
        E::Stop
            | E::Esc
            | E::Cleared
            | E::ClearUnansweredLost
            | E::Erased
            | E::EraseUnansweredLost
            | E::ErasedThenLost
            | E::Deleted
            | E::DeleteUnansweredLostThenHidden
    )
}

/// Whether the message belongs back in its box: the brain said it never kept it, or was lost before
/// it said it had, which a hold hears when it is stored and a typed message once it is answered. A
/// typed message the lost brain had stored is then in both places, which beats being in neither.
fn comes_home(event: Happens, kind: Kind, moment: Moment) -> bool {
    use Happens as E;
    let told = moment >= Moment::Answering || kind == Kind::Spoken && saved(moment);
    match event {
        _ if dropped(event) => false,
        E::Lost | E::StopThenLost | E::LeftThenLost | E::ReplacedThenLost => !told,
        _ => !saved(moment),
    }
}

/// What still breaks the rule below. A cell listed here that passes fails the table, so a fix takes
/// its arm out.
fn open(place: Place, event: Happens, kind: Kind, moment: Moment) -> bool {
    use Happens as E;
    let new = place == Place::New;
    match (event, kind) {
        // Ruled 23 December: a Stop never throws the words away.
        (E::StopThenRefused | E::StopThenFailed | E::StopThenLost, _) => {
            comes_home(event, kind, moment)
        }
        // A hold's words go home to the conversation they were spoken in (ruled 23 December); for
        // the rest, the shell isn't told that the brain never kept the message.
        (
            E::LeftThenLost | E::LeftThenFailed | E::Failed(_) | E::HoldRefused | E::HoldChanged,
            Kind::Spoken,
        )
        | (
            E::ReplacedThenFailed
            | E::ReplacedThenLost
            | E::Failed(None | Some(ErrorKey::ModelUnavailable | ErrorKey::ScreenUnavailable)),
            Kind::Typed,
        ) => !saved(moment),
        (E::LeftThenFailed | E::RefusedThenLeft(_), Kind::Typed) => new,
        // The brain is there and kept the message, but its failure brings the words home too.
        (E::Failed(Some(_)), Kind::Typed) => moment == Moment::Stored,
        // OSC-1929: a hold in New has no thread to give its words back to.
        (E::Lost, Kind::Spoken) => new && !saved(moment),
        // OSC-1930: typed words outlive a clear or erase whose answer was lost.
        (E::ClearUnansweredLost | E::EraseUnansweredLost, Kind::Typed) => {
            moment < Moment::Answering
        }
        _ => false,
    }
}

/// A sent message's words are in the chat or back in its box, and only one of them where the shell
/// was told which;
/// what the user cleared never comes back; and nothing goes on saying the answer is being written.
#[test]
#[expect(clippy::too_many_lines, reason = "the table's events read as one list")]
fn every_interruption_leaves_a_message_in_one_place() {
    use Happens as E;
    let (mut wrong, mut cells) = (Vec::new(), 0);
    for place in [Place::Kumo, Place::Task, Place::New] {
        for kind in [Kind::Typed, Kind::Spoken] {
            for moment in [
                Moment::Submitted,
                Moment::Named,
                Moment::Stored,
                Moment::Answering,
                Moment::Done,
            ] {
                let failures: &[Option<ErrorKey>] = if saved(moment) {
                    &[
                        None,
                        Some(ErrorKey::SessionEnded),
                        Some(ErrorKey::LocalUnfinished),
                    ]
                } else {
                    &[
                        None,
                        Some(ErrorKey::LocalOff),
                        Some(ErrorKey::LocalMoved),
                        Some(ErrorKey::ScreenUnavailable),
                        Some(ErrorKey::ModelUnavailable),
                    ]
                };
                let events = [
                    E::Stop,
                    E::Esc,
                    E::StopThenRefused,
                    E::StopThenFailed,
                    E::StopThenLost,
                    E::Refused,
                    E::HoldRefused,
                    E::HoldChanged,
                    E::Interrupted,
                    E::Lost,
                    E::ReplacedThenFailed,
                    E::ReplacedThenLost,
                    E::ReplacedDone,
                    E::Cleared,
                    E::ClearUnansweredLost,
                    E::Erased,
                    E::ErasedThenLost,
                    E::EraseUnansweredLost,
                    E::Deleted,
                    E::DeleteUnansweredLostThenHidden,
                    E::LeftThenLost,
                    E::LeftThenFailed,
                    E::RefusedThenLeft(ErrorKey::LocalMoved),
                    E::RefusedThenLeft(ErrorKey::LocalModelGone),
                    E::LateText,
                    E::LateFailed,
                ];
                for event in events
                    .into_iter()
                    .chain(failures.iter().map(|key| E::Failed(*key)))
                {
                    // Only a stop, a newer turn or a delete interrupts a run whose shell is there, and each is its own event.
                    if event == E::Interrupted && !saved(moment)
                        || event == E::ReplacedDone && !saved(moment)
                    {
                        continue;
                    }
                    let mut cell = Cell::new(place, kind, moment);
                    if !cell.event(event, kind, moment) {
                        continue;
                    }
                    cells += 1;
                    let found = cell.boxed_words(event);
                    let words = found.iter().filter(|words| *words == WORDS).count();
                    let home = usize::from(comes_home(event, kind, moment));
                    let what = match (words, home) {
                        (0, 1) => Some("LOST"),
                        (1, 0) if dropped(event) => Some("CAME BACK"),
                        (1, 0) => Some("IN BOTH"),
                        (words, home) if words == home => None,
                        _ => Some("TWICE"),
                    };
                    let covered = matches!(event, E::Erased | E::ReplacedThenFailed);
                    let known = open(place, event, kind, moment);
                    if known && what.is_none() {
                        wrong.push(format!(
                            "FIXED, so remove its arm in `open`: {place:?} {kind:?} | {moment:?} | {event:?}"
                        ));
                    }
                    if let Some(what) = what.filter(|_| !known) {
                        wrong.push(format!(
                            "{what}: {place:?} {kind:?} | {moment:?} | {event:?}"
                        ));
                    }
                    if !covered && cell.chat.shell.chat.writing() {
                        wrong.push(format!(
                            "STILL WRITING: {place:?} {kind:?} | {moment:?} | {event:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {cells} cells\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

//! Where a message's words are after every interruption, as the pump leaves them.

use kumochi_protocol::message::{ErrorKey, HoldFailure, HoldStatus, UserError};
use kumochi_shell_core::escape::Panel;
use kumochi_shell_core::key_paste::KeyPaste;
use kumochi_shell_core::runs::Models;

use super::*;

const WORDS: &str = "the words";
const RUN: RunId = RunId(5);
const KUMO: Option<ThreadId> = Some(ThreadId(1));
const TASK: Option<ThreadId> = Some(ThreadId(9));
/// What a new task's thread is named.
const NAMED: ThreadId = ThreadId(7);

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

/// `Failed` is a run the brain failed, once it said it never kept an unstored message; `Lost` is the
/// brain gone before it said anything more. `Next` is a newer message; `Left` is another chat opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Happens {
    Stop,
    Esc,
    StopFailed,
    StopLost,
    Refused,
    Failed,
    Lost,
    NextFailed,
    NextLost,
    LeftFailed,
    LeftLost,
    ClearLost,
    EraseLost,
    Deleted,
}

struct Cell {
    chat: Opened,
    thread: Option<ThreadId>,
    kind: Kind,
    moment: Moment,
    field: Source,
    words: String,
    lost: bool,
}

impl Cell {
    fn new(thread: Option<ThreadId>, kind: Kind, moment: Moment) -> Self {
        let mut chat = chat_open();
        chat.shell.chat.runs_mut().select_thread(thread);
        let (mut field, _) = chat.mount(1);
        let origin = match kind {
            Kind::Typed => {
                field = chat.sent(field, WORDS);
                RunOrigin::Typed { turn: 1 }
            }
            Kind::Spoken => {
                hold_tests::sent(&mut chat.shell);
                held_words(&mut chat, WORDS);
                RunOrigin::Hold {
                    gesture: GestureId(1),
                }
            }
        };
        let mut cell = Self {
            chat,
            thread,
            kind,
            moment,
            field,
            words: String::new(),
            lost: false,
        };
        if moment >= Moment::Named {
            cell.state(Phase::Thinking, None, Some(origin));
        }
        if moment >= Moment::Stored {
            match kind {
                Kind::Typed => cell.kept(),
                Kind::Spoken => held_stored(&mut cell.chat),
            }
        }
        if moment >= Moment::Answering {
            cell.state(Phase::Answering, None, None);
            cell.data(DataToShell::AssistantText {
                run: RUN,
                delta: "half an".into(),
            });
        }
        if moment >= Moment::Done {
            cell.end(Phase::Done, None);
        }
        drop(cell.chat.box_told());
        cell
    }

    fn tell(&mut self, event: LinkEvent) {
        let _ = self.chat.shell.apply(event);
    }

    fn data(&mut self, message: DataToShell) {
        self.tell(LinkEvent::Data {
            generation: 1,
            message,
            bytes: 8,
        });
    }

    fn state(&mut self, phase: Phase, error: Option<ErrorKey>, origin: Option<RunOrigin>) {
        self.tell(LinkEvent::RunState {
            generation: 1,
            run: RUN,
            thread: self.thread.unwrap_or(NAMED),
            phase,
            error: error.map(|key| UserError::new(key, Vec::new(), Vec::new()).expect("bounded")),
            origin,
        });
    }

    fn end(&mut self, phase: Phase, error: Option<ErrorKey>) {
        self.state(phase, error, None);
        self.data(DataToShell::RunEnd { run: RUN });
    }

    /// The brain says whether it kept the message.
    fn kept(&mut self) {
        self.tell(LinkEvent::TurnKept {
            generation: 1,
            run: RUN,
            kept: self.moment >= Moment::Stored,
        });
    }

    fn fail(&mut self, error: Option<ErrorKey>) {
        if self.moment < Moment::Stored {
            self.kept();
        }
        self.end(Phase::Failed, error);
    }

    fn lose(&mut self) {
        drop(self.chat.step());
        self.tell(LinkEvent::State(LinkState::Reconnecting));
        self.lost = true;
    }

    fn stop(&mut self) {
        let stop = self.chat.shell.stop_for_tests();
        self.chat.ask(stop);
    }

    fn next(&mut self) {
        self.field = self.chat.sent(self.field, "newer");
    }

    fn select(&mut self, thread: Option<ThreadId>) {
        self.chat.shell.chat.runs_mut().select_thread(thread);
    }

    /// The box takes the words it was told to.
    fn take(&mut self, told: &[BoxTold]) {
        for told in told {
            if let BoxTold::Write(write) | BoxTold::Fill(write) = told {
                self.field = self.chat.apply(write);
                write.words.as_str().clone_into(&mut self.words);
            }
        }
    }

    /// The box goes with its words as another chat is opened.
    fn leave(&mut self) {
        let _ = self.chat.boxed(BoxInput::Leave {
            source: self.field,
            words: self.words.as_str().into(),
        });
        self.select(Some(ThreadId(20)));
        drop(self.chat.step());
    }

    /// Whether the event can happen at the cell's moment.
    fn event(&mut self, event: Happens) -> bool {
        use Happens as E;
        let sent = self.moment == Moment::Submitted;
        let named = self.moment == Moment::Named;
        let live = self.moment < Moment::Done;
        match event {
            E::Stop if live => self.stop(),
            E::Esc if live => {
                let _ = self.chat.shell.escape(Panel::Open, Instant::now());
            }
            E::StopFailed if named => {
                self.stop();
                self.end(Phase::Interrupted, None);
                self.fail(None);
            }
            E::StopLost if live => {
                self.stop();
                self.lose();
            }
            E::Refused if sent => self.tell(match self.kind {
                Kind::Typed => LinkEvent::TurnRefused {
                    generation: 1,
                    turn: 1,
                    thread: self.thread,
                    reason: None,
                },
                Kind::Spoken => LinkEvent::VoiceHold {
                    generation: 1,
                    gesture: GestureId(1),
                    status: HoldStatus::Failed(HoldFailure::Busy),
                },
            }),
            E::Failed if live && !sent => self.fail(Some(if named {
                ErrorKey::ScreenUnavailable
            } else {
                ErrorKey::SessionEnded
            })),
            E::Lost => self.lose(),
            E::NextFailed if named && self.kind == Kind::Typed => {
                // The newer message keeps a new task's thread, so the older one is its own there.
                self.next();
                self.thread = self.thread.or(Some(NAMED));
                self.end(Phase::Interrupted, None);
                self.fail(None);
            }
            E::NextLost if named && self.kind == Kind::Typed => {
                self.next();
                self.lose();
            }
            E::LeftFailed if named => {
                self.leave();
                self.fail(Some(ErrorKey::LocalMoved));
            }
            E::LeftLost if live => {
                self.leave();
                self.lose();
            }
            E::ClearLost if self.thread == KUMO => {
                let mut runs = self.chat.shell.chat.runs_mut();
                assert!(runs.confirm_clear_main_chat(|_| true).is_ok());
                drop(runs);
                self.lose();
            }
            E::EraseLost => {
                let mut runs = self.chat.shell.chat.runs_mut();
                let asked = runs.confirm_erase(Models::Keep, &KeyPaste::default(), |_| true);
                assert!(asked.is_ok());
                drop(runs);
                self.lose();
            }
            E::Deleted if self.thread == TASK => {
                let mut runs = self.chat.shell.chat.runs_mut();
                assert!(runs.confirm_delete(ThreadId(9)));
                drop(runs);
                self.tell(LinkEvent::ThreadDeleted {
                    generation: 1,
                    thread: ThreadId(9),
                    outcome: Deleted::Hidden,
                    last_run: Some(RUN),
                });
            }
            _ => return false,
        }
        true
    }

    /// The words in the message's own box, or waiting to be put there, once its chat is opened
    /// again.
    fn boxed(mut self) -> String {
        self.leave();
        if self.lost {
            self.tell(LinkEvent::Connected(session(2)));
            self.tell(settings_at(2, DockPosition::Center));
            drop(self.chat.step());
        }
        self.select(self.thread);
        // An erase can leave no box to open; the last one's words are what is left.
        if self.chat.projected().is_some() {
            (self.field, self.words) = self.chat.mount(3);
            let told = self.chat.boxed(BoxInput::Restore {
                source: self.field,
                field: self.words.as_str().into(),
            });
            self.take(&told);
        }
        self.words
    }
}

/// A message the brain never kept is back in its own box once; a kept one is in the chat alone;
/// what the user stopped, cleared or deleted waits or is gone; and nothing says it is still being
/// answered.
fn sweep(kind: Kind) {
    use {Happens::*, Moment::*};
    let events = [
        Stop, Esc, StopFailed, StopLost, Refused, Failed, Lost, NextFailed, NextLost, LeftFailed,
        LeftLost, ClearLost, EraseLost, Deleted,
    ];
    let (mut wrong, mut cells) = (Vec::new(), 0);
    for thread in [KUMO, TASK, None] {
        for moment in [Submitted, Named, Stored, Answering, Done] {
            for event in events {
                let mut cell = Cell::new(thread, kind, moment);
                if !cell.event(event) {
                    continue;
                }
                cells += 1;
                let told = cell.chat.box_told();
                cell.take(&told);
                let what = format!("{thread:?} | {moment:?} | {event:?}");
                if event != NextFailed && cell.chat.shell.chat.writing() {
                    wrong.push(format!("STILL WRITING: {what}"));
                }
                let home = moment < Stored
                    && !matches!(event, Stop | Esc | ClearLost | EraseLost | Deleted);
                let boxed = cell.boxed();
                if boxed.matches(WORDS).count() != usize::from(home) {
                    wrong.push(format!("{boxed:?} IN THE BOX: {what}"));
                }
            }
        }
    }
    let (count, wrong) = (wrong.len(), wrong.join("\n"));
    assert!(count == 0, "{count} wrong in {cells} cells\n{wrong}");
}

#[test]
fn every_interruption_leaves_typed_words_in_one_place() {
    sweep(Kind::Typed);
}

#[test]
fn every_interruption_leaves_a_hold_s_words_in_one_place() {
    sweep(Kind::Spoken);
}

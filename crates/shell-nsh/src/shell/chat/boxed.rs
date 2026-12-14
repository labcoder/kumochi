//! The message box through input custody (custody.md): the pump's half. Each mounted box is an
//! editor whose events carry the [`Source`] they were made at, and custody decides where its words
//! go. Only tests post these until the box view moves over; today's box path stays live meanwhile.

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::Content;
use kumochi_shell_core::custody::{
    self, Answer, Custody, EditorId, Entered, Field, Heard, Kind, Pane, Permit, Pressed, Shown,
    SlotKey, Source, Ticket, Veto, Write, WriteId,
};
use kumochi_shell_core::presence::typing::{self, Submission};
use kumochi_shell_core::runs::{Refused, Target, TaskReplacement};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::Open;

use super::compose::{Question, Told};
use super::{Host, Model, Shell, Visit};

/// Custody's hosts: the dock's panel and the pop-out window.
const PANEL: custody::Host = custody::Host(0);
const WINDOW: custody::Host = custody::Host(1);

/// What a mounted box tells the pump.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the box view moves onto input custody next (OSC-1670)"
    )
)]
pub(crate) enum BoxInput {
    /// Mounted on `slot`, as the pump projected it under `pane`.
    Enter {
        editor: EditorId,
        slot: SlotKey,
        pane: Pane,
    },
    /// The field's last words; the editor stops writing.
    Leave {
        source: Source,
        words: Content,
    },
    Answered {
        id: WriteId,
        answer: Answer,
    },
    /// Enter or Send.
    Press {
        source: Source,
        words: String,
    },
    /// The ticket a waiting send was given, posted back behind the box's queued events.
    #[cfg_attr(
        test,
        expect(
            dead_code,
            reason = "a send waits only on a link worker; the view's tests post it (OSC-1670)"
        )
    )]
    Resume {
        source: Source,
        ticket: Ticket,
        words: String,
    },
    /// "Send and stop it".
    Confirm {
        source: Source,
        words: String,
    },
    NotNow {
        source: Source,
    },
    /// Restore, with the field's words now.
    Restore {
        source: Source,
        field: String,
    },
}

impl fmt::Debug for BoxInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Enter { editor, slot, pane } => f
                .debug_struct("Enter")
                .field("editor", editor)
                .field("slot", slot)
                .field("pane", pane)
                .finish(),
            Self::Leave { source, words } => f
                .debug_struct("Leave")
                .field("source", source)
                .field("len", &words.len())
                .finish(),
            Self::Answered { id, answer } => f
                .debug_struct("Answered")
                .field("id", id)
                .field("answer", answer)
                .finish(),
            Self::Press { source, words } => f
                .debug_struct("Press")
                .field("source", source)
                .field("len", &words.len())
                .finish(),
            Self::Confirm { source, words } => f
                .debug_struct("Confirm")
                .field("source", source)
                .field("len", &words.len())
                .finish(),
            Self::Resume {
                source,
                ticket,
                words,
            } => f
                .debug_struct("Resume")
                .field("source", source)
                .field("ticket", ticket)
                .field("len", &words.len())
                .finish(),
            Self::NotNow { source } => f.debug_struct("NotNow").field("source", source).finish(),
            Self::Restore { source, field } => f
                .debug_struct("Restore")
                .field("source", source)
                .field("len", &field.len())
                .finish(),
        }
    }
}

/// What the pump tells one box, by its editor.
pub(crate) enum BoxTold {
    Entered {
        editor: EditorId,
        entered: Entered,
    },
    Write(Write),
    /// Empties the field that sent `sent`, or only those words once the user typed on.
    Clear {
        write: Write,
        sent: String,
    },
    Resume(Ticket),
    /// A press sent nothing, and why; its words stay in the field.
    Kept {
        editor: EditorId,
        text: Text,
    },
}

impl fmt::Debug for BoxTold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entered { editor, entered } => f
                .debug_struct("Entered")
                .field("editor", editor)
                .field("entered", entered)
                .finish(),
            Self::Write(write) => f.debug_tuple("Write").field(write).finish(),
            Self::Clear { write, sent } => f
                .debug_struct("Clear")
                .field("write", write)
                .field("len", &sent.len())
                .finish(),
            Self::Resume(ticket) => f.debug_tuple("Resume").field(ticket).finish(),
            Self::Kept { editor, text } => f
                .debug_struct("Kept")
                .field("editor", editor)
                .field("text", text)
                .finish(),
        }
    }
}

/// The boxes' custody, and the New draft the box shows.
#[derive(Default)]
pub(super) struct Boxes {
    pub(super) custody: Custody,
    /// The New draft opening New shows, until a run names it.
    new: Option<SlotKey>,
    /// New drafts a rollback gave back while `new` held words, oldest first.
    queued: Vec<SlotKey>,
}

impl Boxes {
    fn moved(&mut self, from: SlotKey, to: SlotKey) {
        self.queued.retain(|key| *key != from);
        match (from, to) {
            (SlotKey::New(_), SlotKey::Task(_)) if self.new == Some(from) => {
                self.new = (!self.queued.is_empty()).then(|| self.queued.remove(0));
            }
            (SlotKey::Task(_), SlotKey::New(_)) => {
                if self.new.is_none_or(|new| self.custody.idle(new)) {
                    self.new = Some(to);
                } else {
                    self.queued.push(to);
                }
            }
            _ => {}
        }
    }
}

/// How a press reached the pump.
enum How {
    Fresh,
    Resume(Ticket),
    Confirm,
}

impl Model {
    /// Where box presses go now. Opening New shows its one draft until a run names it.
    pub(super) fn box_shown(&mut self) -> Shown {
        if self.tasks.is_some() && self.overview.open() == Open::Overview {
            return Shown::Overview;
        }
        match self.runs.target() {
            _ if self.lent.is_some() => Shown::Chat,
            Target::Kumo => Shown::Chat,
            Target::Task(thread) => Shown::Detail(SlotKey::Task(thread)),
            Target::New => {
                let boxes = &mut self.compose.boxes;
                Shown::Detail(*boxes.new.get_or_insert_with(|| boxes.custody.new_draft()))
            }
        }
    }

    /// Passes custody's answers on. Words home with no write show as the slot's item.
    fn box_told(&mut self, told: Vec<custody::Told>) {
        for told in told {
            match told {
                custody::Told::Resume(ticket) => self.tell(BoxTold::Resume(ticket)),
                custody::Told::Moved { from, to } => self.compose.boxes.moved(from, to),
                custody::Told::Home { write, .. } => self.box_write(write),
            }
        }
    }

    pub(super) fn box_heard(&mut self, heard: Option<Heard>) {
        if let Some(heard) = heard {
            let told = self.compose.boxes.custody.heard(heard);
            self.box_told(told);
        }
    }

    pub(super) fn veto(&mut self, veto: Veto) {
        let (told, retired) = self.compose.boxes.custody.veto(veto);
        debug_assert!(retired.gesture().is_none(), "custody holds no hold yet");
        self.box_told(told);
    }

    /// Only `open` is open: what custody holds on any other pair comes home as delivery unknown.
    pub(super) fn paired(&mut self, open: Option<u64>) {
        let (told, retired) = self.compose.boxes.custody.paired(open);
        debug_assert!(retired.gesture().is_none(), "custody holds no hold yet");
        self.box_told(told);
    }

    fn tell(&mut self, told: BoxTold) {
        self.compose.told.push(Told::Box(told));
    }

    fn box_write(&mut self, write: Option<Write>) {
        if let Some(write) = write {
            self.tell(BoxTold::Write(write));
        }
    }

    /// Sends the one frame `permit` allows, only while input still goes where it was pressed and
    /// on its pair; otherwise its words stay. True when the frame went.
    fn write_permit(
        &mut self,
        shell: &Shell,
        permit: Permit,
        source: Source,
        words: String,
        consent: Option<TaskReplacement>,
    ) -> bool {
        let session = (shell.open_session()).filter(|s| s.generation() == permit.pair());
        let sent = match &session {
            Some(session) if self.runs.thread() == permit.target() => self
                .runs
                .submit_claimed(&words, shell.link.audio_session(), consent, |frame| {
                    shell.link.send_data(session, frame)
                })
                .map_err(refusal),
            _ => Err(Some(Text::TurnNotSent)),
        };
        let custody = &mut self.compose.boxes.custody;
        match sent {
            Ok(turn) => {
                let sent = custody.sent(permit, turn, words.as_str().into());
                if let Some(write) = sent.clear {
                    self.tell(BoxTold::Clear { write, sent: words });
                }
                true
            }
            Err(text) => {
                let write = custody.unsent(permit);
                self.box_write(write);
                if let Some(text) = text {
                    self.tell(BoxTold::Kept {
                        editor: source.editor,
                        text,
                    });
                }
                false
            }
        }
    }
}

/// What a refused send says; a blank one says nothing.
fn refusal(refused: Refused) -> Option<Text> {
    match Submission::from(Err(refused)) {
        Submission::Refused(text) => Some(text),
        _ => None,
    }
}

fn kept(keep: custody::Keep) -> Text {
    match keep {
        custody::Keep::Offline => Text::TurnOffline,
        custody::Keep::Busy => Text::TurnBusy,
        custody::Keep::Held => Text::TurnUnsentHeld,
        custody::Keep::Sent => Text::TurnAlreadySent,
        custody::Keep::Unpictured => Text::TurnNotSent,
    }
}

impl Shell {
    /// A box's event. Leaves and write answers count whatever the visit, so no words are lost
    /// with it; custody ignores a stale one itself.
    pub(super) fn box_input(&mut self, visit: &Visit, input: BoxInput, now: Instant) {
        let current =
            self.admits_chat(visit.host()) && self.chat.0.borrow().visit.as_ref() == Some(visit);
        let mut m = self.chat.0.borrow_mut();
        let custody = &mut m.compose.boxes.custody;
        match input {
            BoxInput::Leave { source, words } => {
                let write = custody.leave(source, words);
                m.box_write(write);
            }
            BoxInput::Answered { id, answer } => {
                let write = custody.answered(id, answer);
                m.box_write(write);
            }
            _ if !current => {}
            BoxInput::Enter { editor, slot, pane } => {
                let host = match visit.host() {
                    Host::Panel(_) => PANEL,
                    Host::Window(_) => WINDOW,
                };
                let entered = custody.enter(editor, host, Field::Box, slot, pane);
                m.tell(BoxTold::Entered { editor, entered });
            }
            BoxInput::NotNow { source } => {
                if matches!(&m.compose.asking, Some((asked, Question::Boxed(at, ..))) if asked == visit && at.editor == source.editor)
                {
                    m.close_question();
                }
            }
            BoxInput::Restore { source, field } => {
                let write = custody.restore(source, &field);
                m.box_write(write);
            }
            BoxInput::Press { source, words } => {
                drop(m);
                self.box_press(visit, source, words, How::Fresh, now);
            }
            BoxInput::Resume {
                source,
                ticket,
                words,
            } => {
                drop(m);
                self.box_press(visit, source, words, How::Resume(ticket), now);
            }
            BoxInput::Confirm { source, words } => {
                drop(m);
                self.box_press(visit, source, words, How::Confirm, now);
            }
        }
    }

    fn box_press(&mut self, visit: &Visit, source: Source, words: String, how: How, now: Instant) {
        // A frame sent is the newest explicit input.
        if self.box_decide(visit, source, words, how) {
            self.typed_gave_way(now);
        }
    }

    /// Decides a press and writes its frame; true when the frame was written.
    fn box_decide(&self, visit: &Visit, source: Source, words: String, how: How) -> bool {
        let session = self.open_session();
        let admission = typing::admit(&self.link, session.as_ref());
        let mut m = self.chat.0.borrow_mut();
        let m = &mut *m;
        // A press waits for the open question or cover, as today's send does; Confirm answers it.
        if !matches!(how, How::Confirm) && !m.compose.free() {
            return false;
        }
        let facts = m.runs.facts(admission, &[]);
        let custody = &mut m.compose.boxes.custody;
        let (pressed, consent) = match how {
            How::Fresh => (custody.press(source, Kind::Plain, &facts), None),
            How::Resume(ticket) => (custody.resume(source, ticket, Kind::Plain, &facts), None),
            How::Confirm => {
                let asked = m.compose.asking.take_if(|(asked, question)| {
                    asked == visit
                        && matches!(question, Question::Boxed(at, ..) if at.editor == source.editor)
                });
                let Some((_, Question::Boxed(_, offer, replacement))) = asked else {
                    return false;
                };
                (custody.confirm(source, &offer, &facts), Some(replacement))
            }
        };
        // A lent target stays on its task until the brain answers the turn sent there.
        // shortcut: a lent target refuses a press after custody decided it; a card's reply moves
        // onto custody with PR 3 and deletes this.
        let pressed = match pressed {
            Pressed::Send(permit) if m.lent.is_some() => {
                let write = custody.unsent(permit);
                m.box_write(write);
                Pressed::Kept(custody::Keep::Busy)
            }
            pressed => pressed,
        };
        match pressed {
            Pressed::Send(permit) => m.write_permit(self, permit, source, words, consent),
            Pressed::Asked(offer) => {
                match m.runs.offer_task_replacement(&words) {
                    Ok(Some(replacement)) => {
                        let question = Question::Boxed(source, offer, replacement);
                        m.compose.asking = Some((visit.clone(), question));
                    }
                    refused => {
                        (m.compose.boxes.custody).decline(source, &offer);
                        let text = refused.err().map_or(Some(Text::TurnBusy), refusal);
                        if let Some(text) = text {
                            m.tell(BoxTold::Kept {
                                editor: source.editor,
                                text,
                            });
                        }
                    }
                }
                false
            }
            Pressed::Kept(keep) => {
                m.tell(BoxTold::Kept {
                    editor: source.editor,
                    text: kept(keep),
                });
                false
            }
            Pressed::Waiting | Pressed::Stale => false,
        }
    }
}

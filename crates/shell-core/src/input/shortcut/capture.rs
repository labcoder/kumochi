//! Captures one exact, fully released press; it has no live gesture effects.

use kumochi_protocol::message::ShortcutChord;

use super::{Event, Key, same_keys};
use crate::input::{Edge, PhysicalKey, TalkHeld};

/// The attempt's one terminal result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Accepted(ShortcutChord),
    Refused,
    Cancelled,
}

/// Starts waiting for trusted neutral. One attempt cannot be restarted by keyboard input.
#[derive(Debug, Default)]
pub struct Capture {
    state: State,
    participants: [Option<(PhysicalKey, Key)>; 4],
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Waiting,
    Pressing,
    Releasing(ShortcutChord),
    Finished,
}

impl Capture {
    /// Observes the listener's proof and returns the result at most once.
    pub fn observe(&mut self, event: Event) -> Option<Outcome> {
        let outcome = match (&self.state, event) {
            (State::Finished, _) => return None,
            (_, Event::Uncertain) => Outcome::Cancelled,
            (State::Waiting, Event::Neutral) => {
                self.state = State::Pressing;
                return None;
            }
            (
                State::Pressing | State::Releasing(_),
                Event::Key {
                    id,
                    key,
                    edge,
                    held,
                },
            ) => self.accept_edge(id, key, edge, held)?,
            _ => return None,
        };
        *self = Self {
            state: State::Finished,
            ..Self::default()
        };
        Some(outcome)
    }

    fn accept_edge(
        &mut self,
        id: PhysicalKey,
        key: Key,
        edge: Edge,
        proof: TalkHeld<4>,
    ) -> Option<Outcome> {
        let slot = self
            .participants
            .iter()
            .position(|&known| known == Some((id, key)));
        match (edge, slot) {
            (Edge::Down, Some(_)) => {}
            (Edge::Down, None) if matches!(self.state, State::Pressing) => {
                if key == Key::Other
                    || self.participants.iter().flatten().any(|&(owner, meaning)| {
                        owner == id || meaning == key || matches!(meaning, Key::Function(_))
                    })
                {
                    return Some(Outcome::Refused);
                }
                let Some(free) = self.participants.iter_mut().find(|slot| slot.is_none()) else {
                    return Some(Outcome::Refused);
                };
                *free = Some((id, key));
            }
            (Edge::Up, Some(slot)) => {
                if matches!(self.state, State::Pressing) {
                    let Some(chord) = self.chord() else {
                        return Some(Outcome::Refused);
                    };
                    self.state = State::Releasing(chord);
                }
                self.participants[slot] = None;
            }
            _ => return Some(Outcome::Refused),
        }
        let held = TalkHeld(self.participants.map(|slot| slot.map(|(id, _)| id)));
        if !same_keys(held, proof) {
            return Some(Outcome::Refused);
        }
        match self.state {
            State::Releasing(chord) if held.0 == [None; 4] => Some(Outcome::Accepted(chord)),
            _ => None,
        }
    }

    fn chord(&self) -> Option<ShortcutChord> {
        let (mut bits, mut function) = (0, None);
        for &(_, key) in self.participants.iter().flatten() {
            match key {
                Key::Modifier(side) => bits |= side.bit(),
                Key::Function(n) => function = Some(n),
                Key::Other => return None,
            }
        }
        ShortcutChord::new(bits, function).ok()
    }
}

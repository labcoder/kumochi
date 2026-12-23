//! The one video a conversation plays. There is room for one, so starting another ends it, and what
//! arrives late for one that ended changes nothing.

use crate::attach::Unread;
use crate::strings::Text;
use crate::threads::chat::RowKey;

/// One press of Play video, until something ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn(u64);

/// Why a video didn't play. It carries no path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoPlay {
    Unread(Unread),
    /// It doesn't start as an MP4 does, the player failed on it, or it has no picture.
    Unplayable,
}

impl NoPlay {
    /// The line its card shows until the next press.
    #[must_use]
    pub const fn text(self) -> Text {
        match self {
            Self::Unread(Unread::Missing) => Text::ChatVideoMissing,
            Self::Unread(Unread::NotHere) => Text::AttachNotHere,
            Self::Unread(Unread::NotAFile) => Text::ChatVideoNotAFile,
            Self::Unread(Unread::InUse) => Text::AttachInUse,
            Self::Unread(Unread::Denied) => Text::AttachDenied,
            Self::Unread(Unread::Changed | Unread::Failed) | Self::Unplayable => {
                Text::ChatVideoCantPlay
            }
        }
    }
}

/// Where one play is. `F` is the open file, which goes when this does.
#[derive(Clone, PartialEq, Eq)]
pub enum Clip<F> {
    Opening,
    Open(F),
    Refused(NoPlay),
}

#[derive(Clone, PartialEq, Eq)]
struct Now<F> {
    row: RowKey,
    turn: Turn,
    paused: bool,
    clip: Clip<F>,
}

/// The one play, and the count that tells it from those before it.
#[derive(Clone, PartialEq, Eq)]
pub struct Player<F> {
    now: Option<Now<F>>,
    turns: u64,
}

impl<F> Default for Player<F> {
    fn default() -> Self {
        Self {
            now: None,
            turns: 0,
        }
    }
}

impl<F> Player<F> {
    /// Starts `row`'s video in place of whichever one plays.
    pub fn play(&mut self, row: RowKey) -> Turn {
        self.turns += 1;
        let turn = Turn(self.turns);
        self.now = Some(Now {
            row,
            turn,
            paused: false,
            clip: Clip::Opening,
        });
        turn
    }

    /// The file `turn` waited for, or why there is none.
    pub fn opened(&mut self, turn: Turn, file: Result<F, NoPlay>) {
        if let Some(now) = self.current(turn)
            && matches!(now.clip, Clip::Opening)
        {
            now.clip = file.map_or_else(Clip::Refused, Clip::Open);
        }
    }

    /// The player gave up on `turn`'s file, which closes.
    pub fn refused(&mut self, turn: Turn) {
        if let Some(now) = self.current(turn) {
            now.clip = Clip::Refused(NoPlay::Unplayable);
        }
    }

    /// `turn`'s video came to its end, so its file closes.
    pub fn ended(&mut self, turn: Turn) {
        self.now.take_if(|now| now.turn == turn);
    }

    pub fn pause(&mut self, turn: Turn) {
        if let Some(now) = self.current(turn) {
            now.paused = true;
        }
    }

    pub fn resume(&mut self, turn: Turn) {
        if let Some(now) = self.current(turn) {
            now.paused = false;
        }
    }

    /// Pauses whatever plays or is about to, as when the person starts to talk.
    pub fn hush(&mut self) {
        if let Some(now) = &mut self.now {
            now.paused = true;
        }
    }

    /// Ends `row`'s play, if the one play is its. Why it didn't play stays said.
    pub fn stop(&mut self, row: RowKey) {
        if self
            .now
            .as_ref()
            .is_some_and(|now| now.row == row && !matches!(now.clip, Clip::Refused(_)))
        {
            self.now = None;
        }
    }

    /// Ends everything, as when the conversation is left, cleared or deleted.
    pub fn leave(&mut self) {
        self.now = None;
    }

    /// `row`'s play, whether it is paused, and where it is.
    #[must_use]
    pub fn at(&self, row: RowKey) -> Option<(Turn, bool, &Clip<F>)> {
        let now = self.now.as_ref().filter(|now| now.row == row)?;
        Some((now.turn, now.paused, &now.clip))
    }

    /// Whether `turn` is still the one play.
    fn current(&mut self, turn: Turn) -> Option<&mut Now<F>> {
        self.now.as_mut().filter(|now| now.turn == turn)
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::EventId;

    use super::*;

    const ONE: RowKey = RowKey::Event(EventId(1));
    const TWO: RowKey = RowKey::Event(EventId(2));

    /// `row`'s play as `(paused, open file)`, or the line it was refused with.
    fn at(player: &Player<u8>, row: RowKey) -> Option<Result<(bool, Option<u8>), Text>> {
        player.at(row).map(|(_, paused, clip)| match clip {
            Clip::Opening => Ok((paused, None)),
            Clip::Open(file) => Ok((paused, Some(*file))),
            Clip::Refused(why) => Err(why.text()),
        })
    }

    #[test]
    fn a_second_play_ends_the_first_and_its_late_file() {
        let mut player = Player::default();
        let first = player.play(ONE);
        player.opened(first, Ok(1));
        assert_eq!(at(&player, ONE), Some(Ok((false, Some(1)))));
        let second = player.play(TWO);
        assert_eq!(at(&player, ONE), None);
        player.opened(first, Ok(1));
        player.refused(first);
        player.pause(first);
        player.ended(first);
        assert_eq!(at(&player, TWO), Some(Ok((false, None))));
        player.opened(second, Ok(2));
        assert_eq!(at(&player, TWO), Some(Ok((false, Some(2)))));
        player.ended(second);
        assert_eq!(at(&player, TWO), None);
        // The same row again is another play too.
        let again = player.play(TWO);
        player.refused(second);
        assert_eq!(at(&player, TWO), Some(Ok((false, None))));
        assert_ne!(again, second);
    }

    #[test]
    fn a_file_that_opens_after_its_play_ended_is_dropped() {
        let mut player = Player::default();
        for end in [|p: &mut Player<u8>| p.stop(ONE), Player::leave] {
            let turn = player.play(ONE);
            end(&mut player);
            player.opened(turn, Ok(1));
            assert_eq!(at(&player, ONE), None);
        }
        let turn = player.play(ONE);
        player.stop(TWO);
        player.opened(turn, Ok(1));
        assert_eq!(
            at(&player, ONE),
            Some(Ok((false, Some(1)))),
            "another row's end"
        );
    }

    #[test]
    fn talking_pauses_even_a_video_still_opening_until_a_press() {
        let mut player = Player::default();
        player.hush();
        let turn = player.play(ONE);
        player.hush();
        player.opened(turn, Ok(1));
        assert_eq!(at(&player, ONE), Some(Ok((true, Some(1)))));
        player.resume(turn);
        assert_eq!(at(&player, ONE), Some(Ok((false, Some(1)))));
    }

    #[test]
    fn why_it_did_not_play_stays_until_the_next_press_or_the_conversation_goes() {
        let mut player = Player::default();
        for (why, says) in [
            (NoPlay::Unread(Unread::Missing), Text::ChatVideoMissing),
            (NoPlay::Unread(Unread::NotHere), Text::AttachNotHere),
            (NoPlay::Unread(Unread::NotAFile), Text::ChatVideoNotAFile),
            (NoPlay::Unread(Unread::InUse), Text::AttachInUse),
            (NoPlay::Unread(Unread::Denied), Text::AttachDenied),
            (NoPlay::Unread(Unread::Failed), Text::ChatVideoCantPlay),
            (NoPlay::Unplayable, Text::ChatVideoCantPlay),
        ] {
            let turn = player.play(ONE);
            player.opened(turn, Err(why));
            player.opened(turn, Ok(1));
            player.stop(ONE);
            assert_eq!(at(&player, ONE), Some(Err(says)));
        }
        player.leave();
        assert_eq!(at(&player, ONE), None);
        let turn = player.play(ONE);
        player.opened(turn, Ok(1));
        player.refused(turn);
        assert_eq!(at(&player, ONE), Some(Err(Text::ChatVideoCantPlay)));
    }
}

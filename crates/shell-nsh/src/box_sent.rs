//! What became of the words a press sent, as the field's edits since say it: the fact a late
//! clear acts on, where the two texts alone can't tell an append from words typed over them.

use nsh_core::InputSplice;

/// What the field's edits since a press made of the words it sent, which its clear takes off.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sent {
    /// They still begin the draft, whole: this many UTF-16 units.
    Whole(u32),
    /// Every one was replaced: the draft is new words, whatever they are.
    Replaced,
    /// Some were changed, or words went in before them.
    Broken,
    /// An edit didn't say what it replaced, and none before it had changed them.
    Unknown,
}

impl Sent {
    /// After an edit of a text of `before` UTF-16 units, by `splice` if the field said. What an
    /// edit showed of the sent words stays shown: one that says nothing never undoes it.
    pub(super) fn after(self, before: u32, splice: Option<InputSplice>) -> Self {
        match (self, splice) {
            (Self::Replaced, _) => self,
            (Self::Whole(sent), Some(edit)) if edit.start >= sent => self,
            (Self::Whole(sent), Some(edit)) if edit.start == 0 && edit.end >= sent => {
                Self::Replaced
            }
            (Self::Whole(_), Some(_)) => Self::Broken,
            (_, Some(edit)) if edit.start == 0 && edit.end == before => Self::Replaced,
            (Self::Whole(_) | Self::Unknown, None) => Self::Unknown,
            (Self::Broken | Self::Unknown, _) => self,
        }
    }
}

/// `text`'s length in UTF-16 units, as a field counts it.
pub(super) fn units(text: &str) -> u32 {
    u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX)
}

/// Whether `splice` is the edit that made `after` of `before`.
pub(super) fn fits(before: &str, after: &str, splice: InputSplice) -> bool {
    let at = |units: u32| usize::try_from(units).unwrap_or(usize::MAX);
    let (start, end) = (at(splice.start), at(splice.end));
    let made = start.saturating_add(at(splice.inserted));
    let (before, after) = (|| before.encode_utf16(), || after.encode_utf16());
    start <= end
        && end <= before().count()
        && made <= after().count()
        && before().take(start).eq(after().take(start))
        && before().skip(end).eq(after().skip(made))
}

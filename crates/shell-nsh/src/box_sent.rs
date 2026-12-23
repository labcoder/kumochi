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
    /// Some were changed, words went in before them, or an edit didn't say what it replaced.
    Broken,
}

impl Sent {
    /// After an edit of a text of `before` UTF-16 units, by `splice` if the field said. Words
    /// an edit showed replaced stay so: one that says nothing never undoes it.
    pub(super) fn after(self, before: u32, splice: Option<InputSplice>) -> Self {
        match (self, splice) {
            (Self::Replaced, _) => self,
            (Self::Whole(sent), Some(edit)) if edit.start >= sent => self,
            (Self::Whole(sent), Some(edit)) if edit.start == 0 && edit.end >= sent => {
                Self::Replaced
            }
            (Self::Broken, Some(edit)) if edit.start == 0 && edit.end == before => Self::Replaced,
            _ => Self::Broken,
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

/// The edit that put `composed`, the words a composition last showed, after `before`, when
/// `after` is the two together and nothing else: an input method's commit that said no range.
/// The lengths show nothing was replaced. Where letters repeat, the same words may have gone in
/// earlier, so it names the earliest place and sent words there count as changed.
pub(super) fn added(before: &str, after: &str, composed: &str) -> Option<InputSplice> {
    if composed.is_empty() || after.strip_prefix(before) != Some(composed) {
        return None;
    }
    let fits_at = |at: &usize| after[*at..].strip_prefix(composed) == Some(&before[*at..]);
    let places = before.char_indices().map(|(at, _)| at);
    let start = units(&before[..places.into_iter().find(fits_at).unwrap_or(before.len())]);
    Some(InputSplice {
        start,
        end: start,
        inserted: units(composed),
    })
}

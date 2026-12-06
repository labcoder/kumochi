use std::fmt;

use kumochi_protocol::message::{DataToShell, ReplyMood};

use super::{Effect, Run, admission::BuildKey};

const OPENING_BYTES: usize = 256;

#[derive(Default)]
pub(super) enum Opening {
    #[default]
    Empty,
    Text(String),
    Selected(ReplyMood),
}

impl Opening {
    fn push(&mut self, delta: &str) -> Option<ReplyMood> {
        let used = match self {
            Self::Selected(_) => return None,
            Self::Text(text) => text.len(),
            Self::Empty => 0,
        };
        let mut take = delta.len().min(OPENING_BYTES - used);
        while !delta.is_char_boundary(take) {
            take -= 1;
        }
        let part = &delta[..take];
        if matches!(self, Self::Empty) && !part.is_empty() {
            *self = Self::Text(String::new());
        }
        let Self::Text(text) = self else {
            return None;
        };
        let mut scan = text.len().saturating_sub(1);
        while !text.is_char_boundary(scan) {
            scan -= 1;
        }
        text.push_str(part);
        let scan = scan.max(text.len() - text.trim_start().len());
        let mut chars = text[scan..].char_indices().peekable();
        let mut selected = None;
        while let Some((at, ch)) = chars.next() {
            if ch == '\n'
                || matches!(ch, '.' | '!' | '?')
                    && chars.peek().is_some_and(|(_, next)| next.is_whitespace())
            {
                selected = Some(classify(&text[..scan + at + ch.len_utf8()]));
                break;
            }
        }
        if selected.is_none() && take < delta.len() {
            selected = Some(ReplyMood::Neutral);
        }
        if let Some(mood) = selected {
            *self = Self::Selected(mood);
        }
        selected
    }

    fn finish(&mut self) -> Option<ReplyMood> {
        let Self::Text(text) = self else {
            return None;
        };
        if text.trim().is_empty() {
            return None;
        }
        let mood = classify(text);
        *self = Self::Selected(mood);
        Some(mood)
    }
}

impl fmt::Debug for Opening {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("Empty"),
            Self::Text(text) => f.debug_tuple("TextBytes").field(&text.len()).finish(),
            Self::Selected(_) => f.write_str("Selected"),
        }
    }
}

fn separator(ch: char) -> bool {
    ch.is_whitespace() || ".!,".contains(ch)
}

// shortcut: English-only, a handful of openers, Neutral otherwise; use a model-supplied mood
// or a locale-backed list when multilingual replies land.
fn classify(text: &str) -> ReplyMood {
    let text = text.trim();
    if text.ends_with('?') {
        return ReplyMood::Neutral;
    }
    for (mood, phrases) in [
        (
            ReplyMood::Excited,
            &[
                "congratulations on",
                "congratulations",
                "that's wonderful news",
            ][..],
        ),
        (
            ReplyMood::Sad,
            &["i'm sorry to hear", "i’m sorry to hear"][..],
        ),
        (
            ReplyMood::Happy,
            &["i'm glad to hear", "i’m glad to hear"][..],
        ),
    ] {
        for phrase in phrases {
            let Some((head, tail)) = text.split_at_checked(phrase.len()) else {
                continue;
            };
            if head.eq_ignore_ascii_case(phrase)
                && tail.starts_with(separator)
                && (phrase != &"congratulations" || tail.starts_with(['.', '!', ',']))
                && !tail
                    .trim_start_matches(|ch: char| !ch.is_alphabetic())
                    .split(|ch: char| !ch.is_alphabetic())
                    .next()
                    .is_some_and(|word| {
                        ["no", "not", "never"]
                            .iter()
                            .any(|w| word.eq_ignore_ascii_case(w))
                    })
            {
                return mood;
            }
        }
    }
    ReplyMood::Neutral
}

pub(super) fn released(run: &mut Run, key: BuildKey, text: &str, effects: &mut Vec<Effect>) {
    if !matches!(run.progress.mood, Opening::Selected(_))
        && run.work_build() == Some(key)
        && let Some(mood) = run.progress.mood.push(text)
    {
        selected(run, mood, effects);
    }
}

pub(super) fn closed(run: &mut Run, key: BuildKey, effects: &mut Vec<Effect>) {
    if matches!(run.progress.mood, Opening::Text(_))
        && run.work_build() == Some(key)
        && let Some(mood) = run.progress.mood.finish()
    {
        selected(run, mood, effects);
    }
}

pub(super) fn withdraw(run: &mut Run, effects: &mut Vec<Effect>) {
    if let Opening::Selected(mood) = std::mem::take(&mut run.progress.mood)
        && mood != ReplyMood::Neutral
    {
        for frames in &mut run.held {
            frames.retain(|frame| !matches!(frame, DataToShell::ReplyMood { .. }));
        }
        super::speech::carry_data(
            run,
            DataToShell::ReplyMood {
                run: run.id,
                mood: ReplyMood::Neutral,
            },
            effects,
        );
    }
}

fn selected(run: &mut Run, mood: ReplyMood, effects: &mut Vec<Effect>) {
    if mood != ReplyMood::Neutral {
        super::speech::carry_data(run, DataToShell::ReplyMood { run: run.id, mood }, effects);
    }
}

#[cfg(test)]
mod tests {
    use super::{OPENING_BYTES, Opening, ReplyMood, classify};

    #[test]
    fn explicit_openings_express_tone_without_guessing_at_other_text() {
        for (text, mood) in [
            (" Congratulations! You finished.", ReplyMood::Excited),
            ("Congratulations on your promotion!", ReplyMood::Excited),
            ("I'm glad to hear that.", ReplyMood::Happy),
            ("I’m sorry to hear about the delay.", ReplyMood::Sad),
            ("\"Congratulations!\" is a greeting.", ReplyMood::Neutral),
            ("``` Congratulations! ```", ReplyMood::Neutral),
            ("Congratulationship.", ReplyMood::Neutral),
            ("I'm glad to hear not everyone agrees.", ReplyMood::Neutral),
            ("I'm not glad to hear that.", ReplyMood::Neutral),
            ("We didn't say congratulations.", ReplyMood::Neutral),
            ("Congratulations?", ReplyMood::Neutral),
            ("Congratulations, or condolences?", ReplyMood::Neutral),
            ("Congratulations, not!", ReplyMood::Neutral),
            ("Congratulations are not in order.", ReplyMood::Neutral),
            ("", ReplyMood::Neutral),
        ] {
            assert_eq!(classify(text), mood, "{text:?}");
        }
    }

    #[test]
    fn an_opening_survives_chunking_but_not_a_truncated_word() {
        let mut opening = Opening::default();
        assert_eq!(opening.finish(), None);
        assert_eq!(opening.push("I’m glad to he"), None);
        assert_eq!(opening.push("ar that!"), None);
        assert_eq!(opening.push(" Next."), Some(ReplyMood::Happy));
        assert_eq!(opening.push("Congratulations! "), None);
        let mut opening = Opening::default();
        assert_eq!(
            opening.push(&format!("Congratulations {}", "é".repeat(200))),
            Some(ReplyMood::Neutral)
        );
        assert_eq!(opening.finish(), None);
    }

    #[test]
    fn the_unsettled_opening_never_formats_its_text_or_bytes() {
        let mut opening = Opening::default();
        assert_eq!(opening.push("zyx"), None);
        let debug = format!("{opening:?}");
        assert_eq!(debug, "TextBytes(3)");
        assert!(!debug.contains("zyx"));
        assert!(!debug.contains("122, 121, 120"));
    }

    #[test]
    fn leading_whitespace_counts_at_the_same_byte_boundary_across_splits() {
        let praise = "Congratulations! ";
        for (spaces, want) in [
            (OPENING_BYTES - praise.len(), Some(ReplyMood::Excited)),
            (OPENING_BYTES, Some(ReplyMood::Neutral)),
        ] {
            let spaces = " ".repeat(spaces);
            let mut whole = Opening::default();
            let mut split = Opening::default();
            assert_eq!(whole.push(&format!("{spaces}{praise}")), want);
            assert_eq!(split.push(&spaces), None);
            assert_eq!(split.push(praise), want);
        }
    }
}

use std::fmt;

use kumochi_protocol::message::{DataToShell, ReplyMood};

use super::{Effect, Run, admission::BuildKey};

#[path = "../../../../locales/reply-openings.rs"]
mod reply_openings;

const OPENING_BYTES: usize = 256;
const QUESTION_MARKS: [char; 3] = ['?', '‽', '？'];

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

fn english_tail<'a>(text: &'a str, phrase: &str) -> Option<&'a str> {
    let (head, tail) = text.split_at_checked(phrase.len())?;
    head.eq_ignore_ascii_case(phrase).then_some(tail)
}

fn ends_standalone_cue(tail: &str) -> bool {
    let rest = if let Some(rest) = tail.strip_prefix('!') {
        rest.trim_start_matches('!')
            .trim_start_matches(|ch| matches!(ch, '\u{1f300}'..='\u{1faff}'))
    } else if let Some(rest) = tail.strip_prefix('.') {
        rest
    } else {
        return false;
    };
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}

fn has_complement(tail: &str) -> bool {
    if !tail.starts_with(char::is_whitespace) {
        return false;
    }
    let tail = tail.trim_start();
    let body = tail
        .strip_suffix('.')
        .unwrap_or_else(|| tail.trim_end_matches('!'))
        .trim_end();
    if body.ends_with([
        ',', ';', ':', '-', '–', '—', '(', '[', '{', '“', '‘', '«', '‹', '&', '+', '.', '…',
    ]) || body
        .trim_end_matches(|ch: char| !ch.is_alphanumeric() && !QUESTION_MARKS.contains(&ch))
        .ends_with(QUESTION_MARKS)
    {
        return false;
    }
    let mut words = body
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let first = words.next().unwrap_or_default();
    let last = words.next_back();
    let end = last.unwrap_or(first);
    let is_one_of = |word: &str, candidates: &[&str]| {
        candidates
            .iter()
            .any(|item| word.eq_ignore_ascii_case(item))
    };
    !first.is_empty()
        && !is_one_of(first, &["no", "not", "never", "or", "but", "if"])
        && (last.is_some() || !is_one_of(first, &["about", "from", "of", "on", "to"]))
        && !is_one_of(
            end,
            &[
                "a", "an", "the", "my", "your", "our", "their", "and", "or", "but",
            ],
        )
        && !body
            .chars()
            .any(|ch| ch.is_control() && !ch.is_whitespace())
}

fn classify(text: &str) -> ReplyMood {
    let text = text.trim();
    if text.ends_with(QUESTION_MARKS) {
        return ReplyMood::Neutral;
    }
    if ["congratulations", "that's wonderful news"]
        .iter()
        .any(|phrase| english_tail(text, phrase).is_some_and(ends_standalone_cue))
    {
        return ReplyMood::Excited;
    }
    for (mood, phrases) in [
        (
            ReplyMood::Excited,
            &["congratulations on", "that's wonderful news"][..],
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
        if phrases
            .iter()
            .any(|phrase| english_tail(text, phrase).is_some_and(has_complement))
        {
            return mood;
        }
    }
    reply_openings::SENTENCES
        .iter()
        .find(|(sentence, _)| {
            text.chars()
                .flat_map(char::to_lowercase)
                .map(|ch| if ch == '’' { '\'' } else { ch })
                .eq(sentence.chars())
        })
        .map_or(ReplyMood::Neutral, |&(_, mood)| mood)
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
    fn ambiguous_english_openings_stay_neutral() {
        let mut opening = Opening::default();
        assert_eq!(opening.push("Congratulations, or"), None);
        assert_eq!(opening.push("\n"), Some(ReplyMood::Neutral));
        assert_eq!(opening.finish(), None);
    }

    #[test]
    fn english_cues_need_a_standalone_celebration_or_a_complement() {
        use ReplyMood::{Excited, Happy, Neutral, Sad};

        for (text, expected) in [
            ("Congratulations!", Excited),
            ("Congratulations!!", Excited),
            ("That's wonderful news.", Excited),
            ("That's wonderful news for the team!", Excited),
            ("Congratulations on graduating!", Excited),
            ("Congratulations on **your promotion**!", Excited),
            ("I’m glad to hear the fix landed in `main`.", Happy),
            ("I'm glad to hear that (finally).", Happy),
            ("Congratulations on your new role 🎉!", Excited),
            ("I'm glad to hear it works :)", Happy),
            ("I'm glad to hear cafe\u{301}.", Happy),
            ("I'm glad to hear that", Happy),
            ("I’m sorry to hear you got in.", Sad),
            ("Congratulations, or", Neutral),
            ("Congratulations, or condolences.", Neutral),
            ("Congratulations!\0", Neutral),
            ("Congratulations on.", Neutral),
            ("Congratulations on your", Neutral),
            ("That's wonderful news, if true.", Neutral),
            ("That's wonderful news if true.", Neutral),
            ("I'm glad to hear.", Neutral),
            ("I'm glad to hear that\0.", Neutral),
            ("I'm glad to hear what?!", Neutral),
            ("I'm glad to hear what?🎉", Neutral),
            ("I'm glad to hear that...", Neutral),
            ("I'm glad to hear the following:", Neutral),
            ("I'm glad to hear that [", Neutral),
            ("Congratulations on the launch &", Neutral),
            ("I'm glad to hear what‽", Neutral),
            ("I'm glad to hear what？", Neutral),
            ("I’m sorry to hear about", Neutral),
        ] {
            assert_eq!(classify(text), expected, "{text:?}");
        }
    }

    #[test]
    fn stable_english_and_catalog_openings_agree_at_every_utf8_split() {
        use ReplyMood::{Excited, Happy, Neutral};

        for (text, expected) in [
            ("Congratulations, or\ncondolences?", Neutral),
            ("Congratulations!🎉 You did it.", Excited),
            ("I’m glad to hear that! Next.", Happy),
            ("Félicitations\u{202f}! Oui.", Excited),
        ] {
            for at in (0..=text.len()).filter(|&at| text.is_char_boundary(at)) {
                let mut opening = Opening::default();
                let decisions = [
                    opening.push(&text[..at]),
                    opening.push(&text[at..]),
                    opening.finish(),
                ];
                assert_eq!(
                    decisions.into_iter().flatten().collect::<Vec<_>>(),
                    [expected],
                    "{text:?} at byte {at}"
                );
            }
        }
    }

    #[test]
    fn multilingual_openings_require_a_complete_catalog_sentence() {
        use ReplyMood::{Excited, Happy, Neutral, Sad};

        for (text, expected) in [
            ("¡ENHORABUENA!", Excited),
            ("Siento mucho oír eso.", Sad),
            ("Me alegra saberlo.", Happy),
            ("FÉLICITATIONS\u{202f}!", Excited),
            ("Je suis désolé de l'apprendre.", Sad),
            ("Ça me fait plaisir de l’apprendre.", Happy),
            ("Parabéns!", Excited),
            ("Lamento saber disso.", Sad),
            ("Fico feliz em saber disso.", Happy),
            ("«Parabéns!»", Neutral),
            ("¡Enhorabuena?", Neutral),
            ("Félicitations, ou pas ?", Neutral),
            ("Fico feliz em saber disso", Neutral),
            ("Fico feliz em saber disso mesmo.", Neutral),
            ("Fico feliz em saber disso\0.", Neutral),
        ] {
            assert_eq!(classify(text), expected);
        }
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

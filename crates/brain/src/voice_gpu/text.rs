use std::borrow::Cow;

use kumochi_protocol::message::SpokenLanguage;

use crate::platform::voice_wire::{MAX_TEXT_BYTES, text_bytes};

/// `text` with its numbers spelled out in `language`.
pub(crate) fn spelled(language: SpokenLanguage, text: &str) -> Cow<'_, str> {
    super::numbers::spell(text, language.tag())
}

pub(crate) fn chunks(text: &str) -> impl Iterator<Item = &str> {
    split(text, MAX_TEXT_BYTES, text_bytes)
}

/// `text` in pieces of at most `most` bytes, each character counted by `size`, cut after a clause
/// if a piece has one, else at a space, else between characters.
pub(crate) fn split(
    mut text: &str,
    most: usize,
    size: fn(char) -> usize,
) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        text = text.trim_start();
        if text.is_empty() {
            return None;
        }
        let (mut bytes, mut word, mut clause) = (0, None, None);
        for (i, ch) in text.char_indices() {
            bytes += size(ch);
            if bytes > most {
                let (head, tail) = text.split_at(clause.or(word).unwrap_or(i));
                text = tail;
                return Some(head.trim_end());
            }
            if ch.is_whitespace() {
                word = Some(i);
            } else if matches!(ch, ',' | ';' | ':' | '.' | '!' | '?') {
                clause = Some(i + ch.len_utf8());
            }
        }
        Some(std::mem::take(&mut text).trim_end())
    })
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::SpokenLanguage::English;

    use super::{chunks, spelled};
    use crate::platform::voice_wire::{MAX_TEXT_BYTES, check_text};

    #[test]
    fn the_escaped_spelled_limit_fits_and_one_over_splits() {
        let head = format!("<{}x;", "é".repeat(473));
        let raw = format!("{head} 42");
        let at_limit = format!("{head} forty-two");
        assert_eq!(at_limit.len() + 1, MAX_TEXT_BYTES);
        let spoken = spelled(English, &raw);
        assert_eq!(chunks(&spoken).collect::<Vec<_>>(), [at_limit.as_str()]);

        let over = format!("{raw}!");
        let spoken = spelled(English, &over);
        let got = chunks(&spoken).collect::<Vec<_>>();
        assert_eq!(got, [head.as_str(), "forty-two!"]);
        assert_eq!(
            got.into_iter().map(check_text).collect::<Vec<_>>(),
            [Ok(()); 2]
        );
    }

    #[test]
    fn an_unbroken_token_splits_on_a_character_boundary() {
        let first = format!("<{}x", "é".repeat(478));
        let text = format!("{first}é");
        assert_eq!(chunks(&text).collect::<Vec<_>>(), [&*first, "é"]);
        assert_eq!(chunks("   ").next(), None);
    }
}

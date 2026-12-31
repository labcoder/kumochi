// Added for Kumochi: a padded span stays with the characters its text would not break from (docs/development/shell-nsh.md).
//! Where a padded span's spacers need glue on their outer side too.
//!
//! The core glues a span's horizontal padding to the span's own characters
//! ([`crate::text::PADDING_GLUE`]). On its outer side a spacer is an object,
//! which a line may break before and after, though the text without it would
//! not break there: `Vec` in padded code would leave the `s` of `Vec`s on
//! the next line. Those sides get glue as well, and no others: a comma or a
//! parenthesis already stays with an object, and a space still breaks.

use crate::text::{ATTACHMENT_CHAR, PADDING_GLUE};

/// For each padding spacer of `text`, in order, whether its outer side
/// needs glue: the text without `synthetic` (the UTF-16 offsets of the
/// spacers and their glue, ascending) has no line break there and `text`
/// has one. Empty when none does.
pub(super) fn outer_joins(text: &str, synthetic: &[u32]) -> Vec<bool> {
    if synthetic.is_empty() {
        return Vec::new();
    }
    let mut plain = String::with_capacity(text.len());
    // Each spacer's outer side, as a byte offset in `plain` and in `text`.
    let mut sides = Vec::new();
    let mut synthetic = synthetic.iter().copied().peekable();
    let mut at = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((byte, c)) = chars.next() {
        let here = synthetic.next_if_eq(&at).is_some();
        at += c.len_utf16() as u32;
        if !here {
            plain.push(c);
        } else if c == ATTACHMENT_CHAR {
            // The one at a span's start has its glue after it.
            let opens = synthetic.peek() == Some(&at)
                && chars.peek().is_some_and(|&(_, next)| next == PADDING_GLUE);
            let outer = if opens { byte } else { byte + c.len_utf8() };
            sides.push((plain.len(), outer));
        }
    }
    let breaks = |s: &str| -> Vec<usize> {
        unicode_linebreak::linebreaks(s)
            .map(|(end, _)| end)
            .collect()
    };
    let (plain_breaks, text_breaks) = (breaks(&plain), breaks(text));
    let joins: Vec<bool> = sides
        .iter()
        .map(|&(plain_at, text_at)| {
            0 < plain_at
                && plain_at < plain.len()
                && plain_breaks.binary_search(&plain_at).is_err()
                && text_breaks.binary_search(&text_at).is_ok()
        })
        .collect();
    if joins.contains(&true) {
        joins
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::outer_joins;

    /// `text` with `[` and `]` as the two ends of a padded span, as the core
    /// builds it, and the offsets of what it added.
    fn padded(text: &str) -> (String, Vec<u32>) {
        let (mut out, mut synthetic) = (String::new(), Vec::new());
        let mut at = 0;
        for c in text.chars() {
            let piece = match c {
                '[' => "\u{fffc}\u{2060}",
                ']' => "\u{2060}\u{fffc}",
                _ => {
                    out.push(c);
                    at += c.len_utf16() as u32;
                    continue;
                }
            };
            out.push_str(piece);
            synthetic.extend([at, at + 1]);
            at += 2;
        }
        (out, synthetic)
    }

    fn joins(text: &str) -> Vec<bool> {
        let (text, synthetic) = padded(text);
        outer_joins(&text, &synthetic)
    }

    #[test]
    fn padding_keeps_only_outer_breaks_and_counts_real_objects() {
        // A letter against a padded span and two padded spans in a row hold
        // together; the comma after one already does, and a line may break
        // after it and between a letter and an ideograph, as around the real
        // object at the start.
        assert_eq!(
            joins("😀\u{fffc}a[b][c]、[d]右"),
            [true, true, true, false, false, false]
        );
    }

    #[test]
    fn only_a_side_the_text_would_not_break_at_is_glued() {
        assert_eq!(joins("Use [Vec]s here"), [false, true]);
        assert_eq!(joins("a non[foo]-like b"), [true, true]);
        assert_eq!(joins("see ([code]), then [more]. End"), Vec::<bool>::new());
        assert_eq!(joins("[all]"), Vec::<bool>::new());
        assert_eq!(joins("no padding"), Vec::<bool>::new());
    }
}

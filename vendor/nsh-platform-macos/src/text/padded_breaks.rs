// Added for Kumochi: where a line may break beside a padded span (docs/development/shell-nsh.md).
//! A padded span, such as inline code, breaks from the characters beside it
//! as its text would without the padding: no line starts with the comma or
//! the closing parenthesis after it, or leaves the opening one before it
//! behind, and a letter or a hyphen against it stays with it.

use std::cell::Cell;

use nsh_core::{
    AttributedText, Core, MountItem, Points, Size, TextEngine, element::Root, prelude::*,
};

use super::CoreTextEngine;

thread_local! {
    /// What stands before and after the padded span of [`Sentence`].
    static AROUND: Cell<(&'static str, &'static str)> = const { Cell::new(("", "")) };
}

#[component]
fn Sentence() -> impl IntoElement {
    let (before, after) = AROUND.get();
    text(before)
        .child(text("bbbb").px(px(6.0)))
        .child(text(after))
}

/// `before`, a padded `bbbb` and `after`, as the core builds them.
fn built(before: &'static str, after: &'static str) -> AttributedText {
    AROUND.set((before, after));
    let mut core = Core::new(
        CoreTextEngine::default(),
        Size::new(Points(2000.), Points(80.)),
    );
    core.mount_root(&Root::of::<Sentence>());
    let batch = core.commit().unwrap();
    batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Text { text, .. } => Some(AttributedText::clone(text)),
            _ => None,
        })
        .unwrap()
}

/// The characters each line starts with, over every width from the whole
/// text on one line down to the piece that may not break.
fn starts(before: &'static str, after: &'static str) -> Vec<String> {
    let engine = CoreTextEngine::default();
    let whole = built(before, after);
    let units: Vec<u16> = whole.text.encode_utf16().collect();
    let whole = engine.prepare(&whole);
    let piece = built(
        before.rsplit(' ').next().unwrap_or_default(),
        after.split(' ').next().unwrap_or_default(),
    );
    let narrowest = engine.measure(&engine.prepare(&piece), None).width.0 + 1.0;
    let mut width = engine.measure(&whole, None).width.0;
    let mut starts = Vec::new();
    while width >= narrowest {
        let size = engine.measure(&whole, Some(Points(width)));
        for line in engine.lines(&engine.layout(&whole, size)) {
            let start: String = String::from_utf16_lossy(&units[line.start as usize..])
                .chars()
                .filter(|c| !matches!(c, '\u{fffc}' | '\u{2060}'))
                .take(2)
                .collect();
            if !starts.contains(&start) {
                starts.push(start);
            }
        }
        width -= 1.0;
    }
    starts
}

#[test]
fn no_line_breaks_between_a_padded_span_and_the_punctuation_or_letter_against_it() {
    for (before, after, lines) in [
        ("aaaa ", ", cc dd", ["aa", "bb", "cc", "dd"]),
        ("aaaa ", ". cc dd", ["aa", "bb", "cc", "dd"]),
        ("aaaa ", "、cc dd", ["aa", "bb", "cc", "dd"]),
        ("aaaa (", ") cc dd", ["aa", "(b", "cc", "dd"]),
        ("aaaa x", " cc dd", ["aa", "xb", "cc", "dd"]),
        ("aaaa ", "s cc dd", ["aa", "bb", "cc", "dd"]),
        ("aaaa ", "-like cc dd", ["aa", "bb", "li", "cc"]),
    ] {
        let starts = starts(before, after);
        assert!(starts.len() > 1, "{before:?} {after:?}: it wrapped");
        for start in &starts {
            assert!(
                lines.contains(&start.as_str()) || start == "dd",
                "{before:?} {after:?}: a line starts with {start:?}"
            );
        }
    }
}

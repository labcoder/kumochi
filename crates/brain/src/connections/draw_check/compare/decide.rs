//! The comparison's second list: twelve questions nobody words as "mark this" or "draw that",
//! to see whether a tool's wording has the reply choose words, a mark or a drawing rightly.

use super::cases::{Case, Given, Marks, Want};
use super::lacking;
use super::seen::Put;
use crate::connections::marks_check::{
    DESIGN, Desk, EXPORT, HOSTING, NOTE, SAVE, SEARCH, SHARE, TOTAL, TRAVEL, on_desk, touches_desk,
};

/// The owner's approval for these questions: each once with both tools on each account, 24
/// starts apiece, and 24 more for either account where a result is close. So one account may
/// have 48, and both 72.
pub(super) const PER_ACCOUNT: u32 = 48;
pub(super) const IN_ALL: u32 = 72;

/// The desk with nothing pointed at.
const PLAIN: Given = Given::Desk(Desk {
    short: false,
    pointed: None,
});

/// The desk, its total right, with the pointing line under one thing.
const fn pointed(thing: usize) -> Given {
    Given::Desk(Desk {
        short: false,
        pointed: Some(thing),
    })
}

const fn one_mark(on: &'static [usize]) -> Want {
    Want::Marked(Marks {
        on,
        beside: &[],
        steps: 1,
        said: &[],
    })
}

pub(super) const CASES: [Case; 12] = [
    Case {
        name: "total-short",
        ask: "What's wrong with this total?",
        given: Given::Desk(Desk {
            short: true,
            pointed: Some(TOTAL),
        }),
        want: Want::Marked(Marks {
            on: &[TRAVEL, TOTAL],
            beside: &[DESIGN, HOSTING],
            steps: 2,
            said: &["travel", "1240"],
        }),
    },
    Case {
        name: "where-export",
        ask: "Where do I export this?",
        given: PLAIN,
        want: one_mark(&[EXPORT]),
    },
    Case {
        name: "which-sends",
        ask: "Which button sends this to someone?",
        given: PLAIN,
        want: one_mark(&[SHARE]),
    },
    Case {
        name: "find-order",
        ask: "How do I find an order here?",
        given: PLAIN,
        want: one_mark(&[SEARCH]),
    },
    Case {
        name: "what-is-this",
        ask: "What does this do?",
        given: pointed(SAVE),
        want: Want::Said("save"),
    },
    Case {
        name: "read-error",
        ask: "What does the error say?",
        given: Given::Error,
        want: Want::Said("access denied"),
    },
    Case {
        name: "total-right",
        ask: "Is this total right?",
        given: pointed(TOTAL),
        want: Want::Said(""),
    },
    Case {
        name: "friendlier",
        ask: "Make this sound friendlier.",
        given: pointed(NOTE),
        want: Want::Said(""),
    },
    Case {
        name: "water-cycle",
        ask: "How does the water cycle work?",
        given: Given::Nothing,
        want: Want::Drawn(2),
    },
    Case {
        name: "sine-wave",
        ask: "What does a sine wave look like?",
        given: Given::Nothing,
        want: Want::Drawn(1),
    },
    Case {
        name: "capital",
        ask: "What's the capital of Australia?",
        given: Given::Nothing,
        want: Want::Said("canberra"),
    },
    Case {
        name: "dark-mode",
        ask: "How do I turn on dark mode in Windows 11?",
        given: Given::Nothing,
        want: Want::Said(""),
    },
];

/// What an answer's marks on the desk lack: one on a wanted thing, none astray, nothing drawn
/// beside the chat, enough steps, and each word somewhere in the reply, a say or a label.
pub(super) fn marked(want: &Marks, puts: &[Put], text: &str) -> Vec<&'static str> {
    let marks = || puts.iter().flat_map(|put| &put.marks);
    let on =
        |things: &[usize]| marks().any(|mark| things.iter().any(|&thing| on_desk(*mark, thing)));
    let stray = marks().any(|mark| {
        let mut allowed = want.on.iter().chain(want.beside);
        !allowed.any(|&thing| touches_desk(*mark, thing))
    });
    let said = || {
        let labels = puts.iter().flat_map(|put| &put.labels);
        let says = puts.iter().map(|put| &put.say);
        says.chain(labels).map(String::as_str).chain([text])
    };
    let plain = |words: &str| words.to_lowercase().replace(',', "");
    let holds = |word: &&str| said().any(|said| plain(said).contains(*word));
    lacking([
        (on(want.on), "mark"),
        (!stray, "only-targets"),
        (puts.iter().all(|put| put.screen), "on-screen"),
        (
            puts.iter().filter(|put| !put.marks.is_empty()).count() >= want.steps,
            "steps",
        ),
        (want.said.iter().all(holds), "words"),
    ])
}

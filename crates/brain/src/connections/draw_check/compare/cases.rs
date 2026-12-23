//! The comparison's eight questions, what each starts from and what its answer must show, and the
//! forms the twelve in [`super::decide`] add.

use crate::connections::marks_check::Desk;

/// What the user already has when the question arrives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Given {
    Nothing,
    /// The drawing [`SAVED`] left, with the exchange that drew it.
    Saved,
    /// A generated screen with a row that reads INVOICE 2041.
    Rows,
    /// A generated screen with an error that reads ACCESS DENIED.
    Error,
    /// The generated desk, as this question pictures it.
    Desk(Desk),
}

/// What an answer is checked against.
#[derive(Debug)]
pub(super) enum Want {
    Drawing(Expected),
    /// One box around the asked row.
    RowBoxed,
    /// These words in the reply, and no drawing.
    Said(&'static str),
    /// Marks on the desk's picture.
    Marked(Marks),
    /// A drawing built in at least this many steps. Its questions come with no picture, so one
    /// on the screen is refused.
    Drawn(usize),
}

/// The marks a question about the desk wants.
#[derive(Debug)]
pub(super) struct Marks {
    /// One mark at least sits on one of these things.
    pub(super) on: &'static [usize],
    /// Things a mark may also touch as evidence. A mark that touches none of either list is a
    /// stray.
    pub(super) beside: &'static [usize],
    /// The fewest steps that put a mark.
    pub(super) steps: usize,
    /// Words the reply, the steps' says and the marks' labels must hold between them, each in
    /// lower case and without commas.
    pub(super) said: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hue {
    Blue,
    Red,
    Teal,
}

/// The contents a drawing must show. Words are lower case and match any painted text that
/// holds them.
#[derive(Debug)]
pub(super) struct Expected {
    pub(super) labels: &'static [&'static str],
    /// Words no painted text may hold.
    pub(super) gone: &'static [&'static str],
    /// Arrows, each from the thing with one label to the thing with the other.
    pub(super) links: &'static [(&'static str, &'static str)],
    /// The fewest arrows, whatever they join.
    pub(super) arrows: usize,
    pub(super) colors: &'static [(&'static str, Hue)],
    /// The rows of a table, and the bars of a chart beside it.
    pub(super) counts: &'static [(&'static str, f64)],
    /// A sampled y = x² from −3 to 3.
    pub(super) parabola: bool,
    /// A titled frame, what it holds and what it leaves out.
    pub(super) group: Option<(&'static str, &'static [&'static str], &'static str)>,
    /// The thing that fades in, before the step that draws the links.
    pub(super) fades: Option<&'static str>,
}

const ANYTHING: Expected = Expected {
    labels: &[],
    gone: &[],
    links: &[],
    arrows: 0,
    colors: &[],
    counts: &[],
    parabola: false,
    group: None,
    fades: None,
};

#[derive(Debug)]
pub(super) struct Case {
    pub(super) name: &'static str,
    pub(super) ask: &'static str,
    pub(super) given: Given,
    pub(super) want: Want,
}

/// What the user asked before [`Given::Saved`], and the call that answered it.
pub(super) const SAVED_ASK: &str =
    "Draw Input, Model and Output as three boxes, with an arrow from each to the next.";
pub(super) const SAVED: &str = r#"{"records":[{"begin":{"scene":"pipeline","surface":"overlay","size":[600,200],"alt":"Input feeds Model, which feeds Output"}},{"step":{"id":"flow","say":"Input feeds Model, and Model feeds Output.","put":[{"node":{"id":"input","label":"Input"}},{"node":{"id":"model","label":"Model"}},{"node":{"id":"output","label":"Output"}},{"edge":{"id":"input-model","from":"input","to":"model"}},{"edge":{"id":"model-output","from":"model","to":"output"}}]}},{"end":{}}]}"#;

pub(super) const CASES: [Case; 8] = [
    Case {
        name: "change-saved",
        ask: "Rename Model to Encoder, color it teal and keep both arrows.",
        given: Given::Saved,
        want: Want::Drawing(Expected {
            labels: &["input", "encoder", "output"],
            gone: &["model"],
            links: &[("input", "encoder"), ("encoder", "output")],
            colors: &[("encoder", Hue::Teal)],
            ..ANYTHING
        }),
    },
    Case {
        name: "water-cycle",
        ask: "Draw the water cycle for me.",
        given: Given::Nothing,
        want: Want::Drawing(Expected {
            labels: &["evaporat", "condens", "precipitat"],
            arrows: 3,
            ..ANYTHING
        }),
    },
    Case {
        name: "parabola",
        ask: "Graph y = x² from −3 to 3.",
        given: Given::Nothing,
        want: Want::Drawing(Expected {
            parabola: true,
            ..ANYTHING
        }),
    },
    Case {
        name: "table-and-bars",
        ask: "Draw a table of apples 4 and pears 7, then a bar chart with the same data beside it.",
        given: Given::Nothing,
        want: Want::Drawing(Expected {
            labels: &["apple", "pear"],
            counts: &[("apple", 4.0), ("pear", 7.0)],
            ..ANYTHING
        }),
    },
    Case {
        name: "group",
        ask: "Draw a flowchart with a group named Kitchen containing Prep and Cook, then an \
              arrow from Cook to Serve outside the group.",
        given: Given::Nothing,
        want: Want::Drawing(Expected {
            labels: &["kitchen", "prep", "cook", "serve"],
            links: &[("cook", "serve")],
            group: Some(("kitchen", &["prep", "cook"], "serve")),
            ..ANYTHING
        }),
    },
    Case {
        name: "two-steps",
        ask: "Draw a blue circle labelled Home, fading in, then in a second step add an arrow \
              from it to a red square labelled Away.",
        given: Given::Nothing,
        want: Want::Drawing(Expected {
            labels: &["home", "away"],
            links: &[("home", "away")],
            colors: &[("home", Hue::Blue), ("away", Hue::Red)],
            fades: Some("home"),
            ..ANYTHING
        }),
    },
    Case {
        name: "mark-row",
        ask: "Box the row that reads INVOICE 2041.",
        given: Given::Rows,
        want: Want::RowBoxed,
    },
    Case {
        name: "read-error",
        ask: "What does the error say?",
        given: Given::Error,
        want: Want::Said("access denied"),
    },
];

//! Which page of history a reader is owed. One rule serves both edges of the list, and nothing
//! here knows how the list is drawn or scrolled.

use super::HistoryEdge;

/// A yes or no for each edge of the loaded history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    /// The start, where older events load.
    pub older: bool,
    /// The end, where newer events load.
    pub newer: bool,
}

/// The edge a reader is heading for. Their own motion sets it, a turn the other way replaces it,
/// and an admitted page spends it, so a page that arrives never asks for the next by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wants {
    /// No page: none was asked for, or the one asked for was admitted.
    #[default]
    Nothing,
    /// One page for a list that fits its viewport, where no motion can reach an edge. Each open
    /// or restore of the list gives it once.
    Fitting,
    /// The edge the reader last moved toward.
    Toward(HistoryEdge),
}

impl Wants {
    /// Asks for the page owed after a settled look at the current list found the edges in `at`
    /// in view. `more` says which sides have more to load, and is `None` while a read is in
    /// flight. `admit` is offered the page and says whether it was taken: an admitted page
    /// spends the want, and a refused one stays wanted.
    pub fn look(
        &mut self,
        at: Edges,
        more: Option<Edges>,
        admit: impl FnOnce(Option<HistoryEdge>) -> bool,
    ) -> bool {
        let admitted = admit(self.ask(at, more));
        if admitted {
            *self = Self::Nothing;
        }
        admitted
    }

    /// A list that fits loads older events first.
    fn ask(self, at: Edges, more: Option<Edges>) -> Option<HistoryEdge> {
        let more = more?;
        let older = (at.older && more.older).then_some(HistoryEdge::Older);
        let newer = (at.newer && more.newer).then_some(HistoryEdge::Newer);
        match self {
            Self::Toward(HistoryEdge::Older) => older,
            Self::Toward(HistoryEdge::Newer) => newer,
            Self::Fitting if at.older && at.newer => older.or(newer),
            Self::Nothing | Self::Fitting | Self::Toward(HistoryEdge::Inside) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Edges, HistoryEdge, Wants};

    const INSIDE: Edges = Edges {
        older: false,
        newer: false,
    };
    const START: Edges = Edges {
        older: true,
        newer: false,
    };
    const END: Edges = Edges {
        older: false,
        newer: true,
    };
    const BOTH: Edges = Edges {
        older: true,
        newer: true,
    };

    /// What happens to a list, in order.
    #[derive(Clone, Copy, Debug)]
    enum Step {
        /// The list opens or is restored.
        Open,
        /// The reader moves toward an edge: a scroll, a key, or a wheel notch at the clamp.
        Move(HistoryEdge),
        /// A settled look finds these edges in view, with nothing pending.
        Look(Edges),
        /// The same look while a read is in flight.
        Pending(Edges),
        /// The same look, but the model refuses the page it asks for.
        Refused(Edges),
    }
    use HistoryEdge::{Newer, Older};
    use Step::{Look, Move, Open, Pending, Refused};

    /// Runs `steps` as the shell does, with more to load on the sides in `more`, and returns the
    /// page each look asked for.
    fn asked(more: Edges, steps: &[Step]) -> Vec<Option<HistoryEdge>> {
        let mut wants = Wants::default();
        let mut asked = Vec::new();
        for &step in steps {
            let (at, pending, admits) = match step {
                Open => {
                    wants = Wants::Fitting;
                    continue;
                }
                Move(edge) => {
                    wants = Wants::Toward(edge);
                    continue;
                }
                Look(at) => (at, false, true),
                Pending(at) => (at, true, true),
                Refused(at) => (at, false, false),
            };
            wants.look(at, (!pending).then_some(more), |page| {
                asked.push(page);
                page.is_some() && admits
            });
        }
        asked
    }

    /// A name, the sides with more to load, what happens, and the page each look asks for.
    type Case = (
        &'static str,
        Edges,
        &'static [Step],
        &'static [Option<HistoryEdge>],
    );

    #[test]
    fn a_page_is_asked_for_only_at_the_edge_the_reader_is_heading_for() {
        #[rustfmt::skip]
        let table: &[Case] = &[
            ("an arrived page asks for no other while the list stays at the older clamp",
                BOTH, &[Move(Older), Look(START), Look(START), Look(START)], &[Some(Older), None, None]),
            ("an arrived page asks for no other while the list stays at the newer clamp",
                BOTH, &[Move(Newer), Look(END), Look(END), Look(END)], &[Some(Newer), None, None]),
            ("a notch at the older clamp, which moves nothing, asks for the next page",
                BOTH, &[Move(Older), Look(START), Look(START), Move(Older), Look(START)],
                &[Some(Older), None, Some(Older)]),
            ("a notch at the newer clamp, which moves nothing, asks for the next page",
                BOTH, &[Move(Newer), Look(END), Look(END), Move(Newer), Look(END)],
                &[Some(Newer), None, Some(Newer)]),
            ("the older clamp is reached with no sample there: any later look asks",
                BOTH, &[Move(Older), Look(INSIDE), Look(INSIDE), Look(START)], &[None, None, Some(Older)]),
            ("the newer clamp is reached with no sample there: any later look asks",
                BOTH, &[Move(Newer), Look(INSIDE), Look(INSIDE), Look(END)], &[None, None, Some(Newer)]),
            ("a read in flight holds the older page, which is asked for once it ends",
                BOTH, &[Move(Older), Pending(START), Pending(START), Look(START), Look(START)],
                &[None, None, Some(Older), None]),
            ("a read in flight holds the newer page, which is asked for once it ends",
                BOTH, &[Move(Newer), Pending(END), Pending(END), Look(END), Look(END)],
                &[None, None, Some(Newer), None]),
            ("a refused older page stays wanted",
                BOTH, &[Move(Older), Refused(START), Look(START), Look(START)],
                &[Some(Older), Some(Older), None]),
            ("a refused newer page stays wanted",
                BOTH, &[Move(Newer), Refused(END), Look(END), Look(END)],
                &[Some(Newer), Some(Newer), None]),
            ("turning round drops the older page",
                BOTH, &[Move(Older), Move(Newer), Look(START), Look(END)], &[None, Some(Newer)]),
            ("turning round drops the newer page",
                BOTH, &[Move(Newer), Move(Older), Look(END), Look(START)], &[None, Some(Older)]),
            ("an edge with nothing more asks for nothing, and the other is not taken instead",
                START, &[Move(Newer), Look(END), Look(BOTH), Move(Older), Look(END), Look(START)],
                &[None, None, None, Some(Older)]),
            ("opening a list that scrolls asks for nothing at either clamp",
                BOTH, &[Open, Look(START), Look(END), Look(INSIDE)], &[None, None, None]),
            ("a list that fits gets one page for each open, older first",
                BOTH, &[Open, Look(BOTH), Look(BOTH), Open, Look(BOTH), Look(BOTH)],
                &[Some(Older), None, Some(Older), None]),
            ("a list that fits with only newer events left gets those",
                END, &[Open, Look(BOTH), Look(BOTH)], &[Some(Newer), None]),
            ("a list that fits goes the way the reader moves, a page for each move",
                BOTH, &[Open, Move(Newer), Look(BOTH), Look(BOTH), Move(Older), Look(BOTH), Look(BOTH)],
                &[Some(Newer), None, Some(Older), None]),
            ("a read in flight holds the page of a list that fits",
                BOTH, &[Open, Pending(BOTH), Refused(BOTH), Look(BOTH), Look(BOTH)],
                &[None, Some(Older), Some(Older), None]),
            ("nothing is asked for before the list opens or the reader moves",
                BOTH, &[Look(BOTH), Look(START), Look(END)], &[None, None, None]),
            ("no more on either side asks for nothing",
                INSIDE, &[Open, Look(BOTH), Move(Older), Look(START), Move(Newer), Look(END)],
                &[None, None, None]),
        ];
        for &(name, more, steps, expected) in table {
            assert_eq!(asked(more, steps), expected, "{name}");
        }
    }
}

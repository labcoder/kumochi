//! The approval's grant, its count of provider starts and what the key's starts cost, on disk
//! and never refunded. A person writes the grant beforehand for one machine, one Dev profile and
//! one tool file. Nothing here creates or repairs it.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::Path;

use super::Route;

/// The owner's approval for the eight questions: every start, repeats and failures included.
pub(super) const PER_ACCOUNT: u32 = 24;
pub(super) const TOTAL: u32 = 48;
const _: () = assert!(
    PER_ACCOUNT * 2 == TOTAL && Route::ALL.len() == 2,
    "both accounts' shares are the eight questions' whole approval"
);

/// The most the key's calls may cost across every run, in ten-millionths of a dollar: the
/// owner's 1 USD.
pub(super) const KEY_LIMIT: u64 = 10_000_000;

/// Ten-millionths of a dollar as dollars, exactly.
pub(super) fn usd(cost: u64) -> String {
    format!("{}.{:07}", cost / KEY_LIMIT, cost % KEY_LIMIT)
}

/// What a run needs the grant to name, as digests.
pub(super) struct Grant {
    pub(super) place: String,
    pub(super) tool: String,
}

/// Why a ledger lets nothing start.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// There is no file, or it's empty.
    Missing,
    /// It can't be read, or it holds anything but its grant and whole start and cost lines: a
    /// torn line is a start whose count can't be trusted.
    Unreadable,
    /// It names another machine or profile.
    Place,
    /// It names another tool file.
    Tool,
}

impl Refused {
    pub(super) fn word(&self) -> &'static str {
        match self {
            Self::Missing => "no-grant",
            Self::Unreadable => "unreadable",
            Self::Place => "place",
            Self::Tool => "tool-changed",
        }
    }
}

/// The grant, then one line per start, naming its account. A key start's line also holds the
/// most that call can cost, and a `cost` line after it holds what its answer did cost. The
/// vault's session lock, held for the whole run, keeps a second run from counting at once.
#[derive(Debug)]
pub(super) struct Ledger {
    file: File,
    started: [u32; Route::ALL.len()],
    /// What this run may still start.
    left: u32,
    /// The most starts the approval gives one account.
    per_account: u32,
    /// The most starts the approval gives both accounts together.
    total: u32,
    /// What the key's starts have cost in every run: each its worst case, until its answer's
    /// counts settle it.
    spent: u64,
    /// The latest key start's worst case, while no cost line has settled it.
    unsettled: Option<u64>,
    /// A key question was refused for [`KEY_LIMIT`], so this run starts no other on the key.
    over: bool,
}

impl Ledger {
    /// Opens the ledger at `path`, as granted or as earlier runs left it, for a run of at most
    /// `budget` starts, under an approval of at most `per_account` starts on one account and
    /// `total` on both.
    pub(super) fn open(
        path: &Path,
        grant: &Grant,
        budget: u32,
        per_account: u32,
        total: u32,
    ) -> Result<Self, Refused> {
        let mut text = String::new();
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .open(path)
            .and_then(|mut file| file.read_to_string(&mut text).map(|_| file))
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => Refused::Missing,
                _ => Refused::Unreadable,
            })?;
        let mut lines = text.split_inclusive('\n');
        let first = lines.next().ok_or(Refused::Missing)?;
        let place = format!("grant place={} tool=", grant.place);
        if first != format!("{place}{}\n", grant.tool) {
            return Err(match first.strip_suffix('\n') {
                Some(first) if first.starts_with(&place) => Refused::Tool,
                Some(first) if first.starts_with("grant place=") => Refused::Place,
                _ => Refused::Unreadable,
            });
        }
        let mut ledger = Self {
            file,
            started: [0; Route::ALL.len()],
            left: budget,
            per_account,
            total,
            spent: 0,
            unsettled: None,
            over: false,
        };
        for line in lines {
            let line = line.strip_suffix('\n').ok_or(Refused::Unreadable)?;
            let (word, cost) = match line.split_once(' ') {
                Some((word, cost)) => (word, Some(cost.parse().ok())),
                None => (line, None),
            };
            match (word, cost) {
                ("cost", Some(Some(cost))) => {
                    let worst = ledger.unsettled.take().ok_or(Refused::Unreadable)?;
                    ledger.spent = (ledger.spent - worst).saturating_add(cost);
                }
                (word, None) if word == Route::ChatGpt.name() => {
                    ledger.started[Route::ChatGpt.index()] += 1;
                }
                (word, Some(Some(worst))) if word == Route::AnthropicKey.name() => {
                    ledger.started[Route::AnthropicKey.index()] += 1;
                    ledger.spent = ledger.spent.saturating_add(worst);
                    ledger.unsettled = Some(worst);
                }
                _ => return Err(Refused::Unreadable),
            }
        }
        Ok(ledger)
    }

    /// Whether one question can still be asked on `route` with every tool it names: `starts`
    /// calls that can cost `worst` at most. The first key question that could pass [`KEY_LIMIT`]
    /// ends the key's half of the run, so a cheaper one after it isn't asked either.
    pub(super) fn has_room(&mut self, route: Route, starts: u32, worst: u64) -> bool {
        self.over |= !self.affords(route, worst);
        let paid = route != Route::AnthropicKey || !self.over;
        paid && self.left >= starts && self.allows(route, starts)
    }

    /// Whether the approval still has `starts` for `route`: its own share and both accounts'.
    fn allows(&self, route: Route, starts: u32) -> bool {
        let all: u32 = self.started.iter().sum();
        self.started[route.index()] + starts <= self.per_account && all + starts <= self.total
    }

    /// What the key's starts have cost so far, in ten-millionths of a dollar.
    pub(super) fn spent(&self) -> u64 {
        self.spent
    }

    /// Whether the key's half of this run stopped for [`KEY_LIMIT`].
    pub(super) fn over(&self) -> bool {
        self.over
    }

    fn affords(&self, route: Route, worst: u64) -> bool {
        route != Route::AnthropicKey || self.spent.saturating_add(worst) <= KEY_LIMIT
    }

    /// The pairs `route` has had, in this run and before it.
    pub(super) fn pairs(&self, route: Route) -> u32 {
        self.started[route.index()] / 2
    }

    /// Counts one start on `route` and flushes it to disk; only then may the caller send. A key
    /// start is charged `worst`, the most its call can cost, until [`Self::settle`] says less.
    /// `false` once the run's budget or the account's share of the approval is spent, or when
    /// the key's call could pass [`KEY_LIMIT`].
    ///
    /// # Errors
    /// The count didn't reach the disk, so nothing may be sent.
    pub(super) fn start(&mut self, route: Route, worst: u64) -> io::Result<bool> {
        let spent = self.left == 0 || !self.allows(route, 1);
        if spent || !self.affords(route, worst) {
            return Ok(false);
        }
        let line = match route {
            Route::ChatGpt => format!("{}\n", route.name()),
            Route::AnthropicKey => format!("{} {worst}\n", route.name()),
        };
        self.file.write_all(line.as_bytes())?;
        self.file.sync_all()?;
        self.left -= 1;
        self.started[route.index()] += 1;
        if route == Route::AnthropicKey {
            self.spent += worst;
            self.unsettled = Some(worst);
        }
        Ok(true)
    }

    /// Records what the latest key start's answer cost, in place of its worst case. An answer
    /// that reports no counts is never settled, so it stays charged at its worst.
    ///
    /// # Errors
    /// The cost didn't reach the disk; the start stays charged at its worst case.
    pub(super) fn settle(&mut self, cost: u64) -> io::Result<()> {
        let Some(worst) = self.unsettled else {
            return Ok(());
        };
        self.file.write_all(format!("cost {cost}\n").as_bytes())?;
        self.file.sync_all()?;
        self.unsettled = None;
        self.spent = (self.spent - worst).saturating_add(cost);
        Ok(())
    }

    /// Every start so far, against the approval.
    pub(super) fn words(&self) -> String {
        let [chatgpt, key] = Route::ALL.map(|route| {
            let started = self.started[route.index()];
            format!("{}={started}/{}", route.name(), self.per_account)
        });
        let total: u32 = self.started.iter().sum();
        let (all, spent, limit) = (self.total, usd(self.spent), usd(KEY_LIMIT));
        format!("{chatgpt} {key} total={total}/{all} key-usd={spent}/{limit}")
    }
}

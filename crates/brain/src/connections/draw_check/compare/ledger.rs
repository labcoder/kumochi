//! The approval's count of provider starts, on disk and never refunded. It belongs to one machine,
//! one Dev profile and one tool file.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::Path;

use super::Route;

/// The owner's approval for one comparison: every start, repeats and failures included.
pub(super) const PER_ACCOUNT: u32 = 24;
pub(super) const TOTAL: u32 = 48;
const _: () = assert!(
    PER_ACCOUNT * 2 == TOTAL && Route::ALL.len() == 2,
    "both accounts' shares are the whole approval, so no other check holds the total"
);

/// The machine and Dev profile the approval names, as a dry run there prints it after `place=`.
/// Without one nothing can be sent anywhere.
const PLACE: Option<&str> = None;

/// Whether the approval names the place this run is in.
pub(super) fn approved(place: &str) -> bool {
    names(PLACE, place)
}

pub(super) fn names(approval: Option<&str>, place: &str) -> bool {
    approval == Some(place)
}

/// What the approval's first start fixes for every later one, as digests.
pub(super) struct Grant {
    pub(super) place: String,
    pub(super) tool: String,
}

/// Why a ledger lets nothing start.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// It can't be read, or it holds anything but its grant and whole account lines: a torn line
    /// is a start whose count can't be trusted.
    Unreadable,
    /// Its starts were made from another machine or profile.
    Place,
    /// Its starts were made with another tool file.
    Tool,
}

impl Refused {
    pub(super) fn word(&self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::Place => "place",
            Self::Tool => "tool-changed",
        }
    }
}

/// The grant, then one line per start, naming its account. The vault's session lock, held for the
/// whole run, keeps a second run from counting at once.
#[derive(Debug)]
pub(super) struct Ledger {
    file: File,
    /// The grant's line until the first start writes it.
    grant: String,
    started: [u32; Route::ALL.len()],
    /// What this run may still start.
    left: u32,
}

impl Ledger {
    /// Opens the ledger at `path`, new or as earlier runs left it, for a run of at most `budget`
    /// starts under `grant`.
    pub(super) fn open(path: &Path, grant: &Grant, budget: u32) -> Result<Self, Refused> {
        let mut text = String::new();
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(path)
            .and_then(|mut file| file.read_to_string(&mut text).map(|_| file))
            .map_err(|_| Refused::Unreadable)?;
        let place = format!("grant place={} tool=", grant.place);
        let mut ledger = Self {
            file,
            grant: format!("{place}{}\n", grant.tool),
            started: [0; Route::ALL.len()],
            left: budget,
        };
        let mut lines = text.split_inclusive('\n');
        let Some(first) = lines.next() else {
            return Ok(ledger);
        };
        if first != ledger.grant {
            return Err(match first.strip_suffix('\n') {
                Some(first) if first.starts_with(&place) => Refused::Tool,
                Some(first) if first.starts_with("grant place=") => Refused::Place,
                _ => Refused::Unreadable,
            });
        }
        ledger.grant.clear();
        for line in lines {
            let route = Route::ALL
                .into_iter()
                .find(|route| line.strip_suffix('\n') == Some(route.name()))
                .ok_or(Refused::Unreadable)?;
            ledger.started[route.index()] += 1;
        }
        Ok(ledger)
    }

    /// Whether both tools can still be asked one question on `route`.
    pub(super) fn has_pair(&self, route: Route) -> bool {
        self.left >= 2 && self.started[route.index()] + 2 <= PER_ACCOUNT
    }

    /// The pairs `route` has had, in this run and before it.
    pub(super) fn pairs(&self, route: Route) -> u32 {
        self.started[route.index()] / 2
    }

    /// Counts one start on `route` and flushes it to disk; only then may the caller send.
    /// `false` once the run's budget or the account's share of the approval is spent.
    ///
    /// # Errors
    /// The count didn't reach the disk, so nothing may be sent.
    pub(super) fn start(&mut self, route: Route) -> io::Result<bool> {
        if self.left == 0 || self.started[route.index()] >= PER_ACCOUNT {
            return Ok(false);
        }
        self.left -= 1;
        self.started[route.index()] += 1;
        let grant = std::mem::take(&mut self.grant);
        self.file
            .write_all(format!("{grant}{}\n", route.name()).as_bytes())?;
        self.file.sync_all()?;
        Ok(true)
    }

    /// Every start so far, against the approval.
    pub(super) fn words(&self) -> String {
        let [chatgpt, key] = Route::ALL.map(|route| {
            let started = self.started[route.index()];
            format!("{}={started}/{PER_ACCOUNT}", route.name())
        });
        let total: u32 = self.started.iter().sum();
        format!("{chatgpt} {key} total={total}/{TOTAL}")
    }
}

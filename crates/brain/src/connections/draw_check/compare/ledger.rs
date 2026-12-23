//! The approval's grant and its count of provider starts, on disk and never refunded. A person
//! writes the grant beforehand for one machine, one Dev profile and one tool file. Nothing here
//! creates or repairs it.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::Path;

use super::Route;

/// The owner's approval for the eight questions: every start, repeats and failures included.
pub(super) const PER_ACCOUNT: u32 = 24;
pub(super) const TOTAL: u32 = 48;
const _: () = assert!(
    PER_ACCOUNT * 2 == TOTAL && Route::ALL.len() == 2,
    "both accounts' shares are the whole approval, so no other check holds the total"
);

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
    /// It can't be read, or it holds anything but its grant and whole account lines: a torn line
    /// is a start whose count can't be trusted.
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

/// The grant, then one line per start, naming its account. The vault's session lock, held for the
/// whole run, keeps a second run from counting at once.
#[derive(Debug)]
pub(super) struct Ledger {
    file: File,
    started: [u32; Route::ALL.len()],
    /// What this run may still start.
    left: u32,
    /// Each account's share of the approval.
    per_account: u32,
}

impl Ledger {
    /// Opens the ledger at `path`, as granted or as earlier runs left it, for a run of at most
    /// `budget` starts, under an approval of `per_account` starts on each account.
    pub(super) fn open(
        path: &Path,
        grant: &Grant,
        budget: u32,
        per_account: u32,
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
        };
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
        self.left >= 2 && self.started[route.index()] + 2 <= self.per_account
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
        if self.left == 0 || self.started[route.index()] >= self.per_account {
            return Ok(false);
        }
        self.left -= 1;
        self.started[route.index()] += 1;
        self.file
            .write_all(format!("{}\n", route.name()).as_bytes())?;
        self.file.sync_all()?;
        Ok(true)
    }

    /// Every start so far, against the approval.
    pub(super) fn words(&self) -> String {
        let [chatgpt, key] = Route::ALL.map(|route| {
            let started = self.started[route.index()];
            format!("{}={started}/{}", route.name(), self.per_account)
        });
        let total: u32 = self.started.iter().sum();
        format!("{chatgpt} {key} total={total}/{}", self.per_account * 2)
    }
}

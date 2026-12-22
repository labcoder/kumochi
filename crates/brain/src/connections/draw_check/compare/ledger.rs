//! The approval's count of provider starts, on disk and never refunded.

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

/// One line per start, naming its account. The vault's session lock, held for the whole run, keeps
/// a second run from counting at once.
#[derive(Debug)]
pub(super) struct Ledger {
    file: File,
    started: [u32; Route::ALL.len()],
    /// What this run may still start.
    left: u32,
}

impl Ledger {
    /// Opens the ledger at `path`, new or as earlier runs left it, for a run of at most `budget`
    /// starts.
    ///
    /// # Errors
    /// It can't be read, or it holds anything but whole account lines: a
    /// torn line is a start whose count can't be trusted, so nothing more may be sent.
    pub(super) fn open(path: &Path, budget: u32) -> io::Result<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(path)?;
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        let mut started = [0; Route::ALL.len()];
        for line in text.split_inclusive('\n') {
            let route = Route::ALL
                .into_iter()
                .find(|route| line.strip_suffix('\n') == Some(route.name()))
                .ok_or(io::ErrorKind::InvalidData)?;
            started[route.index()] += 1;
        }
        Ok(Self {
            file,
            started,
            left: budget,
        })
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
        self.file
            .write_all(format!("{}\n", route.name()).as_bytes())?;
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

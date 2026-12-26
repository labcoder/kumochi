//! Synchronous work for a blocking worker. No grants, history, logging or model calls.

mod access;
mod find;
mod office;
#[cfg(test)]
mod tests;
mod text;

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::platform::documents as disk;

const CHUNK: usize = 64 * 1024;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_DEPTH: usize = 32;

pub(crate) struct Folder {
    root: File,
    root_name: String,
    private: Vec<(PathBuf, Option<u64>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Skip {
    Private,
    InvalidName,
    Link,
    Offline,
    Special,
    Denied,
    Missing,
    Changed,
    Io,
    TooDeep,
    TooLarge,
    Unsupported,
    Encoding,
    Password,
    Broken,
    Revision,
    Formula,
    Number,
    Date,
    Partial,
    Cancelled,
    InvalidQuery,
}

pub(crate) struct Unread {
    pub(crate) path: PathBuf,
    pub(crate) reason: Skip,
}

pub(crate) struct Document {
    pub(crate) path: PathBuf,
    pub(crate) source_bytes: usize,
    pub(crate) unread: Vec<Omission>,
    text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Omission {
    pub(crate) part: Part,
    pub(crate) reason: Skip,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Header,
    Footer,
    Footnote,
    Endnote,
    Comment,
    Numbering,
    Revision,
    Symbol,
    Embedded,
    Sheet(Arc<str>),
    Cell { sheet: Arc<str>, address: String },
}

pub(crate) struct Page<'a> {
    pub(crate) path: &'a Path,
    pub(crate) text: &'a str,
    pub(crate) offset: usize,
    pub(crate) total: usize,
    pub(crate) next: Option<usize>,
    pub(crate) unread: &'a [Omission],
}

impl Document {
    /// Offsets refer to this snapshot's extracted UTF-8, never the path reopened later.
    pub(crate) fn page(&self, offset: usize) -> Option<Page<'_>> {
        let total = self.text.len();
        let end = self
            .text
            .floor_char_boundary(total.min(offset.saturating_add(16 * 1024)));
        Some(Page {
            path: &self.path,
            text: self.text.get(offset..end)?,
            offset,
            total,
            next: (end < total).then_some(end),
            unread: &self.unread,
        })
    }
}

#[derive(Default)]
pub(crate) struct Query<'a> {
    pub(crate) name: &'a str,
    pub(crate) inside: Option<&'a str>,
    pub(crate) since: Option<SystemTime>,
    pub(crate) before: Option<SystemTime>,
}

pub(crate) struct Hit {
    pub(crate) path: PathBuf,
    pub(crate) score: i64,
    pub(crate) source_bytes: usize,
    pub(crate) matched: Option<std::ops::Range<usize>>,
    pub(crate) unread: usize,
}

#[derive(Default)]
pub(crate) struct Summary {
    pub(crate) examined: u64,
    pub(crate) hits: u64,
    pub(crate) skipped: BTreeMap<Skip, u64>,
    pub(crate) excluded: BTreeMap<Skip, u64>,
    excluded_gap: bool,
}

impl Summary {
    pub(crate) fn not_found(&self) -> bool {
        self.hits == 0 && self.skipped.is_empty() && !self.excluded_gap
    }
}

fn running(stop: &AtomicBool) -> Result<(), Skip> {
    if stop.load(Ordering::Relaxed) {
        Err(Skip::Cancelled)
    } else {
        Ok(())
    }
}

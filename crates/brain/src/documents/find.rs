use std::fs::File;
use std::ops::{ControlFlow, Range};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use grep_matcher::Matcher as _;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};

use super::{CHUNK, Folder, Hit, MAX_DEPTH, Query, Skip, Summary, access, disk, running, text};

impl Folder {
    /// Stream in discovery order; the receiver can retain just the best scores.
    pub(crate) fn find(
        &mut self,
        query: &Query<'_>,
        stop: &AtomicBool,
        mut emit: impl FnMut(Hit),
    ) -> Summary {
        let mut summary = Summary::default();
        let result = disk::local_only(|| {
            running(stop)?;
            if query.name.len() > 1024 || query.since.zip(query.before).is_some_and(|(a, b)| a >= b)
            {
                return Err(Skip::InvalidQuery);
            }
            let name = access::fold(query.name);
            let words: Vec<_> = name.split_whitespace().collect();
            if words.len() > 32 {
                return Err(Skip::InvalidQuery);
            }
            let inside = query.inside.map(literal).transpose()?;
            Scan {
                folder: self,
                query,
                words,
                inside,
                stop,
                emit: &mut emit,
                summary: &mut summary,
            }
            .walk(&self.root, &mut PathBuf::new(), 0)
        });
        if let Err(reason) = result {
            summary.skip(reason);
        }
        summary
    }
}

impl Summary {
    fn skip(&mut self, reason: Skip) {
        *self.skipped.entry(reason).or_default() += 1;
    }
}

struct Scan<'a> {
    folder: &'a Folder,
    query: &'a Query<'a>,
    words: Vec<&'a str>,
    inside: Option<RegexMatcher>,
    stop: &'a AtomicBool,
    emit: &'a mut dyn FnMut(Hit),
    summary: &'a mut Summary,
}

impl Scan<'_> {
    fn walk(&mut self, parent: &File, path: &mut PathBuf, depth: usize) -> Result<(), Skip> {
        if depth >= MAX_DEPTH {
            return Err(Skip::TooDeep);
        }
        disk::list(parent, &mut |listed| {
            if running(self.stop).is_err() {
                return ControlFlow::Break(());
            }
            self.summary.examined += 1;
            let result = listed.name.and_then(|name| {
                let lower = access::valid(name)?;
                let rank = score(&lower, &self.words);
                if listed.regular && rank.is_none() {
                    return Ok(());
                }
                path.push(name);
                let result = (listed.inspect)().and_then(|entry| {
                    self.folder.admit(path, entry)?;
                    if entry.directory {
                        let child = disk::open(parent, name, entry)?;
                        self.walk(&child, path, depth + 1)
                    } else if let Some(score) = rank {
                        self.candidate(parent, name, path, entry, score)
                    } else {
                        Ok(())
                    }
                });
                path.pop();
                result
            });
            if let Err(reason) = result {
                if reason == Skip::Cancelled {
                    return ControlFlow::Break(());
                }
                self.summary.skip(reason);
            }
            ControlFlow::Continue(())
        })?;
        running(self.stop)
    }

    fn candidate(
        &mut self,
        parent: &File,
        name: &str,
        path: &Path,
        entry: disk::Entry,
        score: i64,
    ) -> Result<(), Skip> {
        let mut source_bytes = 0;
        let mut matched = None;
        let dated = self.query.since.is_some() || self.query.before.is_some();
        if disk::NAME_NEEDS_OPEN || self.inside.is_some() || dated {
            let file = disk::open(parent, name, entry)?;
            if dated {
                let modified = file.metadata()?.modified()?;
                if self.query.since.is_some_and(|start| modified < start)
                    || self.query.before.is_some_and(|end| modified >= end)
                {
                    return Ok(());
                }
            }
            if let Some(pattern) = &self.inside {
                let doc = text::read(&file, path, self.stop)?;
                source_bytes = doc.source_bytes;
                matched = locate(pattern, doc.text.as_bytes(), self.stop)?;
                if matched.is_none() {
                    return Ok(());
                }
            }
        }
        running(self.stop)?;
        self.summary.hits += 1;
        (self.emit)(Hit {
            path: path.to_owned(),
            score,
            source_bytes,
            matched,
        });
        Ok(())
    }
}

fn literal(words: &str) -> Result<RegexMatcher, Skip> {
    if words.trim().is_empty() || words.len() > 1024 || words.contains('\0') {
        return Err(Skip::InvalidQuery);
    }
    RegexMatcherBuilder::new()
        .case_insensitive(true)
        .fixed_strings(true)
        .build(words)
        .map_err(|_| Skip::InvalidQuery)
}

fn locate(
    pattern: &RegexMatcher,
    bytes: &[u8],
    stop: &AtomicBool,
) -> Result<Option<Range<usize>>, Skip> {
    for start in (0..bytes.len()).step_by(CHUNK) {
        running(stop)?;
        // A case-folded literal can span up to four UTF-8 bytes per query byte.
        let end = bytes.len().min(start + CHUNK + 4 * 1024);
        if let Some(hit) = pattern
            .find(&bytes[start..end])
            .map_err(|_| Skip::InvalidQuery)?
        {
            return Ok(Some(start + hit.start()..start + hit.end()));
        }
    }
    Ok(None)
}

fn score(name: &str, words: &[&str]) -> Option<i64> {
    if words.is_empty() {
        return Some(0);
    }
    let mut score = 0;
    for word in words {
        let mut boundary = true;
        let start = name.char_indices().find(|&(i, c)| {
            let matched = boundary && c.is_alphanumeric() && name[i..].starts_with(word);
            boundary = !c.is_alphanumeric();
            matched
        });
        score += match start {
            Some((at, _)) => 100 - i64::try_from(at.min(50)).ok()?,
            None if name.contains(word) => 20,
            None => return None,
        };
    }
    Some(score * 10 - i64::try_from(name.len()).ok()?)
}

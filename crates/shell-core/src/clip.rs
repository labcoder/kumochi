//! A video a person names in their own message. Preview and Play each check the file anew.

use std::fmt;
use std::io::Read as _;
use std::path::PathBuf;
use std::time::Instant;

use crate::attach::Unread;
use crate::platform::clip::{ROOT, Root, may_preview, open, thumbnail};

const ENDING: &str = ".mp4";
/// The longest path looked for, in bytes. No file name is nearly this long; it bounds the search in a
/// pasted wall of text.
const LONGEST: usize = 4096;

/// A full path on this device to a file named `.mp4`, as a message wrote it. Its `Debug` leaves the
/// path out.
#[derive(Clone, PartialEq, Eq)]
pub struct ClipPath {
    path: PathBuf,
    name: String,
}

impl ClipPath {
    /// The first one in `message`, in quotes or bare. A bare one ends at its first `.mp4`, so it may
    /// hold spaces. A network path, a device path, a web address and a path from a relative place
    /// or through `..` name none.
    #[must_use]
    pub fn in_message(message: &str) -> Option<Self> {
        message.lines().find_map(|line| find(line, ROOT))
    }

    /// The file's own name, for the card.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Checks the local file. Keep the second value alive until the system has taken the path.
    /// Blocking, so never on the UI thread.
    ///
    /// # Errors
    /// Why it can't be read. No path is in it.
    pub fn open(&self) -> Result<(PathBuf, impl Send + use<>), Unread> {
        let (path, mut file, folders) = open(&self.path)?;
        let len = file.metadata().map_err(|_| Unread::Failed)?.len();
        let mut head = [0; 8];
        file.read_exact(&mut head).map_err(|_| Unread::Failed)?;
        let [a, b, c, d, kind @ ..] = head;
        if kind != *b"ftyp" || !(8..=len).contains(&u64::from(u32::from_be_bytes([a, b, c, d]))) {
            return Err(Unread::Failed);
        }
        Ok((path, (file, folders)))
    }

    /// The system's thumbnail, in RGBA. Run on a dedicated thread: the Mac disables downloads on it.
    #[must_use]
    pub fn preview(&self, due: Instant) -> Option<([u32; 2], Vec<u8>)> {
        use std::sync::Mutex;
        static SLOTS: [Mutex<()>; 4] = [const { Mutex::new(()) }; 4];
        let _slot = SLOTS.iter().find_map(|slot| slot.try_lock().ok())?;
        if Instant::now() >= due || !may_preview(&self.path) {
            return None;
        }
        let (path, _held) = self.open().ok()?;
        let left = due.checked_duration_since(Instant::now())?;
        let picture = thumbnail(&path, left)?;
        (Instant::now() < due).then_some(picture)
    }
}

impl fmt::Debug for ClipPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClipPath")
    }
}

fn find(line: &str, system: Root) -> Option<ClipPath> {
    ending(line.as_bytes(), 0)?;
    let mut before = None;
    for (at, first) in line.char_indices() {
        let opens = before.is_none_or(|c: char| c.is_whitespace() || "\"'“‘(<[`".contains(c));
        let quoted = before.is_some_and(|c| "\"“`".contains(c));
        before = Some(first);
        if !opens {
            continue;
        }
        let rest = &line[at..];
        let Some(start) = root(rest, system) else {
            continue;
        };
        let within = &rest.as_bytes()[..rest.len().min(LONGEST)];
        let mut from = start;
        while let Some(end) = ending(within, from) {
            let after = &rest[end..];
            let closes = if quoted {
                after.starts_with(['"', '”', '`'])
            } else {
                after
                    .trim_start_matches(|c: char| ".,;:!?)]}>'\"’”`".contains(c))
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
            };
            if closes {
                if let Some(clip) = clip(&rest[..end], start, system) {
                    return Some(clip);
                }
                break;
            }
            from = end;
        }
    }
    None
}

/// Where the first folder or file name starts in a path from a root: after `C:\` or, off Windows,
/// after `/`.
fn root(path: &str, system: Root) -> Option<usize> {
    let start = match (system, path.as_bytes()) {
        (Root::Drive, [drive, b':', b'\\' | b'/', ..]) if drive.is_ascii_alphabetic() => 3,
        (Root::Slash, [b'/', ..]) => 1,
        _ => return None,
    };
    Some(start)
}

/// The end of the first `.mp4` in `path` that starts at `from` or later.
fn ending(path: &[u8], from: usize) -> Option<usize> {
    path[from..]
        .windows(ENDING.len())
        .position(|bytes| bytes.eq_ignore_ascii_case(ENDING.as_bytes()))
        .map(|at| from + at + ENDING.len())
}

/// `path` with its names after `start` checked: each one is a name, not a step to somewhere else.
fn clip(path: &str, start: usize, system: Root) -> Option<ClipPath> {
    let (splits, never): (&[char], &[char]) = match system {
        Root::Drive => (&['\\', '/'], &['<', '>', ':', '"', '|', '?', '*']),
        Root::Slash => (&['/'], &[]),
    };
    let names: Vec<_> = path[start..].split(splits).collect();
    let is_one = |name: &&str| {
        !matches!(*name, "" | "." | "..")
            && !name.contains(never)
            && !name.contains(char::is_control)
            // Where a bare path stopped being one and the words after it run on to another.
            && name.trim() == *name
    };
    let name = *names.last()?;
    if !names.iter().all(is_one) || name.len() == ENDING.len() {
        return None;
    }
    let whole = match system {
        // Windows takes a path in this form as it is written: no device names, no `..`, no names
        // cut at a dot.
        Root::Drive => format!(r"\\?\{}:\{}", &path[..1], names.join(r"\")),
        Root::Slash => path.to_owned(),
    };
    Some(ClipPath {
        path: whole.into(),
        name: name.to_owned(),
    })
}

#[cfg(test)]
#[path = "clip_tests.rs"]
mod tests;

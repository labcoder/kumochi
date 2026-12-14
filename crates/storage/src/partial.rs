//! A model partial's one owner, the same type on every platform: the lock is taken once, kept
//! by this value alone and released before the close, and nothing can copy the descriptor.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

#[cfg(test)]
pub(crate) mod conformance;

/// An exclusively locked partial. On macOS a stopped publish is read-only until it's resumed, and
/// the original descriptor keeps the lock even when resume needs a separate writer.
pub struct PartialFile {
    pub(crate) writer: Option<File>,
    pub(crate) lock: Locked,
}

/// The locked descriptor, present until a publish hands it on as the final's handle.
pub(crate) struct Locked(pub(crate) Option<File>);

impl Locked {
    pub(crate) fn file(&self) -> &File {
        self.0
            .as_ref()
            .expect("a lock holds its file until it's released")
    }
}

impl Drop for Locked {
    /// A passive copy shares this lock and can outlive us. If unlock fails, last close releases it.
    fn drop(&mut self) {
        if let Some(file) = &self.0 {
            // shortcut: a failed unlock is dropped and only the last close frees the lock; report it when the three unlock-before-close Drops become one.
            let _ = file.unlock();
        }
    }
}

impl std::fmt::Debug for PartialFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PartialFile")
    }
}

impl PartialFile {
    pub(crate) fn acquire(file: File) -> Result<Self, crate::Untrusted> {
        file.try_lock().map_err(|_| crate::Untrusted::Io)?;
        Ok(Self {
            writer: None,
            lock: Locked(Some(file)),
        })
    }

    pub(crate) fn file(&self) -> &File {
        self.writer.as_ref().unwrap_or_else(|| self.lock.file())
    }

    /// The partial's length in bytes.
    ///
    /// # Errors
    /// Returns the underlying file's metadata error.
    #[expect(
        clippy::len_without_is_empty,
        reason = "a resume reads the length; nothing asks whether a partial is empty"
    )]
    pub fn len(&self) -> io::Result<u64> {
        self.file().metadata().map(|metadata| metadata.len())
    }

    /// Truncates or extends the partial to `len` bytes.
    ///
    /// # Errors
    /// Returns the underlying file's error, as for a partial not yet writable.
    pub fn set_len(&self, len: u64) -> io::Result<()> {
        self.file().set_len(len)
    }

    /// Flushes the partial's bytes and metadata.
    ///
    /// # Errors
    /// Returns the underlying file's flush error.
    pub fn sync_all(&self) -> io::Result<()> {
        self.file().sync_all()
    }
}

/// A publish that was refused, and what it left for the caller to discard.
pub struct PublishRefused {
    /// Why it was refused.
    pub why: crate::Untrusted,
    /// The object the refusal left, held so only it can be discarded.
    pub left: Left,
}

/// What a refused publish left.
pub enum Left {
    /// The partial's owner: nothing was renamed.
    Partial(PartialFile),
    /// A handle to the published final, for a refusal after the rename. Only the Mac builds it.
    Final(File),
}

/// The reason and the kind left, never a path: a `File`'s own Debug names its path.
impl std::fmt::Debug for PublishRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublishRefused")
            .field("why", &self.why)
            .field("left", &self.left)
            .finish()
    }
}

impl std::fmt::Debug for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Partial(_) => "Partial",
            Self::Final(_) => "Final",
        })
    }
}

impl PublishRefused {
    pub(crate) fn partial(why: crate::Untrusted, partial: PartialFile) -> Self {
        Self {
            why,
            left: Left::Partial(partial),
        }
    }
}

impl Read for PartialFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file().read(buf)
    }
}

impl Seek for PartialFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file().seek(pos)
    }
}

impl Write for PartialFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file().flush()
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::{Left, PublishRefused};
    use crate::Untrusted;

    #[test]
    fn a_refusal_prints_its_kinds_and_never_its_file() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let refused = PublishRefused {
            why: Untrusted::Io,
            left: Left::Final(File::open(path).expect("the crate's manifest")),
        };
        assert_eq!(
            format!("{refused:?}"),
            "PublishRefused { why: Io, left: Final }"
        );
    }
}

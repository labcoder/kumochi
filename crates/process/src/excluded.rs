//! Bytes kept out of this process's crash dumps while they're held, in the brain and the shell
//! alike.

use std::collections::TryReserveError;
use std::fmt;
use std::ops::{Deref, DerefMut};

use zeroize::Zeroize;

use crate::DumpExclusion;

/// A fixed-length byte buffer kept out of this process's crash dumps, where the OS allows it, for
/// as long as it holds content. Dropping it wipes the bytes while they're still excluded, then
/// ends the exclusion, then frees them, so its content is never in a dump unexcluded.
pub struct ExcludedBytes {
    bytes: Vec<u8>,
    dump: Option<DumpExclusion>,
}

impl ExcludedBytes {
    /// `len` zero bytes in one exact allocation, excluded before anything is written to them.
    ///
    /// # Errors
    /// The allocation failed.
    pub fn zeroed(len: usize) -> Result<Self, TryReserveError> {
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len)?;
        bytes.resize(len, 0);
        let dump = DumpExclusion::new(bytes.as_ptr(), bytes.capacity());
        Ok(Self { bytes, dump })
    }

    /// Whether the OS took the exclusion: never where it has none, and not when it refuses.
    #[must_use]
    pub fn excluded(&self) -> bool {
        self.dump.is_some()
    }
}

impl Deref for ExcludedBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl DerefMut for ExcludedBytes {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

impl AsRef<[u8]> for ExcludedBytes {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl AsMut<[u8]> for ExcludedBytes {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

impl Drop for ExcludedBytes {
    fn drop(&mut self) {
        self.bytes.as_mut_slice().zeroize();
        if let Some(dump) = self.dump.take() {
            dump.end(&self.bytes);
        }
    }
}

impl fmt::Debug for ExcludedBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExcludedBytes")
            .field("len", &self.bytes.len())
            .field("excluded", &self.excluded())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::ExcludedBytes;

    /// The buffer is zeroed, written through, excluded on Windows only, and wiped before its
    /// exclusion ends: `DumpExclusion::end` asserts the wipe in debug builds. Mutations: end the
    /// exclusion before the wipe, or drop the wipe.
    #[test]
    fn a_written_buffer_is_wiped_while_still_excluded() {
        let mut bytes = ExcludedBytes::zeroed(4096).expect("allocates");
        assert_eq!(*bytes, [0; 4096]);
        bytes[..3].copy_from_slice(b"pic");
        assert_eq!(&bytes[..4], b"pic\0");
        assert_eq!(bytes.excluded(), cfg!(windows));
        assert_eq!(
            format!("{bytes:?}"),
            format!(
                "ExcludedBytes {{ len: 4096, excluded: {}, .. }}",
                cfg!(windows)
            )
        );
        drop(bytes);
    }

    #[test]
    fn an_empty_buffer_is_not_excluded() {
        let bytes = ExcludedBytes::zeroed(0).expect("allocates");
        assert!(bytes.is_empty());
        assert!(!bytes.excluded());
    }
}

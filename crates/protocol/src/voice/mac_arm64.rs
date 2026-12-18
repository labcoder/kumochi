//! Upstream macOS arm64 speech pins and the separate record for final signed bytes.

use std::num::NonZeroU64;

use super::NativeFile;

/// ONNX Runtime from the sherpa-onnx v2.0.1 macOS arm64 shared-library archive.
pub const ORT: NativeFile = NativeFile {
    name: "libonnxruntime.dylib",
    bytes: 28_775_120,
    sha256: "3567d114f7299d559993e536d605a6f46d7bc9d2542004accc80ee9bf5457f0b",
};

/// The sherpa-onnx C API from the same archive.
pub const SHERPA: NativeFile = NativeFile {
    name: "libsherpa-onnx-c-api.dylib",
    bytes: 4_133_440,
    sha256: "c22f53f3c16c077e0ce0f31eca4a6637c86bf842bed67769d6d5a99ebafab340",
};

const MAGIC: &[u8; 8] = b"SPCHLIB1";
const DIGEST_BYTES: usize = 32;
const ENTRY_BYTES: usize = size_of::<u64>() + DIGEST_BYTES;

/// Exact record length, including the versioned header.
pub const RECORD_BYTES: usize = MAGIC.len() + 2 * ENTRY_BYTES;

/// Size and SHA-256 of a dylib after signing, not its upstream pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedFile {
    /// The exact nonzero file size.
    pub bytes: NonZeroU64,
    /// Raw SHA-256 digest, not hex text.
    pub sha256: [u8; DIGEST_BYTES],
}

impl SignedFile {
    fn encode(self) -> [u8; ENTRY_BYTES] {
        let mut entry = [0; ENTRY_BYTES];
        let (bytes, sha256) = entry.split_at_mut(size_of::<u64>());
        bytes.copy_from_slice(&self.bytes.get().to_le_bytes());
        sha256.copy_from_slice(&self.sha256);
        entry
    }

    fn decode(entry: &[u8; ENTRY_BYTES]) -> Option<Self> {
        let (bytes, sha256) = entry.split_first_chunk()?;
        Some(Self {
            bytes: NonZeroU64::new(u64::from_le_bytes(*bytes))?,
            sha256: sha256.try_into().ok()?,
        })
    }
}

/// Two fixed slots, ORT first and sherpa second. There are no names or paths in the record.
/// The codec checks format only; the caller must authenticate the bundle and verify the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedLibraries {
    /// Final pin for [`ORT`].
    pub ort: SignedFile,
    /// Final pin for [`SHERPA`].
    pub sherpa: SignedFile,
}

impl SignedLibraries {
    /// Encodes the versioned header, then each file's little-endian size and raw digest.
    #[must_use]
    pub fn encode(self) -> [u8; RECORD_BYTES] {
        let mut record = [0; RECORD_BYTES];
        let (header, entries) = record.split_at_mut(MAGIC.len());
        let (ort, sherpa) = entries.split_at_mut(ENTRY_BYTES);
        header.copy_from_slice(MAGIC);
        ort.copy_from_slice(&self.ort.encode());
        sherpa.copy_from_slice(&self.sherpa.encode());
        record
    }

    /// Reads exactly one record. Rejects the wrong header, wrong length, and zero file sizes.
    #[must_use]
    pub fn decode(record: &[u8]) -> Option<Self> {
        let entries = record.strip_prefix(MAGIC)?;
        let ([ort, sherpa], []) = entries.as_chunks() else {
            return None;
        };
        Some(Self {
            ort: SignedFile::decode(ort)?,
            sherpa: SignedFile::decode(sherpa)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORD: &[u8] = b"SPCHLIB1\
        \x08\x07\x06\x05\x04\x03\x02\x01OOOOOOOOOOOOOOOOOOOOOOOOOOOOOOOO\
        \x98\x87\x76\x65\x54\x43\x32\x21SSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSS";

    #[test]
    fn signed_record_has_two_ordered_final_pins() {
        let pins = SignedLibraries {
            ort: SignedFile {
                bytes: NonZeroU64::new(0x0102_0304_0506_0708).unwrap(),
                sha256: [b'O'; 32],
            },
            sherpa: SignedFile {
                bytes: NonZeroU64::new(0x2132_4354_6576_8798).unwrap(),
                sha256: [b'S'; 32],
            },
        };
        assert_eq!(pins.encode().as_slice(), RECORD);
        assert_eq!(SignedLibraries::decode(RECORD), Some(pins));
    }

    #[test]
    fn signed_record_refuses_missing_or_extra_bytes() {
        for len in 0..RECORD.len() {
            assert_eq!(SignedLibraries::decode(&RECORD[..len]), None, "{len}");
        }
        let mut extra = RECORD.to_vec();
        extra.push(0);
        assert_eq!(SignedLibraries::decode(&extra), None);
        let duplicate = [RECORD, &RECORD[8..48]].concat();
        assert_eq!(SignedLibraries::decode(&duplicate), None);
    }

    #[test]
    fn signed_record_refuses_the_wrong_version_or_a_zero_size() {
        let mut invalid = RECORD.to_vec();
        invalid[7] = b'2';
        assert_eq!(SignedLibraries::decode(&invalid), None);
        for offset in [8, 48] {
            let mut invalid = RECORD.to_vec();
            invalid[offset..offset + 8].fill(0);
            assert_eq!(SignedLibraries::decode(&invalid), None);
        }
    }
}

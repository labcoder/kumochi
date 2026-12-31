//! The update answer: the one signed file a copy fetches to learn of a newer version and of the
//! reviewed Claude models (`docs/development/updates.md`). Data and rules only: the caller
//! brings the bytes and the two signature checks.

use std::collections::BTreeMap;

pub use semver::Version;
use serde::de::{Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::constants::ProductIdentity;

/// The largest answer a copy reads, its signature line included. The format's own bound, which
/// the signer keeps too, so it isn't a tuning key.
pub const MAX_BYTES: usize = 64 * 1024;

/// Goes before the body in what is signed, so a signature over an answer is valid as nothing else.
/// The number names the format: 2 is the one with two signatures.
const CONTEXT: &[u8] = b"kumochi-update-2\0";

/// An update key's two public halves, as `ProductIdentity::update_keys` lists them. They fail for
/// different reasons: Ed25519 rests on a curve, SLH-DSA on SHA-256 alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublicKey {
    /// The Ed25519 public key.
    pub ed25519: [u8; 32],
    /// The SLH-DSA-SHA2-128f public key (FIPS 205).
    pub slh_dsa: [u8; 32],
}

/// An Ed25519 signature.
pub type Ed25519Signature = [u8; 64];

/// An SLH-DSA-SHA2-128f signature.
pub type SlhDsaSignature = [u8; 17_088];

/// What a signed answer says. A later release may add fields and never changes one, since every
/// installed copy keeps reading the same address: an unknown field is ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The edition it is for: its `ProductIdentity::display_name`.
    pub product: String,
    /// Counts up with every answer published, also when only the model list changed.
    pub serial: u64,
    /// The newest release.
    pub version: Version,
    /// The page that says what changed.
    pub notes: String,
    /// What to download, by system: `windows-x86_64`, `macos-aarch64`.
    #[serde(deserialize_with = "one_file_a_system")]
    pub files: BTreeMap<String, File>,
    /// The exact Claude model IDs reviewed for this request format.
    pub claude_models: Vec<String>,
}

/// One system's download.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// Where it is.
    pub url: String,
    /// Its exact size in bytes.
    pub size: u64,
    /// Its SHA-256, lowercase hex.
    pub sha256: String,
}

/// A system listed twice is refused, so no two readers can differ on which file it names.
fn one_file_a_system<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, File>, D::Error> {
    struct Systems;
    impl<'de> Visitor<'de> for Systems {
        type Value = BTreeMap<String, File>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("one file for each system")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut files = BTreeMap::new();
            while let Some((system, file)) = map.next_entry::<String, File>()? {
                if files.insert(system, file).is_some() {
                    return Err(A::Error::custom("a system is listed twice"));
                }
            }
            Ok(files)
        }
    }
    deserializer.deserialize_map(Systems)
}

/// Why an answer was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// More than [`MAX_BYTES`].
    #[error("the update answer is too large")]
    TooLarge,
    /// No first line holding both signatures.
    #[error("the update answer has no signature line")]
    Unsigned,
    /// None of this edition's keys made both signatures.
    #[error("no update key of this edition signed the answer")]
    Signature,
    /// Signed, but not an answer.
    #[error("the signed update answer can't be read")]
    Malformed,
    /// Signed for another edition.
    #[error("the update answer is for another edition")]
    Product,
    /// Its serial is below one this profile already accepted.
    #[error("the update answer is older than one already accepted")]
    Replayed,
}

impl Answer {
    /// Reads the answer in `file` for `identity`, whose profile has accepted answers up to serial
    /// `accepted`. Nothing of the body is read before `ed25519` and `slh_dsa` have both said
    /// that one of the edition's keys signed it, each for its own half of that key and its own
    /// signature, so what this returns is genuine, for this edition and not a replay. An
    /// `Answer` made any other way proves nothing: a copy acts only on one this returned.
    ///
    /// # Errors
    /// The first [`Refusal`] that applies, in the order it lists them.
    pub fn open(
        file: &[u8],
        identity: &ProductIdentity,
        accepted: u64,
        ed25519: impl Fn(&[u8; 32], &[u8], &Ed25519Signature) -> bool,
        slh_dsa: impl Fn(&[u8; 32], &[u8], &SlhDsaSignature) -> bool,
    ) -> Result<Self, Refusal> {
        if file.len() > MAX_BYTES {
            return Err(Refusal::TooLarge);
        }
        let newline = file.iter().position(|&byte| byte == b'\n');
        let (line, body) = newline
            .map(|at| (&file[..at], &file[at + 1..]))
            .ok_or(Refusal::Unsigned)?;
        let (first, second) = line
            .split_at_checked(2 * size_of::<Ed25519Signature>())
            .ok_or(Refusal::Unsigned)?;
        let first: Ed25519Signature = unhex(first).ok_or(Refusal::Unsigned)?;
        let second: SlhDsaSignature = unhex(second).ok_or(Refusal::Unsigned)?;
        let message = signed(body);
        // One key made both: a signature by one key's half beside one by another's is no answer.
        let genuine = identity.update_keys.iter().any(|key| {
            ed25519(&key.ed25519, &message, &first) && slh_dsa(&key.slh_dsa, &message, &second)
        });
        if !genuine {
            return Err(Refusal::Signature);
        }
        let answer: Self = serde_json::from_slice(body).map_err(|_| Refusal::Malformed)?;
        let hashes = answer
            .files
            .values()
            .all(|file| unhex::<32>(file.sha256.as_bytes()).is_some());
        if !hashes {
            return Err(Refusal::Malformed);
        }
        if answer.product != identity.display_name {
            return Err(Refusal::Product);
        }
        if answer.serial < accepted {
            return Err(Refusal::Replayed);
        }
        Ok(answer)
    }

    /// The download for a copy running `running` on `system`: none unless this answer's version
    /// is higher and lists that system. Build metadata (`+…`) makes no version higher, as in
    /// `SemVer`.
    #[must_use]
    pub fn newer(&self, running: &Version, system: &str) -> Option<&File> {
        let higher = self.version.cmp_precedence(running).is_gt();
        self.files.get(system).filter(|_| higher)
    }
}

/// Who asks the brain to install the newer version a profile holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    /// The shell, as its first act at a start: only with the switch on.
    Start,
    /// The person, with Restart to update: the switch isn't asked.
    Pressed,
}

impl Install {
    /// What the shell gives the brain to ask this.
    #[must_use]
    pub const fn args(self) -> &'static [&'static str] {
        use crate::constants::{UPDATE_INSTALL_ARG, UPDATE_INSTALL_NOW};

        match self {
            Self::Start => &[UPDATE_INSTALL_ARG],
            Self::Pressed => &[UPDATE_INSTALL_ARG, UPDATE_INSTALL_NOW],
        }
    }
}

/// The bytes a key signs for `body`.
#[must_use]
pub fn signed(body: &[u8]) -> Vec<u8> {
    [CONTEXT, body].concat()
}

/// The file a copy fetches: both signatures as one line of lowercase hex, the Ed25519 one
/// first, a newline, then `body`. One line, so whatever reads a body skips exactly one.
#[must_use]
pub fn seal(ed25519: &Ed25519Signature, slh_dsa: &SlhDsaSignature, body: &[u8]) -> Vec<u8> {
    let line: Vec<u8> = ed25519
        .iter()
        .chain(slh_dsa)
        .flat_map(|byte| [byte >> 4, byte & 15])
        .map(|nibble| b"0123456789abcdef"[usize::from(nibble)])
        .collect();
    [&line, b"\n".as_slice(), body].concat()
}

/// `N` bytes from exactly `2 * N` lowercase hex digits. Const, so a key in `constants.rs` is
/// written as the text a key tool prints.
#[must_use]
pub const fn unhex<const N: usize>(text: &[u8]) -> Option<[u8; N]> {
    const fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    if text.len() != 2 * N {
        return None;
    }
    let mut bytes = [0; N];
    let mut at = 0;
    while at < N {
        let (Some(high), Some(low)) = (digit(text[2 * at]), digit(text[2 * at + 1])) else {
            return None;
        };
        bytes[at] = high << 4 | low;
        at += 1;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests;

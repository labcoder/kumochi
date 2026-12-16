//! Dormant layout of one private Anthropic submission. This is neither a control message nor
//! transport protection. The endpoints own and wipe the guarded buffers on every exit.

use std::fmt;

use crate::Secret;
use crate::message::{ANTHROPIC_KEY_BYTES, IssueSession, KeyRejection, validate_anthropic_key};

const PURPOSE: &[u8; 8] = b"ANTHSUB\x01";
const PREFIX: usize = 41;
const KEY_START: usize = 48;

/// Exact body size, excluding any transport length prefix.
pub const BODY_LEN: usize = 2096;
const _: () = assert!(
    KEY_START + *ANTHROPIC_KEY_BYTES.end() == BODY_LEN,
    "a new key limit requires a layout review"
);

/// The private frame on the wire: a control frame's length header, then the body. The shell
/// keeps the whole frame in one guarded buffer, so it goes out in one write with no copy.
pub const FRAME_LEN: usize = crate::frame::HEADER_LEN + BODY_LEN;
const DRAFT_START: usize = crate::frame::HEADER_LEN + KEY_START;

/// Where a typed draft goes before [`Binding::pack_draft`]: the frame's key bytes.
pub fn draft_region(frame: &mut [u8; FRAME_LEN]) -> &mut [u8] {
    &mut frame[DRAFT_START..]
}

/// Expected metadata from the admitted slot, never learned from the incoming body.
pub struct Binding([u8; PREFIX]);

/// A canonical key borrowed from the caller's guarded body, not a provider verification.
///
/// ```compile_fail
/// use kumochi_protocol::key_submission::Key;
/// fn duplicate(key: Key<'_>) { let _copy = key.clone(); }
/// ```
///
/// ```compile_fail
/// use kumochi_protocol::key_submission::Key;
/// fn serialize(key: Key<'_>) { let _bytes = postcard::to_allocvec(&key); }
/// ```
pub struct Key<'a>(Secret<&'a str>);

/// A content-free refusal.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The body does not carry the complete expected binding.
    #[error("wrong key submission binding")]
    WrongBinding,
    /// Invalid local metadata, or a malformed layout under the expected binding.
    #[error("invalid key submission")]
    Invalid,
    /// The candidate failed local key validation.
    #[error("key rejected")]
    Rejected(KeyRejection),
}

impl Binding {
    /// Bind the negotiated wire session (not a local connection counter), request and
    /// expected saved revision. `None` targets a missing key.
    ///
    /// # Errors
    /// Rejects zero epochs, requests and present revisions.
    pub fn new(session: IssueSession, request: u64, revision: Option<u64>) -> Result<Self, Error> {
        if session.epoch == 0 || request == 0 || revision == Some(0) {
            return Err(Error::Invalid);
        }
        let mut prefix = [0; PREFIX];
        prefix[..8].copy_from_slice(PURPOSE);
        prefix[8..16].copy_from_slice(&session.incarnation.0.to_le_bytes());
        prefix[16..24].copy_from_slice(&session.epoch.to_le_bytes());
        prefix[24..32].copy_from_slice(&request.to_le_bytes());
        prefix[32] = u8::from(revision.is_some());
        prefix[33..].copy_from_slice(&revision.unwrap_or_default().to_le_bytes());
        Ok(Self(prefix))
    }

    /// Fill a guarded body directly, including all reserved and padding bytes.
    ///
    /// # Errors
    /// Refuses noncanonical or invalid keys, leaving the destination empty of key material.
    pub fn pack(&self, key: &str, body: &mut [u8; BODY_LEN]) -> Result<(), Error> {
        body.fill(0);
        canonical(key)?;
        let len = u16::try_from(key.len()).map_err(|_| Error::Invalid)?;
        body[..PREFIX].copy_from_slice(&self.0);
        body[PREFIX..PREFIX + 2].copy_from_slice(&len.to_le_bytes());
        body[KEY_START..KEY_START + key.len()].copy_from_slice(key.as_bytes());
        Ok(())
    }

    /// Turn the `written` draft bytes in [`draft_region`] into a complete frame in place: trim
    /// them as [`validate_anthropic_key`] does, then write the length header, binding and key
    /// length, and zero everything else.
    ///
    /// # Errors
    /// Refuses a draft that is too long, not UTF-8 or not a valid key, leaving the frame zeroed.
    pub fn pack_draft(&self, frame: &mut [u8; FRAME_LEN], written: usize) -> Result<(), Error> {
        let packed = self.pack_in_place(frame, written);
        if packed.is_err() {
            frame.fill(0);
        }
        packed
    }

    fn pack_in_place(&self, frame: &mut [u8; FRAME_LEN], written: usize) -> Result<(), Error> {
        let draft = draft_region(frame).get(..written).ok_or(Error::Invalid)?;
        let text = std::str::from_utf8(draft).map_err(|_| Error::Rejected(KeyRejection::Format))?;
        let key = validate_anthropic_key(text).map_err(Error::Rejected)?;
        canonical(key)?;
        let start = DRAFT_START + text.len() - text.trim_start().len();
        let len = key.len();
        let wire_len = u16::try_from(len).map_err(|_| Error::Invalid)?;
        frame.copy_within(start..start + len, DRAFT_START);
        frame[DRAFT_START + len..].fill(0);
        let header = u32::try_from(BODY_LEN).map_err(|_| Error::Invalid)?;
        frame[..crate::frame::HEADER_LEN].copy_from_slice(&header.to_le_bytes());
        let body = &mut frame[crate::frame::HEADER_LEN..DRAFT_START];
        body[..PREFIX].copy_from_slice(&self.0);
        body[PREFIX..PREFIX + 2].copy_from_slice(&wire_len.to_le_bytes());
        body[PREFIX + 2..].fill(0);
        Ok(())
    }

    /// Check a complete, already opened body against this slot before lending its key.
    ///
    /// # Errors
    /// Only [`Error::WrongBinding`] leaves the slot unaddressed. Once the binding
    /// matches, even a malformed layout or rejected key consumes that delivery.
    pub fn check<'a>(&self, body: &'a [u8]) -> Result<Key<'a>, Error> {
        if !body.starts_with(&self.0) {
            return Err(Error::WrongBinding);
        }
        let body: &[u8; BODY_LEN] = body.try_into().map_err(|_| Error::Invalid)?;
        if body[PREFIX + 2..KEY_START] != [0; 5] {
            return Err(Error::Invalid);
        }
        let len = usize::from(u16::from_le_bytes([body[PREFIX], body[PREFIX + 1]]));
        if !ANTHROPIC_KEY_BYTES.contains(&len) || body[KEY_START + len..].iter().any(|&b| b != 0) {
            return Err(Error::Invalid);
        }
        let key = std::str::from_utf8(&body[KEY_START..KEY_START + len])
            .map_err(|_| Error::Rejected(KeyRejection::Format))?;
        canonical(key)?;
        Ok(Key(Secret::new(key)))
    }
}

fn canonical(key: &str) -> Result<(), Error> {
    if !ANTHROPIC_KEY_BYTES.contains(&key.len())
        || validate_anthropic_key(key).map_err(Error::Rejected)?.len() != key.len()
    {
        return Err(Error::Rejected(KeyRejection::Format));
    }
    Ok(())
}

impl Key<'_> {
    /// Borrow only at the credential boundary.
    pub fn expose(&self) -> &str {
        self.0.expose()
    }
}

impl fmt::Debug for Key<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(***)")
    }
}

impl fmt::Debug for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Binding(***)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Incarnation;

    const SESSION: IssueSession = IssueSession {
        incarnation: Incarnation(0x0807_0605_0403_0201),
        epoch: 0x100f_0e0d_0c0b_0a09,
    };
    const REQUEST: u64 = 0x1817_1615_1413_1211;
    const REVISION: u64 = 0x201f_1e1d_1c1b_1a19;
    const MIN: &str = "sk-ant-api123456";

    fn binding() -> Binding {
        Binding::new(SESSION, REQUEST, Some(REVISION)).unwrap()
    }

    #[test]
    fn fixed_layout_borrows_the_exact_key_and_clears_reused_storage() {
        let slot = binding();
        let mut body = [0xff; 2096];
        let max = format!("sk-ant-svc-{}", "x".repeat(2037));
        slot.pack(&max, &mut body).unwrap();
        assert_eq!(&body[..8], b"ANTHSUB\x01");
        assert_eq!(&body[8..32], &(1_u8..=24).collect::<Vec<_>>());
        assert_eq!(&body[32..41], &[1, 25, 26, 27, 28, 29, 30, 31, 32]);
        assert_eq!(&body[41..48], &[0, 8, 0, 0, 0, 0, 0]);
        let key = slot.check(&body).unwrap();
        assert!(std::ptr::eq(key.expose().as_ptr(), body[48..].as_ptr()));
        let unchanged = key.expose() == max;
        assert!(unchanged);

        let missing = Binding::new(SESSION, REQUEST, None).unwrap();
        missing.pack(MIN, &mut body).unwrap();
        assert_eq!(
            &body[32..48],
            &[0, 0, 0, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 0, 0, 0]
        );
        let key = missing.check(&body).unwrap();
        assert!(std::ptr::eq(key.expose().as_ptr(), body[48..].as_ptr()));
        let exact = key.expose() == MIN && body[64..].iter().all(|&b| b == 0);
        assert!(exact);
    }

    #[test]
    fn only_the_expected_wire_session_request_and_target_match() {
        let mut body = [0; BODY_LEN];
        binding().pack(MIN, &mut body).unwrap();
        let changed_brain = IssueSession {
            incarnation: Incarnation(0),
            ..SESSION
        };
        let changed_epoch = IssueSession {
            epoch: 1,
            ..SESSION
        };
        for other in [
            Binding::new(changed_brain, REQUEST, Some(REVISION)),
            Binding::new(changed_epoch, REQUEST, Some(REVISION)),
            Binding::new(SESSION, REQUEST + 1, Some(REVISION)),
            Binding::new(SESSION, REQUEST, Some(REVISION - 1)),
            Binding::new(SESSION, REQUEST, None),
        ] {
            assert_eq!(
                other.unwrap().check(&body).unwrap_err(),
                Error::WrongBinding
            );
        }
        for invalid in [
            Binding::new(
                IssueSession {
                    epoch: 0,
                    ..SESSION
                },
                REQUEST,
                None,
            ),
            Binding::new(SESSION, 0, None),
            Binding::new(SESSION, REQUEST, Some(0)),
        ] {
            assert_eq!(invalid.unwrap_err(), Error::Invalid);
        }
    }

    #[test]
    fn malformed_size_version_target_and_nonzero_padding_are_refused() {
        let slot = binding();
        let mut body = [0; BODY_LEN];
        slot.pack(MIN, &mut body).unwrap();
        for len in [0, 7, 40] {
            assert_eq!(slot.check(&body[..len]).unwrap_err(), Error::WrongBinding);
        }
        for len in [41, 42, 47, 48, 64, 2095] {
            assert_eq!(slot.check(&body[..len]).unwrap_err(), Error::Invalid);
        }
        let mut extra = [0; BODY_LEN + 1];
        extra[..BODY_LEN].copy_from_slice(&body);
        assert_eq!(slot.check(&extra).unwrap_err(), Error::Invalid);
        extra[40] ^= 0xff;
        assert_eq!(slot.check(&extra).unwrap_err(), Error::WrongBinding);
        for index in 0..41 {
            body[index] ^= 0xff;
            assert_eq!(slot.check(&body).unwrap_err(), Error::WrongBinding);
            body[index] ^= 0xff;
        }
        for index in (43..48).chain([64, 2095]) {
            body[index] ^= 0xff;
            assert_eq!(slot.check(&body).unwrap_err(), Error::Invalid);
            body[index] ^= 0xff;
        }
        for len in [0_u16, 15, 2049, u16::MAX] {
            body[41..43].copy_from_slice(&len.to_le_bytes());
            assert_eq!(slot.check(&body).unwrap_err(), Error::Invalid);
        }
    }

    #[test]
    fn neither_direction_trims_or_accepts_locally_rejected_text() {
        let slot = binding();
        let mut body = [0; BODY_LEN];
        for (text, reason) in [
            (" sk-ant-api123456", KeyRejection::Format),
            ("sk-ant-api123456\u{a0}", KeyRejection::Format),
            ("sk-ant-api123456\n", KeyRejection::Format),
            ("sk-ant-api12\0xyz", KeyRejection::Format),
            ("sk-ant-api fake key", KeyRejection::Format),
            ("sk-ant-admin-fake-key", KeyRejection::AdminKey),
            ("sk-ant-oat-fake-token", KeyRejection::SubscriptionToken),
        ] {
            slot.pack(MIN, &mut body).unwrap();
            assert_eq!(slot.pack(text, &mut body), Err(Error::Rejected(reason)));
            assert!(body.iter().all(|&b| b == 0));
            slot.pack(MIN, &mut body).unwrap();
            body[41..43].copy_from_slice(&u16::try_from(text.len()).unwrap().to_le_bytes());
            body[48..48 + text.len()].copy_from_slice(text.as_bytes());
            assert_eq!(slot.check(&body).unwrap_err(), Error::Rejected(reason));
        }
        let input = format!("sk-ant-api{}", "x".repeat(2039));
        for len in [0, 15, 2049] {
            assert_eq!(
                slot.pack(&input[..len], &mut body),
                Err(Error::Rejected(KeyRejection::Format))
            );
        }
        slot.pack(MIN, &mut body).unwrap();
        body[63] = 0xff;
        assert_eq!(
            slot.check(&body).unwrap_err(),
            Error::Rejected(KeyRejection::Format)
        );
    }

    fn drafted(text: &[u8]) -> [u8; FRAME_LEN] {
        let mut frame = [0xff; FRAME_LEN];
        draft_region(&mut frame)[..text.len()].copy_from_slice(text);
        frame
    }

    #[test]
    fn a_draft_packs_trimmed_into_one_contiguous_frame() {
        assert_eq!(FRAME_LEN, 2100);
        let typed = b" \t sk-ant-api123456\r\n";
        let mut frame = drafted(typed);
        binding().pack_draft(&mut frame, typed.len()).unwrap();
        assert_eq!(&frame[..4], &[0x30, 0x08, 0, 0]);
        let mut expected = [0; BODY_LEN];
        binding().pack(MIN, &mut expected).unwrap();
        assert_eq!(&frame[4..], &expected[..]);
        let key = binding().check(&frame[4..]).unwrap();
        let exact = key.expose() == MIN;
        assert!(exact);

        let max = format!("sk-ant-svc-{}", "x".repeat(2037));
        let mut frame = drafted(max.as_bytes());
        binding().pack_draft(&mut frame, 2048).unwrap();
        binding().pack(&max, &mut expected).unwrap();
        assert_eq!(&frame[4..], &expected[..]);
    }

    #[test]
    fn a_refused_draft_leaves_the_whole_frame_zero() {
        let long = format!("sk-ant-api{}", "x".repeat(2039));
        for (text, written, error) in [
            (&b""[..], 0, Error::Rejected(KeyRejection::Format)),
            (b"   \n", 4, Error::Rejected(KeyRejection::Format)),
            (
                b"sk-ant-api12345",
                15,
                Error::Rejected(KeyRejection::Format),
            ),
            (
                b"sk-ant-api123456\xff",
                17,
                Error::Rejected(KeyRejection::Format),
            ),
            (
                b"sk-ant-oat-fake-token",
                21,
                Error::Rejected(KeyRejection::SubscriptionToken),
            ),
            (
                b"sk-ant-admin-fake-key",
                21,
                Error::Rejected(KeyRejection::AdminKey),
            ),
            (&long.as_bytes()[..2048], 2049, Error::Invalid),
            (&long.as_bytes()[..2048], usize::MAX, Error::Invalid),
        ] {
            let mut frame = drafted(text);
            assert_eq!(binding().pack_draft(&mut frame, written), Err(error));
            assert!(frame.iter().all(|&b| b == 0), "{written}");
        }
    }

    #[test]
    fn a_packed_frame_never_reads_as_a_control_message() {
        use crate::frame::{self, Pipe};
        use crate::message::ControlToBrain;

        let mut frame = drafted(MIN.as_bytes());
        binding().pack_draft(&mut frame, MIN.len()).unwrap();
        assert_eq!(frame[4], b'A');
        assert!(postcard::from_bytes::<ControlToBrain>(&frame[4..]).is_err());
        assert!(frame::read::<ControlToBrain>(&mut &frame[..], Pipe::Control).is_err());
    }

    #[test]
    fn diagnostics_never_include_key_text_or_bytes() {
        let slot = binding();
        let mut body = [0; BODY_LEN];
        let sentinel = "sk-ant-usr-synthetic-marker";
        slot.pack(sentinel, &mut body).unwrap();
        let success = format!("{slot:?} {:?}", slot.check(&body));
        let error = slot.pack(&format!(" {sentinel}"), &mut body).unwrap_err();
        let refused = format!("{error:?} {error}");
        let redacted = success == "Binding(***) Ok(Key(***))";
        assert!(redacted);
        for rendered in [success, refused] {
            assert!(!rendered.contains(sentinel));
            assert!(!rendered.contains(&format!("{:?}", sentinel.as_bytes())));
        }
    }
}

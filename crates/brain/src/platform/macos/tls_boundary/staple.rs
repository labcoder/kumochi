//! Authenticates a Must-Staple leaf's OCSP staple (RFC 6960) against the issuer `SecTrust` built.
//! Pure parsing and signature checks: no I/O, no state, and every unhandled form refuses.

use ring::digest::{self, Algorithm, SHA1_FOR_LEGACY_USE_ONLY, SHA256};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, UnixTime};
use x509_parser::certificate::X509Certificate;
use x509_parser::der_parser::oid;
use x509_parser::extensions::{ExtendedKeyUsage, ParsedExtension};

const MAX_STAPLE: usize = 16 * 1024;
const SKEW: u64 = 5 * 60;
const MAX_WINDOW: u64 = 10 * 24 * 60 * 60;

const SEQUENCE: u8 = 0x30;
const OID: u8 = 0x06;
const NULL: u8 = 0x05;
const BOOLEAN: u8 = 0x01;
const INTEGER: u8 = 0x02;
const ENUMERATED: u8 = 0x0A;
const OCTET_STRING: u8 = 0x04;
const BIT_STRING: u8 = 0x03;
const GENERALIZED_TIME: u8 = 0x18;
const EXPLICIT_0: u8 = 0xA0;
const EXPLICIT_1: u8 = 0xA1;
const EXPLICIT_2: u8 = 0xA2;
const GOOD: u8 = 0x80;
const REVOKED: u8 = 0xA1;
const UNKNOWN: u8 = 0x82;

/// id-pkix-ocsp-basic, 1.3.6.1.5.5.7.48.1.1.
const BASIC: &[u8] = &[0x2B, 0x06, 0x01, 0x05, 0x05, 0x07, 0x30, 0x01, 0x01];
/// SHA-1, 1.3.14.3.2.26.
const ID_SHA1: &[u8] = &[0x2B, 0x0E, 0x03, 0x02, 0x1A];
/// SHA-256, 2.16.840.1.101.3.4.2.1.
const ID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Good,
    Revoked,
}

/// The staple can't vouch for the leaf. It carries no detail, so nothing about the staple leaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Refused;

/// The leaf's status from `staple`, accepted only when `issuer` (the evaluated chain's second
/// certificate) or a responder it delegated signed it, it names exactly this leaf, and it is
/// current at `now`.
pub(super) fn check(
    staple: &[u8],
    leaf: &CertificateDer<'_>,
    issuer: &[u8],
    now: UnixTime,
    algorithms: &WebPkiSupportedAlgorithms,
) -> Result<Status, Refused> {
    if staple.len() > MAX_STAPLE {
        return Err(Refused);
    }
    let leaf = certificate(leaf)?;
    let issuer = certificate(issuer)?;
    let issuer_key = key_bits(issuer.public_key().raw)?;
    let now = now.as_secs();

    let mut outer = Der::whole(staple, SEQUENCE)?;
    if outer.read(ENUMERATED)? != [0] {
        return Err(Refused);
    }
    let mut bytes = Der::new(outer.read(EXPLICIT_0)?).sequence()?;
    outer.end()?;
    if bytes.read(OID)? != BASIC {
        return Err(Refused);
    }
    let basic = bytes.read(OCTET_STRING)?;
    bytes.end()?;

    let mut basic = Der::whole(basic, SEQUENCE)?;
    let (tbs, data) = basic.read_tlv(SEQUENCE)?;
    let algorithm = basic.read(SEQUENCE)?;
    let signature = bits(basic.read(BIT_STRING)?)?;
    let certs = basic.optional(EXPLICIT_0)?;
    basic.end()?;

    let mut data = Der::new(data);
    let responder = match data.peek() {
        Some(EXPLICIT_1) => Responder::Name(Der::whole_tlv(data.read(EXPLICIT_1)?, SEQUENCE)?),
        Some(EXPLICIT_2) => {
            Responder::Key(Der::whole(data.read(EXPLICIT_2)?, OCTET_STRING)?.rest())
        }
        _ => return Err(Refused),
    };
    let produced = generalized(data.read(GENERALIZED_TIME)?)?;
    let responses = data.read(SEQUENCE)?;
    no_critical(data.optional(EXPLICIT_1)?)?;
    data.end()?;

    // The issuer's name as its own certificate encodes it, or as the leaf's issuer field does:
    // SecTrust chained the two, and only the issuer's key can sign for either.
    let issuer_names = [issuer.subject().as_raw(), leaf.issuer().as_raw()];
    let delegate;
    let signer = if issuer_names
        .iter()
        .any(|name| responder.names(name, issuer_key))
    {
        &issuer
    } else {
        delegate = delegated(certs, &responder, &issuer_names, &issuer, now, algorithms)?;
        &delegate
    };
    verify(
        algorithms,
        signer.public_key().raw,
        tbs,
        algorithm,
        signature,
    )?;

    let single = single_response(responses, &leaf, issuer_key)?;
    let next = single.next.ok_or(Refused)?;
    if produced > now + SKEW
        || single.this > now + SKEW
        || now >= next
        || single.this >= next
        || next - single.this > MAX_WINDOW
    {
        return Err(Refused);
    }
    single.status.ok_or(Refused)
}

enum Responder<'a> {
    /// The full DER of the responder's Name.
    Name(&'a [u8]),
    /// SHA-1 of the responder's subjectPublicKey bits.
    Key(&'a [u8]),
}

impl Responder<'_> {
    /// Whether this ID names the certificate with `subject` and subjectPublicKey bits `key`.
    fn names(&self, subject: &[u8], key: &[u8]) -> bool {
        match self {
            Self::Name(name) => *name == subject,
            Self::Key(hash) => *hash == digest::digest(&SHA1_FOR_LEGACY_USE_ONLY, key).as_ref(),
        }
    }
}

/// The one certificate in `certs` the responder ID names, if the issuer delegated OCSP signing
/// to it: an end entity the issuer signed, current, with `digitalSignature` if it states key
/// usage, `OCSPSigning` as its only purpose, and no other critical extension. Its issuer field
/// must be one of `issuer_names`.
fn delegated<'a>(
    certs: Option<&'a [u8]>,
    responder: &Responder<'_>,
    issuer_names: &[&[u8]],
    issuer: &X509Certificate<'_>,
    now: u64,
    algorithms: &WebPkiSupportedAlgorithms,
) -> Result<X509Certificate<'a>, Refused> {
    let mut list = Der::whole(certs.ok_or(Refused)?, SEQUENCE)?;
    let mut found = None;
    while !list.is_empty() {
        let (der, _) = list.read_tlv(SEQUENCE)?;
        let cert = certificate(der)?;
        if responder.names(cert.subject().as_raw(), key_bits(cert.public_key().raw)?) {
            if found.is_some() {
                return Err(Refused);
            }
            found = Some((der, cert));
        }
    }
    let (der, cert) = found.ok_or(Refused)?;
    let current = u64::try_from(cert.validity().not_before.timestamp())
        .is_ok_and(|from| from <= now)
        && u64::try_from(cert.validity().not_after.timestamp()).is_ok_and(|to| now <= to);
    if !issuer_names.contains(&cert.issuer().as_raw()) || !current {
        return Err(Refused);
    }
    // x509-parser reads a handled extension that didn't parse as absent, so each one must parse.
    let handled = [oid!(2.5.29.19), oid!(2.5.29.15), oid!(2.5.29.37)];
    let mut ocsp = false;
    for extension in cert.extensions() {
        let allowed = match extension.parsed_extension() {
            ParsedExtension::BasicConstraints(constraints) => !constraints.ca,
            ParsedExtension::KeyUsage(usage) => usage.digital_signature(),
            ParsedExtension::ExtendedKeyUsage(usage) => {
                ocsp = sole_ocsp_signing(usage);
                ocsp
            }
            _ => !extension.critical && !handled.contains(&extension.oid),
        };
        if !allowed {
            return Err(Refused);
        }
    }
    if !ocsp {
        return Err(Refused);
    }
    let mut signed = Der::whole(der, SEQUENCE)?;
    let (tbs, fields) = signed.read_tlv(SEQUENCE)?;
    let algorithm = signed.read(SEQUENCE)?;
    let signature = bits(signed.read(BIT_STRING)?)?;
    signed.end()?;
    let mut fields = Der::new(fields);
    fields.optional(EXPLICIT_0)?;
    fields.read(INTEGER)?;
    if fields.read(SEQUENCE)? != algorithm {
        return Err(Refused);
    }
    verify(
        algorithms,
        issuer.public_key().raw,
        tbs,
        algorithm,
        signature,
    )?;
    Ok(cert)
}

struct Single {
    status: Option<Status>,
    this: u64,
    next: Option<u64>,
}

/// The one response whose `CertID` is this leaf's under this issuer: the name hash covers the
/// leaf's issuer field as encoded (RFC 6960 §4.1.1), the key hash the issuer's key. Every response
/// must parse, use a known hash and carry no critical extension; none or several matches refuse.
fn single_response(
    responses: &[u8],
    leaf: &X509Certificate<'_>,
    issuer_key: &[u8],
) -> Result<Single, Refused> {
    let mut responses = Der::new(responses);
    let mut found = None;
    while !responses.is_empty() {
        let mut single = Der::new(responses.read(SEQUENCE)?);
        let mut id = Der::new(single.read(SEQUENCE)?);
        let hash = hash_algorithm(id.read(SEQUENCE)?)?;
        let name = id.read(OCTET_STRING)?;
        let key = id.read(OCTET_STRING)?;
        let serial = id.read(INTEGER)?;
        id.end()?;
        let status = match single.peek() {
            Some(GOOD) => empty(single.read(GOOD)?).map(|()| Some(Status::Good))?,
            Some(REVOKED) => {
                let mut info = Der::new(single.read(REVOKED)?);
                generalized(info.read(GENERALIZED_TIME)?)?;
                if let Some(reason) = info.optional(EXPLICIT_0)? {
                    Der::whole(reason, ENUMERATED)?;
                }
                info.end()?;
                Some(Status::Revoked)
            }
            Some(UNKNOWN) => empty(single.read(UNKNOWN)?).map(|()| None)?,
            _ => return Err(Refused),
        };
        let this = generalized(single.read(GENERALIZED_TIME)?)?;
        let next = single
            .optional(EXPLICIT_0)?
            .map(|next| {
                Der::whole(next, GENERALIZED_TIME).and_then(|time| generalized(time.rest()))
            })
            .transpose()?;
        no_critical(single.optional(EXPLICIT_1)?)?;
        single.end()?;
        if name == digest::digest(hash, leaf.issuer().as_raw()).as_ref()
            && key == digest::digest(hash, issuer_key).as_ref()
            && serial == leaf.raw_serial()
        {
            if found.is_some() {
                return Err(Refused);
            }
            found = Some(Single { status, this, next });
        }
    }
    found.ok_or(Refused)
}

fn sole_ocsp_signing(usage: &ExtendedKeyUsage<'_>) -> bool {
    usage.ocsp_signing
        && !usage.any
        && !usage.server_auth
        && !usage.client_auth
        && !usage.code_signing
        && !usage.email_protection
        && !usage.time_stamping
        && usage.other.is_empty()
}

fn hash_algorithm(identifier: &[u8]) -> Result<&'static Algorithm, Refused> {
    let mut identifier = Der::new(identifier);
    let hash = match identifier.read(OID)? {
        ID_SHA1 => &SHA1_FOR_LEGACY_USE_ONLY,
        ID_SHA256 => &SHA256,
        _ => return Err(Refused),
    };
    if !identifier.is_empty() && !identifier.read(NULL)?.is_empty() {
        return Err(Refused);
    }
    identifier.end()?;
    Ok(hash)
}

/// Refuses any critical extension; an explicit FALSE isn't DER, so it refuses too.
fn no_critical(extensions: Option<&[u8]>) -> Result<(), Refused> {
    let Some(extensions) = extensions else {
        return Ok(());
    };
    let mut list = Der::whole(extensions, SEQUENCE)?;
    while !list.is_empty() {
        let mut extension = Der::new(list.read(SEQUENCE)?);
        extension.read(OID)?;
        if extension.peek() == Some(BOOLEAN) {
            return Err(Refused);
        }
        extension.read(OCTET_STRING)?;
        extension.end()?;
    }
    Ok(())
}

/// Checks `signature` over `signed` with the one supported algorithm whose signature and public
/// key identifiers both match exactly, as webpki does.
fn verify(
    algorithms: &WebPkiSupportedAlgorithms,
    spki: &[u8],
    signed: &[u8],
    algorithm: &[u8],
    signature: &[u8],
) -> Result<(), Refused> {
    let mut info = Der::whole(spki, SEQUENCE)?;
    let key_algorithm = info.read(SEQUENCE)?;
    let key = bits(info.read(BIT_STRING)?)?;
    info.end()?;
    algorithms
        .all
        .iter()
        .find(|candidate| {
            candidate.signature_alg_id().as_ref() == algorithm
                && candidate.public_key_alg_id().as_ref() == key_algorithm
        })
        .ok_or(Refused)?
        .verify_signature(key, signed, signature)
        .map_err(|_| Refused)
}

fn certificate(der: &[u8]) -> Result<X509Certificate<'_>, Refused> {
    match x509_parser::parse_x509_certificate(der) {
        Ok(([], cert)) => Ok(cert),
        _ => Err(Refused),
    }
}

/// The `subjectPublicKey` bits of a `SubjectPublicKeyInfo`.
fn key_bits(spki: &[u8]) -> Result<&[u8], Refused> {
    let mut info = Der::whole(spki, SEQUENCE)?;
    info.read(SEQUENCE)?;
    let key = bits(info.read(BIT_STRING)?)?;
    info.end()?;
    Ok(key)
}

/// A BIT STRING's contents with no unused bits.
fn bits(contents: &[u8]) -> Result<&[u8], Refused> {
    match contents.split_first() {
        Some((0, bits)) => Ok(bits),
        _ => Err(Refused),
    }
}

fn empty(contents: &[u8]) -> Result<(), Refused> {
    if contents.is_empty() {
        Ok(())
    } else {
        Err(Refused)
    }
}

/// `YYYYMMDDHHMMSSZ` as Unix seconds; fractions and offsets refuse.
fn generalized(text: &[u8]) -> Result<u64, Refused> {
    let [
        y0,
        y1,
        y2,
        y3,
        mo0,
        mo1,
        d0,
        d1,
        h0,
        h1,
        mi0,
        mi1,
        s0,
        s1,
        b'Z',
    ] = *text
    else {
        return Err(Refused);
    };
    let number = |digits: &[u8]| {
        digits.iter().try_fold(0_u16, |value, digit| {
            digit
                .is_ascii_digit()
                .then(|| value * 10 + u16::from(digit - b'0'))
        })
    };
    let two = |digits: [u8; 2]| {
        number(&digits)
            .and_then(|value| u8::try_from(value).ok())
            .ok_or(Refused)
    };
    let year = number(&[y0, y1, y2, y3]).ok_or(Refused)?;
    let month = time::Month::try_from(two([mo0, mo1])?).map_err(|_| Refused)?;
    let date = time::Date::from_calendar_date(i32::from(year), month, two([d0, d1])?)
        .map_err(|_| Refused)?;
    let clock = time::Time::from_hms(two([h0, h1])?, two([mi0, mi1])?, two([s0, s1])?)
        .map_err(|_| Refused)?;
    u64::try_from(date.with_time(clock).assume_utc().unix_timestamp()).map_err(|_| Refused)
}

/// A strict DER reader over one level: low tag numbers only, minimal definite lengths.
struct Der<'a>(&'a [u8]);

impl<'a> Der<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self(input)
    }

    /// The contents of the one `tag` element that is all of `input`.
    fn whole(input: &'a [u8], tag: u8) -> Result<Self, Refused> {
        let mut outer = Self(input);
        let contents = outer.read(tag)?;
        outer.end()?;
        Ok(Self(contents))
    }

    /// The one `tag` element that is all of `input`, header included.
    fn whole_tlv(input: &'a [u8], tag: u8) -> Result<&'a [u8], Refused> {
        let mut outer = Self(input);
        let (whole, _) = outer.read_tlv(tag)?;
        outer.end()?;
        Ok(whole)
    }

    /// Reads a SEQUENCE that is all of the input and returns a reader over its contents.
    fn sequence(self) -> Result<Self, Refused> {
        Self::whole(self.0, SEQUENCE)
    }

    fn rest(self) -> &'a [u8] {
        self.0
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn peek(&self) -> Option<u8> {
        self.0.first().copied()
    }

    fn read(&mut self, tag: u8) -> Result<&'a [u8], Refused> {
        self.read_tlv(tag).map(|(_, contents)| contents)
    }

    fn optional(&mut self, tag: u8) -> Result<Option<&'a [u8]>, Refused> {
        if self.peek() == Some(tag) {
            self.read(tag).map(Some)
        } else {
            Ok(None)
        }
    }

    /// The next element, whole and as contents, if it has `tag`.
    fn read_tlv(&mut self, tag: u8) -> Result<(&'a [u8], &'a [u8]), Refused> {
        let input = self.0;
        let (&found, after_tag) = input.split_first().ok_or(Refused)?;
        if found != tag || found & 0x1F == 0x1F {
            return Err(Refused);
        }
        let (&first, after_length) = after_tag.split_first().ok_or(Refused)?;
        let (length, contents) = match first {
            0..=0x7F => (usize::from(first), after_length),
            0x81..=0x84 => {
                let width = usize::from(first & 0x7F);
                let digits = after_length.get(..width).ok_or(Refused)?;
                if digits[0] == 0 || (width == 1 && digits[0] < 0x80) {
                    return Err(Refused);
                }
                let length = digits
                    .iter()
                    .try_fold(0_usize, |length, &digit| {
                        length.checked_mul(256)?.checked_add(usize::from(digit))
                    })
                    .ok_or(Refused)?;
                (length, &after_length[width..])
            }
            _ => return Err(Refused),
        };
        let value = contents.get(..length).ok_or(Refused)?;
        let header = input.len() - contents.len();
        self.0 = &contents[length..];
        Ok((&input[..header + length], value))
    }

    fn end(self) -> Result<(), Refused> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Refused)
        }
    }
}

#[cfg(test)]
#[path = "staple_tests.rs"]
pub(super) mod tests;

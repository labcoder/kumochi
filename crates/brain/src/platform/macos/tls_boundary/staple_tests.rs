//! Offline OCSP fixtures: synthesized and signed in-test with rcgen, ring and yasna.

use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, CustomExtension, DnType, DnValue, ExtendedKeyUsagePurpose,
    IsCa, Issuer, KeyPair, KeyUsagePurpose, SerialNumber,
};
use ring::{rand, signature};
use time::OffsetDateTime;
use yasna::Tag;
use yasna::models::{GeneralizedTime, ObjectIdentifier};

use super::*;

const ECDSA_SHA256: &[u64] = &[1, 2, 840, 10045, 4, 3, 2];
const SHA1_RSA: &[u64] = &[1, 2, 840, 113_549, 1, 1, 5];
const OCSP_BASIC: &[u64] = &[1, 3, 6, 1, 5, 5, 7, 48, 1, 1];
const SHA1: &[u64] = &[1, 3, 14, 3, 2, 26];
const SHA256_OID: &[u64] = &[2, 16, 840, 1, 101, 3, 4, 2, 1];
const TLS_FEATURE: &[u64] = &[1, 3, 6, 1, 5, 5, 7, 1, 24];

/// An issuer, a Must-Staple leaf it signed, and the instant every check runs at.
pub(in super::super) struct Pki {
    pub(in super::super) issuer: Vec<u8>,
    pub(in super::super) leaf: Vec<u8>,
    issuer_params: CertificateParams,
    issuer_key: KeyPair,
    pub(in super::super) leaf_key: Vec<u8>,
    now: OffsetDateTime,
}

impl Pki {
    pub(in super::super) fn new() -> Self {
        Self::with_serial(&[42])
    }

    fn with_serial(serial: &[u8]) -> Self {
        let now = OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .expect("whole seconds");
        let issuer_key = KeyPair::generate().expect("issuer key");
        let mut issuer_params = CertificateParams::new(Vec::new()).expect("issuer params");
        issuer_params.distinguished_name = name("Kumochi Test CA");
        issuer_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let issuer = issuer_params.self_signed(&issuer_key).expect("issuer");
        Self::under(
            issuer.der().to_vec(),
            issuer_params,
            issuer_key,
            serial,
            now,
        )
    }

    /// The same issuer key under a subject re-encoded as a `PrintableString`, while the leaf's
    /// issuer field keeps its `UTF8String`: one name, two encodings. Also returns the re-encoded
    /// issuer's params, for delegates that name it as it names itself.
    fn reencoded_issuer_subject(self) -> (Self, CertificateParams) {
        let mut params = CertificateParams::new(Vec::new()).expect("issuer params");
        params.distinguished_name = rcgen::DistinguishedName::new();
        params.distinguished_name.push(
            DnType::CommonName,
            DnValue::PrintableString("Kumochi Test CA".try_into().expect("printable")),
        );
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let issuer = params.self_signed(&self.issuer_key).expect("issuer");
        let pki = Self {
            issuer: issuer.der().to_vec(),
            ..self
        };
        (pki, params)
    }

    /// A Must-Staple leaf that `issuer` signed.
    fn under(
        issuer: Vec<u8>,
        issuer_params: CertificateParams,
        issuer_key: KeyPair,
        serial: &[u8],
        now: OffsetDateTime,
    ) -> Self {
        let leaf_key = KeyPair::generate().expect("leaf key");
        let mut leaf = CertificateParams::new(vec!["localhost".into()]).expect("leaf params");
        leaf.distinguished_name = name("localhost");
        leaf.not_before = now - time::Duration::days(1);
        leaf.not_after = now + time::Duration::days(30);
        leaf.serial_number = Some(SerialNumber::from_slice(serial));
        leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        leaf.custom_extensions
            .push(CustomExtension::from_oid_content(
                TLS_FEATURE,
                vec![0x30, 0x03, 0x02, 0x01, 0x05],
            ));
        let leaf = leaf
            .signed_by(&leaf_key, &Issuer::from_params(&issuer_params, &issuer_key))
            .expect("issued leaf");
        Self {
            issuer,
            leaf: leaf.der().to_vec(),
            issuer_params,
            issuer_key,
            leaf_key: leaf_key.serialize_der(),
            now,
        }
    }

    /// A leaf under an intermediate the root anchor signed, seen from each CA in turn:
    /// `(root, intermediate)`, both holding the same leaf.
    pub(in super::super) fn chained() -> (Self, Self) {
        let root = Self::new();
        let key = KeyPair::generate().expect("intermediate key");
        let mut params = CertificateParams::new(Vec::new()).expect("intermediate params");
        params.distinguished_name = name("Kumochi Test Intermediate");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let intermediate = params
            .signed_by(
                &key,
                &Issuer::from_params(&root.issuer_params, &root.issuer_key),
            )
            .expect("intermediate");
        let below = Self::under(intermediate.der().to_vec(), params, key, &[42], root.now);
        let root = Self {
            leaf: below.leaf.clone(),
            leaf_key: below.leaf_key.clone(),
            ..root
        };
        (root, below)
    }

    /// The leaf posing as its own issuer, so its staple vouches for it only if the leaf is
    /// taken for its issuer.
    #[cfg(target_os = "macos")]
    pub(in super::super) fn self_vouching(&self) -> Self {
        let params = CertificateParams::new(Vec::new()).expect("leaf params");
        Self {
            issuer: self.leaf.clone(),
            leaf: self.leaf.clone(),
            issuer_params: params,
            issuer_key: KeyPair::try_from(self.leaf_key.as_slice()).expect("leaf key"),
            leaf_key: self.leaf_key.clone(),
            now: self.now,
        }
    }

    /// A good answer for the leaf, signed by the issuer and naming it by key.
    pub(in super::super) fn good(&self) -> Spec {
        self.answer(Answer::Good)
    }

    pub(in super::super) fn answer(&self, status: Answer) -> Spec {
        Spec {
            response_status: 0,
            response_type: OCSP_BASIC,
            version: false,
            responder: Id::Key(sha1(&key_bits_of(&self.issuer))),
            produced: self.now,
            singles: vec![self.single(status, SHA1)],
            critical: false,
            padding: 0,
            signer: self.issuer_key.serialize_der(),
            algorithm: ECDSA_SHA256,
            certs: Vec::new(),
            tamper: false,
        }
    }

    fn single(&self, status: Answer, hash: &'static [u64]) -> Single {
        let (_, leaf) = x509_parser::parse_x509_certificate(&self.leaf).expect("leaf");
        let digest = |data: &[u8]| {
            let algorithm = if hash == SHA1 {
                &digest::SHA1_FOR_LEGACY_USE_ONLY
            } else {
                &digest::SHA256
            };
            digest::digest(algorithm, data).as_ref().to_vec()
        };
        Single {
            hash,
            name_hash: digest(leaf.issuer().as_raw()),
            key_hash: digest(&key_bits_of(&self.issuer)),
            serial: leaf.raw_serial().to_vec(),
            status,
            this: self.now - time::Duration::minutes(1),
            next: Some(self.now + time::Duration::hours(1)),
            critical: false,
        }
    }

    /// A responder certificate the issuer (or `signer`) signed, adjusted by `adjust`.
    fn responder(
        &self,
        signer: Option<&KeyPair>,
        adjust: impl FnOnce(&mut CertificateParams),
    ) -> (Vec<u8>, KeyPair) {
        let key = KeyPair::generate().expect("responder key");
        let mut params = CertificateParams::new(Vec::new()).expect("responder params");
        params.distinguished_name = name("Kumochi Test OCSP");
        params.not_before = self.now - time::Duration::days(1);
        params.not_after = self.now + time::Duration::days(7);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::OcspSigning];
        adjust(&mut params);
        let cert = params
            .signed_by(
                &key,
                &Issuer::from_params(&self.issuer_params, signer.unwrap_or(&self.issuer_key)),
            )
            .expect("responder");
        (cert.der().to_vec(), key)
    }

    /// A good answer signed by a delegated responder, which it carries and names by key.
    fn delegated(&self, responder: &(Vec<u8>, KeyPair)) -> Spec {
        Spec {
            responder: Id::Key(sha1(&key_bits_of(&responder.0))),
            signer: responder.1.serialize_der(),
            certs: vec![responder.0.clone()],
            ..self.good()
        }
    }

    /// A self-signed lookalike of the issuer under an attacker's key, and a good answer that key
    /// signed for the leaf's serial under the lookalike.
    #[cfg(target_os = "macos")]
    pub(in super::super) fn decoy(&self) -> (Vec<u8>, Vec<u8>) {
        let key = KeyPair::generate().expect("attacker key");
        let decoy = self.issuer_params.self_signed(&key).expect("lookalike");
        let decoy = decoy.der().to_vec();
        assert_eq!(subject_of(&decoy), subject_of(&self.issuer));
        let mut single = self.single(Answer::Good, SHA1);
        single.key_hash = sha1(&key_bits_of(&decoy));
        let spec = Spec {
            responder: Id::Key(sha1(&key_bits_of(&decoy))),
            signer: key.serialize_der(),
            singles: vec![single],
            ..self.good()
        };
        (decoy, spec.build())
    }

    fn at(&self) -> UnixTime {
        UnixTime::since_unix_epoch(Duration::from_secs(
            u64::try_from(self.now.unix_timestamp()).expect("after the epoch"),
        ))
    }

    pub(in super::super) fn check(&self, spec: &Spec) -> Result<Status, Refused> {
        self.check_bytes(&spec.build())
    }

    fn check_bytes(&self, staple: &[u8]) -> Result<Status, Refused> {
        check(
            staple,
            &CertificateDer::from(self.leaf.as_slice()),
            &self.issuer,
            self.at(),
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }
}

#[derive(Clone, Copy)]
pub(in super::super) enum Answer {
    Good,
    Revoked,
    Unknown,
}

#[derive(Clone)]
enum Id {
    Key(Vec<u8>),
    Name(Vec<u8>),
}

#[derive(Clone)]
struct Single {
    hash: &'static [u64],
    name_hash: Vec<u8>,
    key_hash: Vec<u8>,
    serial: Vec<u8>,
    status: Answer,
    this: OffsetDateTime,
    next: Option<OffsetDateTime>,
    critical: bool,
}

#[derive(Clone)]
pub(in super::super) struct Spec {
    response_status: i64,
    response_type: &'static [u64],
    version: bool,
    responder: Id,
    produced: OffsetDateTime,
    singles: Vec<Single>,
    critical: bool,
    padding: usize,
    signer: Vec<u8>,
    algorithm: &'static [u64],
    certs: Vec<Vec<u8>>,
    tamper: bool,
}

impl Spec {
    pub(in super::super) fn build(&self) -> Vec<u8> {
        let tbs = yasna::construct_der(|der| {
            der.write_sequence(|data| {
                if self.version {
                    data.next()
                        .write_tagged(Tag::context(0), |version| version.write_i64(0));
                }
                match &self.responder {
                    Id::Name(name) => data
                        .next()
                        .write_tagged(Tag::context(1), |id| id.write_der(name)),
                    Id::Key(hash) => data
                        .next()
                        .write_tagged(Tag::context(2), |id| id.write_bytes(hash)),
                }
                data.next().write_generalized_time(&when(self.produced));
                data.next().write_sequence(|responses| {
                    for single in &self.singles {
                        responses.next().write_der(&single.build());
                    }
                });
                if self.critical || self.padding > 0 {
                    data.next().write_tagged(Tag::context(1), |extensions| {
                        extensions.write_sequence(|list| {
                            if self.critical {
                                list.next().write_der(&critical_extension());
                            }
                            if self.padding > 0 {
                                list.next().write_der(&extension(self.padding));
                            }
                        });
                    });
                }
            });
        });
        let random = rand::SystemRandom::new();
        let key = signature::EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_ASN1_SIGNING,
            &self.signer,
            &random,
        )
        .expect("fixture signing key");
        let mut proof = key
            .sign(&random, &tbs)
            .expect("signed fixture")
            .as_ref()
            .to_vec();
        if self.tamper {
            let last = proof.last_mut().expect("a signature");
            *last ^= 1;
        }
        let basic = yasna::construct_der(|der| {
            der.write_sequence(|response| {
                response.next().write_der(&tbs);
                response.next().write_sequence(|algorithm| {
                    algorithm
                        .next()
                        .write_oid(&ObjectIdentifier::from_slice(self.algorithm));
                });
                response.next().write_bitvec_bytes(&proof, 8 * proof.len());
                if !self.certs.is_empty() {
                    response.next().write_tagged(Tag::context(0), |certs| {
                        certs.write_sequence(|list| {
                            for cert in &self.certs {
                                list.next().write_der(cert);
                            }
                        });
                    });
                }
            });
        });
        yasna::construct_der(|der| {
            der.write_sequence(|response| {
                response.next().write_enum(self.response_status);
                response.next().write_tagged(Tag::context(0), |tag| {
                    tag.write_sequence(|bytes| {
                        bytes
                            .next()
                            .write_oid(&ObjectIdentifier::from_slice(self.response_type));
                        bytes.next().write_bytes(&basic);
                    });
                });
            });
        })
    }
}

impl Single {
    fn build(&self) -> Vec<u8> {
        yasna::construct_der(|der| {
            der.write_sequence(|single| {
                single.next().write_sequence(|id| {
                    id.next().write_sequence(|algorithm| {
                        algorithm
                            .next()
                            .write_oid(&ObjectIdentifier::from_slice(self.hash));
                        algorithm.next().write_null();
                    });
                    id.next().write_bytes(&self.name_hash);
                    id.next().write_bytes(&self.key_hash);
                    let mut serial = vec![0x02, u8::try_from(self.serial.len()).expect("short")];
                    serial.extend_from_slice(&self.serial);
                    id.next().write_der(&serial);
                });
                match self.status {
                    Answer::Good => {
                        single
                            .next()
                            .write_tagged_implicit(Tag::context(0), |status| {
                                status.write_null();
                            });
                    }
                    Answer::Revoked => {
                        single
                            .next()
                            .write_tagged_implicit(Tag::context(1), |status| {
                                status.write_sequence(|info| {
                                    info.next().write_generalized_time(&when(self.this));
                                });
                            });
                    }
                    Answer::Unknown => {
                        single
                            .next()
                            .write_tagged_implicit(Tag::context(2), |status| {
                                status.write_null();
                            });
                    }
                }
                single.next().write_generalized_time(&when(self.this));
                if let Some(next) = self.next {
                    single.next().write_tagged(Tag::context(0), |time| {
                        time.write_generalized_time(&when(next));
                    });
                }
                if self.critical {
                    single.next().write_tagged(Tag::context(1), |extensions| {
                        extensions
                            .write_sequence(|list| list.next().write_der(&critical_extension()));
                    });
                }
            });
        })
    }
}

/// A noncritical private extension holding `padding` zero bytes.
fn extension(padding: usize) -> Vec<u8> {
    yasna::construct_der(|der| {
        der.write_sequence(|extension| {
            extension.next().write_oid(&ObjectIdentifier::from_slice(&[
                1, 3, 6, 1, 4, 1, 99_999, 1,
            ]));
            extension.next().write_bytes(&vec![0; padding]);
        });
    })
}

fn critical_extension() -> Vec<u8> {
    yasna::construct_der(|der| {
        der.write_sequence(|extension| {
            extension.next().write_oid(&ObjectIdentifier::from_slice(&[
                1, 3, 6, 1, 4, 1, 99_999, 2,
            ]));
            extension.next().write_bool(true);
            extension.next().write_bytes(&[]);
        });
    })
}

/// A basicConstraints extension x509-parser can't parse, critical or not.
fn unparsable_constraints() -> [CustomExtension; 2] {
    [true, false].map(|critical| {
        let mut extension = CustomExtension::from_oid_content(&[2, 5, 29, 19], vec![0x05, 0x00]);
        extension.set_criticality(critical);
        extension
    })
}

/// `cert` re-signed by the issuer with ECDSA with SHA-256, the outer algorithm, while its inner
/// algorithm's last OID byte becomes `inner` (2 keeps SHA-256, 3 claims SHA-384).
fn resigned(cert: &[u8], issuer_key: &KeyPair, inner: u8) -> Vec<u8> {
    const INNER: &[u8] = &[
        0x30, 0x0A, 0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02,
    ];
    let mut outer = Der::whole(cert, SEQUENCE).expect("certificate");
    let (tbs, _) = outer.read_tlv(SEQUENCE).expect("tbs certificate");
    let at = tbs
        .windows(INNER.len())
        .position(|window| window == INNER)
        .expect("inner ECDSA with SHA-256");
    let mut tbs = tbs.to_vec();
    tbs[at + INNER.len() - 1] = inner;
    let random = rand::SystemRandom::new();
    let key = signature::EcdsaKeyPair::from_pkcs8(
        &signature::ECDSA_P256_SHA256_ASN1_SIGNING,
        &issuer_key.serialize_der(),
        &random,
    )
    .expect("issuer signing key");
    let proof = key.sign(&random, &tbs).expect("signed tbs");
    let proof = proof.as_ref();
    yasna::construct_der(|der| {
        der.write_sequence(|cert| {
            cert.next().write_der(&tbs);
            cert.next().write_sequence(|algorithm| {
                algorithm
                    .next()
                    .write_oid(&ObjectIdentifier::from_slice(ECDSA_SHA256));
            });
            cert.next().write_bitvec_bytes(proof, 8 * proof.len());
        });
    })
}

fn name(common: &str) -> rcgen::DistinguishedName {
    let mut name = rcgen::DistinguishedName::new();
    name.push(DnType::CommonName, common);
    name
}

fn when(at: OffsetDateTime) -> GeneralizedTime {
    GeneralizedTime::from_datetime(at)
}

fn key_bits_of(cert: &[u8]) -> Vec<u8> {
    let (_, cert) = x509_parser::parse_x509_certificate(cert).expect("certificate");
    cert.public_key().subject_public_key.data.to_vec()
}

fn sha1(data: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, data)
        .as_ref()
        .to_vec()
}

fn issuer_of(cert: &[u8]) -> Vec<u8> {
    let (_, cert) = x509_parser::parse_x509_certificate(cert).expect("certificate");
    cert.issuer().as_raw().to_vec()
}

fn subject_of(cert: &[u8]) -> Vec<u8> {
    let (_, cert) = x509_parser::parse_x509_certificate(cert).expect("certificate");
    cert.subject().as_raw().to_vec()
}

#[test]
fn the_issuers_good_answer_is_good_by_key_by_name_and_with_a_sha256_cert_id() {
    let pki = Pki::new();
    assert_eq!(pki.check(&pki.good()), Ok(Status::Good));
    let by_name = Spec {
        responder: Id::Name(subject_of(&pki.issuer)),
        ..pki.good()
    };
    assert_eq!(pki.check(&by_name), Ok(Status::Good));
    let sha256 = Spec {
        singles: vec![pki.single(Answer::Good, SHA256_OID)],
        ..pki.good()
    };
    assert_eq!(pki.check(&sha256), Ok(Status::Good));
}

#[test]
fn revoked_counts_only_once_authenticated_and_unknown_refuses() {
    let pki = Pki::new();
    assert_eq!(pki.check(&pki.answer(Answer::Revoked)), Ok(Status::Revoked));
    let forged = Spec {
        tamper: true,
        ..pki.answer(Answer::Revoked)
    };
    assert_eq!(pki.check(&forged), Err(Refused));
    assert_eq!(pki.check(&pki.answer(Answer::Unknown)), Err(Refused));
}

#[test]
fn a_tampered_or_unsupported_signature_refuses() {
    let pki = Pki::new();
    for spec in [
        Spec {
            tamper: true,
            ..pki.good()
        },
        Spec {
            algorithm: SHA1_RSA,
            ..pki.good()
        },
        Spec {
            signer: KeyPair::generate().expect("other key").serialize_der(),
            ..pki.good()
        },
    ] {
        assert_eq!(pki.check(&spec), Err(Refused));
    }
}

#[test]
fn the_cert_id_hashes_the_leafs_issuer_field_as_encoded() {
    let (pki, _) = Pki::new().reencoded_issuer_subject();
    assert_ne!(subject_of(&pki.issuer), issuer_of(&pki.leaf));
    assert_eq!(pki.check(&pki.good()), Ok(Status::Good));
    let of_the_subject = Spec {
        singles: vec![Single {
            name_hash: sha1(&subject_of(&pki.issuer)),
            ..pki.single(Answer::Good, SHA1)
        }],
        ..pki.good()
    };
    assert_eq!(pki.check(&of_the_subject), Err(Refused));
}

#[test]
fn the_issuer_is_named_as_it_names_itself_or_as_the_leaf_names_it() {
    let (pki, own) = Pki::new().reencoded_issuer_subject();
    let by_name = |name: Vec<u8>| Spec {
        responder: Id::Name(name),
        ..pki.good()
    };
    assert_eq!(pki.check(&by_name(issuer_of(&pki.leaf))), Ok(Status::Good));
    assert_eq!(
        pki.check(&by_name(subject_of(&pki.issuer))),
        Ok(Status::Good)
    );
    assert_eq!(pki.check(&by_name(subject_of(&pki.leaf))), Err(Refused));
    let as_the_leaf_names_it = pki.responder(None, |_| {});
    assert_eq!(issuer_of(&as_the_leaf_names_it.0), issuer_of(&pki.leaf));
    assert_eq!(
        pki.check(&pki.delegated(&as_the_leaf_names_it)),
        Ok(Status::Good)
    );
    let pki = Pki {
        issuer_params: own,
        ..pki
    };
    let as_it_names_itself = pki.responder(None, |_| {});
    assert_eq!(issuer_of(&as_it_names_itself.0), subject_of(&pki.issuer));
    assert_eq!(
        pki.check(&pki.delegated(&as_it_names_itself)),
        Ok(Status::Good)
    );
    let mut other = CertificateParams::new(Vec::new()).expect("issuer params");
    other.distinguished_name = name("Kumochi Other CA");
    let pki = Pki {
        issuer_params: other,
        ..pki
    };
    let misnamed = pki.responder(None, |_| {});
    assert_eq!(pki.check(&pki.delegated(&misnamed)), Err(Refused));
}

#[test]
fn a_delegate_whose_inner_and_outer_signature_algorithms_differ_refuses() {
    let pki = Pki::new();
    let (cert, key) = pki.responder(None, |_| {});
    let matching = (resigned(&cert, &pki.issuer_key, 2), key);
    assert_eq!(pki.check(&pki.delegated(&matching)), Ok(Status::Good));
    let mismatched = (resigned(&cert, &pki.issuer_key, 3), matching.1);
    assert_eq!(pki.check(&pki.delegated(&mismatched)), Err(Refused));
}

#[test]
fn the_cert_id_must_name_this_leaf_under_this_issuer() {
    let pki = Pki::new();
    let base = pki.single(Answer::Good, SHA1);
    for single in [
        Single {
            serial: vec![43],
            ..base.clone()
        },
        Single {
            name_hash: sha1(b"another issuer"),
            ..base.clone()
        },
        Single {
            key_hash: sha1(b"another key"),
            ..base
        },
    ] {
        let spec = Spec {
            singles: vec![single],
            ..pki.good()
        };
        assert_eq!(pki.check(&spec), Err(Refused));
    }
}

#[test]
fn a_high_bit_serial_matches_only_with_its_leading_zero() {
    let pki = Pki::with_serial(&[0x80, 0x01]);
    assert_eq!(pki.check(&pki.good()), Ok(Status::Good));
    let mut single = pki.single(Answer::Good, SHA1);
    assert_eq!(single.serial, [0x00, 0x80, 0x01]);
    single.serial = vec![0x80, 0x01];
    let spec = Spec {
        singles: vec![single],
        ..pki.good()
    };
    assert_eq!(pki.check(&spec), Err(Refused));
}

#[test]
fn exactly_one_response_may_name_the_leaf() {
    let pki = Pki::new();
    let other = Single {
        serial: vec![7],
        status: Answer::Revoked,
        ..pki.single(Answer::Good, SHA1)
    };
    let with_other = Spec {
        singles: vec![other, pki.single(Answer::Good, SHA1)],
        ..pki.good()
    };
    assert_eq!(pki.check(&with_other), Ok(Status::Good));
    let twice = Spec {
        singles: vec![
            pki.single(Answer::Revoked, SHA1),
            pki.single(Answer::Good, SHA256_OID),
        ],
        ..pki.good()
    };
    assert_eq!(pki.check(&twice), Err(Refused));
    let none = Spec {
        singles: Vec::new(),
        ..pki.good()
    };
    assert_eq!(pki.check(&none), Err(Refused));
}

#[test]
fn a_delegated_responder_must_be_an_ocsp_signing_end_entity_the_issuer_signed() {
    let pki = Pki::new();
    let good = pki.responder(None, |_| {});
    assert_eq!(pki.check(&pki.delegated(&good)), Ok(Status::Good));
    let last_second = pki.responder(None, |params| params.not_after = pki.now);
    assert_eq!(pki.check(&pki.delegated(&last_second)), Ok(Status::Good));
    let by_name = Spec {
        responder: Id::Name(subject_of(&good.0)),
        ..pki.delegated(&good)
    };
    assert_eq!(pki.check(&by_name), Ok(Status::Good));

    let stranger = KeyPair::generate().expect("stranger");
    let mut critical =
        CustomExtension::from_oid_content(&[1, 3, 6, 1, 4, 1, 99_999, 2], vec![5, 0]);
    critical.set_criticality(true);
    let refused = [
        pki.responder(None, |params| params.extended_key_usages.clear()),
        pki.responder(None, |params| {
            params.extended_key_usages = vec![ExtendedKeyUsagePurpose::Any];
        }),
        pki.responder(None, |params| {
            params
                .extended_key_usages
                .push(ExtendedKeyUsagePurpose::ServerAuth);
        }),
        pki.responder(None, |params| {
            params
                .custom_extensions
                .extend(unparsable_constraints().into_iter().take(1));
        }),
        pki.responder(None, |params| {
            params
                .custom_extensions
                .extend(unparsable_constraints().into_iter().skip(1));
        }),
        pki.responder(None, |params| {
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        }),
        pki.responder(None, |params| {
            params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        }),
        pki.responder(None, |params| {
            params.not_after = pki.now - time::Duration::seconds(1);
        }),
        pki.responder(None, |params| {
            params.not_before = pki.now + time::Duration::seconds(1);
        }),
        pki.responder(None, move |params| params.custom_extensions.push(critical)),
        pki.responder(Some(&stranger), |_| {}),
    ];
    for responder in &refused {
        assert_eq!(pki.check(&pki.delegated(responder)), Err(Refused));
    }

    let unnamed = Spec {
        responder: Id::Key(sha1(b"nobody")),
        ..pki.delegated(&good)
    };
    let uncarried = Spec {
        certs: Vec::new(),
        ..pki.delegated(&good)
    };
    let twice = Spec {
        certs: vec![good.0.clone(), good.0.clone()],
        ..pki.delegated(&good)
    };
    for spec in [unnamed, uncarried, twice] {
        assert_eq!(pki.check(&spec), Err(Refused));
    }
}

#[test]
fn a_critical_extension_or_an_explicit_version_refuses() {
    let pki = Pki::new();
    let noncritical = Spec {
        padding: 4,
        ..pki.good()
    };
    assert_eq!(pki.check(&noncritical), Ok(Status::Good));
    let critical_single = Spec {
        singles: vec![Single {
            critical: true,
            ..pki.single(Answer::Good, SHA1)
        }],
        ..pki.good()
    };
    for spec in [
        Spec {
            critical: true,
            ..pki.good()
        },
        critical_single,
        Spec {
            version: true,
            ..pki.good()
        },
    ] {
        assert_eq!(pki.check(&spec), Err(Refused));
    }
}

#[test]
fn only_a_successful_basic_response_is_read() {
    let pki = Pki::new();
    for spec in [
        Spec {
            response_status: 1,
            ..pki.good()
        },
        Spec {
            response_type: SHA1,
            ..pki.good()
        },
    ] {
        assert_eq!(pki.check(&spec), Err(Refused));
    }
}

#[test]
fn trailing_or_truncated_bytes_refuse() {
    let pki = Pki::new();
    let staple = pki.good().build();
    let mut trailing = staple.clone();
    trailing.push(0);
    assert_eq!(pki.check_bytes(&trailing), Err(Refused));
    for end in 0..staple.len() {
        assert_eq!(pki.check_bytes(&staple[..end]), Err(Refused), "{end}");
    }
}

#[test]
fn time_bounds_hold_at_their_limits() {
    let pki = Pki::new();
    let now = pki.now;
    let seconds = time::Duration::seconds;
    let with = |this: OffsetDateTime, next: Option<OffsetDateTime>| Spec {
        singles: vec![Single {
            this,
            next,
            ..pki.single(Answer::Good, SHA1)
        }],
        ..pki.good()
    };
    let window = time::Duration::days(10);
    for (spec, expected) in [
        (
            with(now + seconds(300), Some(now + seconds(400))),
            Ok(Status::Good),
        ),
        (
            with(now + seconds(301), Some(now + seconds(400))),
            Err(Refused),
        ),
        (
            with(now - seconds(10), Some(now + seconds(1))),
            Ok(Status::Good),
        ),
        (with(now - seconds(10), Some(now)), Err(Refused)),
        (with(now - seconds(10), None), Err(Refused)),
        (
            with(now - seconds(10), Some(now - seconds(10))),
            Err(Refused),
        ),
        (
            with(now - seconds(10), Some(now - seconds(10) + window)),
            Ok(Status::Good),
        ),
        (
            with(now - seconds(10), Some(now - seconds(9) + window)),
            Err(Refused),
        ),
        (
            Spec {
                produced: now + seconds(300),
                ..pki.good()
            },
            Ok(Status::Good),
        ),
        (
            Spec {
                produced: now + seconds(301),
                ..pki.good()
            },
            Err(Refused),
        ),
    ] {
        assert_eq!(pki.check(&spec), expected);
    }
}

#[test]
fn a_staple_is_read_up_to_16_kib() {
    let pki = Pki::new();
    // ECDSA signatures vary in length, so pad and re-sign until the staple lands on the size.
    let sized = |size: usize| {
        let base = pki.good().build().len();
        (0..64)
            .flat_map(|_| size - base - 64..size - base)
            .map(|padding| {
                Spec {
                    padding,
                    ..pki.good()
                }
                .build()
            })
            .find(|staple| staple.len() == size)
            .expect("a staple of the size")
    };
    assert_eq!(pki.check_bytes(&sized(MAX_STAPLE)), Ok(Status::Good));
    assert_eq!(pki.check_bytes(&sized(MAX_STAPLE + 1)), Err(Refused));
}

#[test]
fn generalized_time_is_strict() {
    assert_eq!(generalized(b"20261208010203Z"), Ok(1_796_691_723));
    for text in [
        &b"20261208010203.5Z"[..],
        b"20261208010203",
        b"20260230010203Z",
        b"20261208240000Z",
        b"2026120801020Z",
        b"2026120801020aZ",
    ] {
        assert_eq!(generalized(text), Err(Refused));
    }
}

#[test]
fn der_lengths_are_minimal_and_definite() {
    for input in [
        &[0x30, 0x81, 0x05, 0, 0, 0, 0, 0][..],
        &[0x30, 0x80, 0x00, 0x00],
        &[0x30, 0x82, 0x00, 0x05, 0, 0, 0, 0, 0],
        &[0x1F, 0x01, 0x00],
    ] {
        assert_eq!(Der::new(input).read(input[0]), Err(Refused), "{input:?}");
    }
    assert_eq!(
        Der::new(&[0x30, 0x02, 0x05, 0x00]).read(SEQUENCE),
        Ok(&[0x05, 0x00][..])
    );
}

#[test]
fn a_cert_id_hash_is_sha1_or_sha256_with_null_or_absent_parameters() {
    let sha256 = [
        0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
    ];
    let with_null = [&sha256[..], &[0x05, 0x00]].concat();
    let with_other = [&sha256[..], &[0x04, 0x00]].concat();
    let sha384 = [
        0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02,
    ];
    let named = |identifier: &[u8]| hash_algorithm(identifier).map(Algorithm::output_len);
    assert_eq!(named(&sha256), Ok(32));
    assert_eq!(named(&with_null), Ok(32));
    assert_eq!(named(&with_other), Err(Refused));
    assert_eq!(named(&sha384), Err(Refused));
}

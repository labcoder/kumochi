use core_foundation::date::CFDate;
use objc2_security::errSecCertificateRevoked;
use rustls::client::danger::ServerCertVerified;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, Error};
use security_framework::certificate::SecCertificate;
use security_framework::policy::{RevocationPolicy, SecPolicy};
use security_framework::secure_transport::SslProtocolSide;
use security_framework::trust::SecTrust;
use x509_parser::der_parser::der::{parse_der_sequence_of_v, parse_der_u32};
use x509_parser::der_parser::oid;

use super::Attempt;
use super::staple;
use super::verifier::{Verifier, build};

const REVOCATION: RevocationPolicy = RevocationPolicy::USE_ANY_METHOD_AVAILABLE;

#[cfg(test)]
#[path = "revocation_tests.rs"]
mod revocation_tests;

pub(in crate::platform) fn config() -> Result<ClientConfig, Error> {
    build(
        #[cfg(test)]
        None,
    )
}

#[cfg(test)]
pub(super) fn fixture_config(
    anchors: Vec<SecCertificate>,
    policy: Option<RevocationPolicy>,
) -> Result<ClientConfig, Error> {
    build(Some(Fixture {
        anchors,
        policy,
        observe: None,
    }))
}

#[cfg(test)]
pub(super) struct Fixture {
    anchors: Vec<SecCertificate>,
    policy: Option<RevocationPolicy>,
    observe: Option<Box<dyn Fn(EvaluationPoint) + Send + Sync>>,
}

#[cfg(test)]
enum EvaluationPoint {
    Prepared,
    Admitted,
}

#[cfg(test)]
impl Fixture {
    fn observe(&self, point: EvaluationPoint) {
        if let Some(observe) = &self.observe {
            observe(point);
        }
    }
}

impl Verifier {
    pub(super) fn verify_chain(
        &self,
        attempt: &Attempt,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        staple: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let must_staple = must_staple(leaf)?;
        if must_staple && staple.is_empty() {
            return Err(CertificateError::UnknownRevocationStatus.into());
        }
        let name = name.to_str();
        let peer = std::iter::once(leaf)
            .chain(chain)
            .map(|der| SecCertificate::from_der(der).map_err(|_| CertificateError::BadEncoding))
            .collect::<Result<Vec<_>, _>>()?;
        let ssl = SecPolicy::create_ssl(SslProtocolSide::SERVER, Some(&name));
        let flags = REVOCATION;
        #[cfg(test)]
        let flags = self
            .fixture
            .as_ref()
            .and_then(|fixture| fixture.policy)
            .unwrap_or(flags)
            .union(RevocationPolicy::NETWORK_ACCESS_DISABLED);
        let revocation = SecPolicy::create_revocation(flags).map_err(|_| refused())?;
        let mut trust =
            SecTrust::create_with_certificates(&peer, &[ssl, revocation]).map_err(|_| refused())?;
        trust
            .set_network_fetch_allowed(!cfg!(test))
            .map_err(|_| refused())?;
        trust
            .set_trust_verify_date(&verify_date(now)?)
            .map_err(|_| refused())?;
        if !staple.is_empty() {
            trust
                .set_trust_ocsp_response(std::iter::once(staple))
                .map_err(|_| refused())?;
        }
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            trust
                .set_anchor_certificates(&fixture.anchors)
                .map_err(|_| refused())?;
            trust
                .set_trust_anchor_certificates_only(true)
                .map_err(|_| refused())?;
            fixture.observe(EvaluationPoint::Prepared);
        }
        attempt.with(|| ()).map_err(|_| refused())?;
        #[cfg(test)]
        if let Some(fixture) = &self.fixture {
            fixture.observe(EvaluationPoint::Admitted);
        }
        trust.evaluate_with_error().map_err(|error| {
            if i32::try_from(error.code()) == Ok(errSecCertificateRevoked) {
                CertificateError::Revoked
            } else {
                refused()
            }
        })?;
        if must_staple {
            // SecTrust may have passed on its cache, so the staple must vouch for the leaf
            // itself, under the issuer of the chain SecTrust built.
            // shortcut: `certificate_at_index` is deprecated; switch to `SecTrust::chain()`
            // (security-framework's `macos-12` feature) once the project sets a macOS 12+ floor.
            #[expect(
                deprecated,
                reason = "`chain()` needs macOS 12, and a security fix mustn't set the platform floor"
            )]
            let issuer = trust
                .certificate_at_index(1)
                .ok_or(CertificateError::UnknownRevocationStatus)?;
            match staple::check(staple, leaf, &issuer.to_der(), now, &self.signatures) {
                Ok(staple::Status::Good) => {}
                Ok(staple::Status::Revoked) => return Err(CertificateError::Revoked.into()),
                Err(staple::Refused) => {
                    return Err(CertificateError::UnknownRevocationStatus.into());
                }
            }
        }
        Ok(ServerCertVerified::assertion())
    }
}

fn must_staple(leaf: &CertificateDer<'_>) -> Result<bool, CertificateError> {
    let (rest, cert) =
        x509_parser::parse_x509_certificate(leaf).map_err(|_| CertificateError::BadEncoding)?;
    if !rest.is_empty() {
        return Err(CertificateError::BadEncoding);
    }
    let Some(feature) = cert
        .get_extension_unique(&oid!(1.3.6.1.5.5.7.1.24))
        .map_err(|_| CertificateError::BadEncoding)?
    else {
        return Ok(false);
    };
    let (rest, features) = parse_der_sequence_of_v(parse_der_u32)(feature.value)
        .map_err(|_| CertificateError::BadEncoding)?;
    if !rest.is_empty()
        || features.is_empty()
        || features.iter().any(|value| u16::try_from(*value).is_err())
    {
        return Err(CertificateError::BadEncoding);
    }
    Ok(features.iter().any(|feature| matches!(feature, 5 | 17)))
}

fn refused() -> CertificateError {
    CertificateError::ApplicationVerificationFailure
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "the bounded whole seconds and the epoch subtraction are exact in CFAbsoluteTime"
)]
fn verify_date(now: UnixTime) -> Result<CFDate, CertificateError> {
    let seconds = now.as_secs();
    if seconds > 1 << 53 {
        return Err(refused());
    }
    Ok(CFDate::new(seconds as f64 - 978_307_200.0))
}

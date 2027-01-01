use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::verify_server_name;
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme};

#[cfg(test)]
use super::trust::Fixture;

pub(super) fn build(#[cfg(test)] fixture: Option<Fixture>) -> Result<ClientConfig, Error> {
    let provider = crate::platform::tls_provider();
    let verifier = Verifier {
        signatures: provider.signature_verification_algorithms,
        #[cfg(test)]
        fixture,
    };
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier));
    let mut config = crate::platform::tls_provider::client(builder);
    if cfg!(target_os = "macos") {
        config.resumption = rustls::client::Resumption::disabled();
    }
    config.enable_early_data = false;
    Ok(config)
}

pub(super) struct Verifier {
    pub(super) signatures: WebPkiSupportedAlgorithms,
    #[cfg(test)]
    pub(super) fixture: Option<Fixture>,
}

impl std::fmt::Debug for Verifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NativeTrust")
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        staple: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        super::evaluate(|attempt| {
            let parsed =
                ParsedCertificate::try_from(leaf).map_err(|_| CertificateError::BadEncoding)?;
            verify_server_name(&parsed, name).map_err(|_| CertificateError::NotValidForName)?;
            self.verify_chain(attempt, leaf, chain, name, staple, now)
        })
        .map_err(|_| CertificateError::ApplicationVerificationFailure)?
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, signature, &self.signatures)
            .map_err(|_| CertificateError::BadSignature.into())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, signature, &self.signatures)
            .map_err(|_| CertificateError::BadSignature.into())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.signatures.supported_schemes()
    }
}

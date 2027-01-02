use super::*;
use rustls::{CertificateError, Error};
use staple::tests::{Answer, Pki};

#[tokio::test]
async fn policy_accepts_an_absolute_dns_name_that_matches_the_leaf() {
    assert_eq!(
        handshake("localhost.", Peer::Valid, &rustls::version::TLS13).await,
        Ok(rustls::NamedGroup::X25519MLKEM768)
    );
}

fn server_with_chain(peer: &Pki, chain: &[&[u8]], staple: Vec<u8>) -> rustls::ServerConfig {
    let certs = std::iter::once(peer.leaf.as_slice())
        .chain(chain.iter().copied())
        .map(|cert| CertificateDer::from(cert.to_vec()))
        .collect();
    rustls::ServerConfig::builder_with_provider(crate::platform::tls_provider())
        .with_safe_default_protocol_versions()
        .expect("fixture protocols")
        .with_no_client_auth()
        .with_single_cert_with_ocsp(
            certs,
            PrivateKeyDer::Pkcs8(peer.leaf_key.clone().into()),
            staple,
        )
        .expect("fixture credentials")
}

#[tokio::test]
async fn policy_refuses_a_stapled_revocation_as_revoked() {
    let peer = Pki::new();
    let server = server_with_chain(&peer, &[], peer.answer(Answer::Revoked).build());
    assert_eq!(
        connect_peer("localhost", Some(peer.issuer.into()), server).await,
        Err(Error::InvalidCertificate(CertificateError::Revoked))
    );
}

#[tokio::test]
async fn policy_builds_through_a_server_supplied_intermediate() {
    let (root, peer) = Pki::chained();
    let server = server_with_chain(&peer, &[&peer.issuer], Vec::new());
    assert_eq!(
        connect_peer("localhost", Some(root.issuer.into()), server).await,
        Ok(rustls::NamedGroup::X25519MLKEM768)
    );
}

#[tokio::test]
async fn policy_does_not_trust_a_server_supplied_root() {
    let (root, peer) = Pki::chained();
    let server = server_with_chain(&peer, &[&peer.issuer, &root.issuer], Vec::new());
    assert_eq!(
        connect_peer("localhost", None, server).await,
        Err(Error::InvalidCertificate(CertificateError::UnknownIssuer))
    );
}

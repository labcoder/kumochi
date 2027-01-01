use std::net::Ipv4Addr;
use std::time::Duration;

use kumochi_protocol::update::unhex;
use ml_kem::ml_kem_768::EncapsulationKey;
use ml_kem::{Encapsulate, TryKeyInit};
use rustls::crypto::CompletedKeyExchange;
use rustls::{HandshakeKind, ServerConfig};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use zeroize::Zeroize;

use super::*;
use crate::platform::{TrustDiagnostics, TrustRoots, client_tls_from_roots};

pub(super) fn respond(peer: &[u8]) -> Result<CompletedKeyExchange, Error> {
    let (key, public) = peer
        .split_at_checked(1184)
        .ok_or(PeerMisbehaved::InvalidKeyShare)?;
    let key = EncapsulationKey::new_from_slice(key).map_err(|_| PeerMisbehaved::InvalidKeyShare)?;
    let x = X25519.start_and_complete(public)?;
    let (ciphertext, mut kem) = key.encapsulate();
    let secret = SharedSecret::from([kem.as_slice(), x.secret.secret_bytes()].concat());
    kem.zeroize();
    Ok(CompletedKeyExchange {
        group: NamedGroup::X25519MLKEM768,
        pub_key: [ciphertext.as_slice(), &x.pub_key].concat(),
        secret,
    })
}

/// NIST ACVP `ML-KEM-encapDecap-FIPS203`, group 5, case 86: dk, c and k.
#[test]
fn nist_decapsulation_is_the_first_half_of_the_tls_secret() {
    let mut lines = include_str!("../../../fixtures/tls/ml-kem-768-decap-86.txt").lines();
    let mut line = || lines.next().expect("ACVP field").as_bytes();
    let dk = unhex::<2400>(line()).expect("decapsulation key");
    let mut peer = unhex::<1088>(line()).expect("ciphertext").to_vec();
    let expected = unhex::<32>(line()).expect("shared key");
    #[expect(deprecated, reason = "NIST publishes the expanded key, not its seed")]
    let key = DecapsulationKey::from_expanded(&dk.into()).expect("ACVP key");
    let x25519 = X25519.start().expect("client share");
    let server = X25519
        .start_and_complete(x25519.pub_key())
        .expect("server share");
    peer.extend_from_slice(&server.pub_key);
    let client = Box::new(Exchange {
        key,
        x25519,
        share: Vec::new(),
    });
    let secret = client.complete(&peer).expect("hybrid secret");
    let (kem, x) = secret.secret_bytes().split_at(32);
    assert!(kem == expected);
    assert!(x == server.secret.secret_bytes());
}

#[tokio::test]
async fn both_peers_choose_the_hybrid_and_bad_share_lengths_are_refused() {
    handshakes(&[NamedGroup::X25519MLKEM768]).await;
    for len in [0, 31, 1119, 1121] {
        let client = Hybrid.start().expect("hybrid share");
        assert!(
            matches!(
                client.complete(&vec![1; len]),
                Err(Error::PeerMisbehaved(PeerMisbehaved::InvalidKeyShare))
            ),
            "server share length {len}"
        );
    }
}

#[tokio::test]
async fn x25519_needs_no_retry_and_does_not_suppress_the_next_hybrid_offer() {
    handshakes(&[
        NamedGroup::X25519,
        NamedGroup::X25519MLKEM768,
        NamedGroup::X25519,
    ])
    .await;
}

async fn handshakes(expected: &[NamedGroup]) {
    let pair =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).expect("loopback certificate");
    let roots = TrustRoots {
        certificates: vec![pair.cert.der().to_vec()],
        skipped: 0,
        unreadable: 0,
    };
    let config = client_tls_from_roots(Ok(roots), TrustDiagnostics::Quiet).expect("client");
    let client = TlsConnector::from(Arc::new(config));
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("loopback");
    let address = listener.local_addr().expect("bound address");
    for &group in expected {
        let mut groups = provider();
        if group == NamedGroup::X25519 {
            Arc::make_mut(&mut groups).kx_groups = vec![X25519];
        }
        let mut config = ServerConfig::builder_with_provider(groups)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("TLS 1.3")
            .with_no_client_auth()
            .with_single_cert(
                vec![pair.cert.der().clone()],
                pair.signing_key.serialize_der().try_into().expect("key"),
            )
            .expect("server");
        config.send_tls13_tickets = 0;
        let server = TlsAcceptor::from(Arc::new(config));
        let (outbound, inbound) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::try_join!(
                async {
                    client
                        .connect(address.ip().into(), TcpStream::connect(address).await?)
                        .await
                },
                async { server.accept(listener.accept().await?.0).await },
            )
        })
        .await
        .expect("handshake deadline")
        .expect("TLS handshake");
        let peers: [&rustls::CommonState; 2] = [outbound.get_ref().1, inbound.get_ref().1];
        for peer in peers {
            assert_eq!(peer.handshake_kind(), Some(HandshakeKind::Full));
            assert_eq!(
                peer.negotiated_key_exchange_group().expect("group").name(),
                group
            );
        }
    }
}

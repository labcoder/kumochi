//! RFC 10024: X25519MLKEM768 puts ML-KEM first in both shares and in the secret.

use std::sync::{Arc, LazyLock};

use ml_kem::ml_kem_768::DecapsulationKey;
use ml_kem::{Decapsulate, Generate, KeyExport};
use rustls::client::{
    KeyShareSelection, KeyShareSelector, PostQuantumAndClassical, WantsClientCert,
};
use rustls::crypto::ring::kx_group::{SECP256R1, SECP384R1, X25519};
use rustls::crypto::{ActiveKeyExchange, CryptoProvider, SharedSecret, SupportedKxGroup};
use rustls::{ClientConfig, ConfigBuilder, Error, NamedGroup, PeerMisbehaved, ProtocolVersion};
use zeroize::Zeroizing;

pub(crate) fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: LazyLock<Arc<CryptoProvider>> = LazyLock::new(|| {
        #[expect(deprecated, reason = "we add the post-quantum exchange ring lacks")]
        let mut provider = rustls::crypto::ring::default_provider();
        provider.kx_groups = vec![&Hybrid, X25519, SECP256R1, SECP384R1];
        Arc::new(provider)
    });
    Arc::clone(&PROVIDER)
}

pub(super) fn client(builder: ConfigBuilder<ClientConfig, WantsClientCert>) -> ClientConfig {
    let mut config = builder.with_no_client_auth();
    config.kx_selector = &Hybrid;
    config
}

#[derive(Debug)]
struct Hybrid;

impl KeyShareSelector for Hybrid {
    fn select_key_shares(
        &self,
        _previous: Option<usize>,
        supported: &[&'static dyn SupportedKxGroup],
    ) -> KeyShareSelection {
        PostQuantumAndClassical.select_key_shares(None, supported)
    }
}

impl SupportedKxGroup for Hybrid {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let key = DecapsulationKey::try_generate().map_err(|_| Error::FailedToGetRandomBytes)?;
        let x25519 = X25519.start()?;
        let share = [
            key.encapsulation_key().to_bytes().as_slice(),
            x25519.pub_key(),
        ]
        .concat();
        Ok(Box::new(Exchange { key, x25519, share }))
    }

    fn name(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }

    fn usable_for_version(&self, version: ProtocolVersion) -> bool {
        version == ProtocolVersion::TLSv1_3
    }

    #[cfg(test)]
    fn start_and_complete(
        &self,
        peer: &[u8],
    ) -> Result<rustls::crypto::CompletedKeyExchange, Error> {
        tests::respond(peer)
    }
}

struct Exchange {
    key: DecapsulationKey,
    x25519: Box<dyn ActiveKeyExchange>,
    share: Vec<u8>,
}

impl ActiveKeyExchange for Exchange {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        let (ciphertext, public) = peer
            .split_last_chunk::<32>()
            .ok_or(PeerMisbehaved::InvalidKeyShare)?;
        let kem = Zeroizing::new(
            self.key
                .decapsulate_slice(ciphertext)
                .map_err(|_| PeerMisbehaved::InvalidKeyShare)?,
        );
        let x25519 = self.x25519.complete(public)?;
        Ok(SharedSecret::from(
            [kem.as_slice(), x25519.secret_bytes()].concat(),
        ))
    }

    fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
        Some((self.x25519.group(), self.x25519.pub_key()))
    }

    fn complete_hybrid_component(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        self.x25519.complete(peer)
    }

    fn pub_key(&self) -> &[u8] {
        &self.share
    }

    fn group(&self) -> NamedGroup {
        Hybrid.name()
    }
}

#[cfg(test)]
mod tests;

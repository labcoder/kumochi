//! Windows builds the chain at handshake time, including roots not yet installed.

use std::ptr;
use std::time::Instant;

use rustls::client::danger::ServerCertVerified;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, Error};
use windows_sys::Win32::Foundation::{CERT_E_CHAINING, CERT_E_UNTRUSTEDROOT, CRYPT_E_REVOKED};
use windows_sys::Win32::Security::Cryptography::{
    AUTHTYPE_SERVER, CERT_CHAIN_CONTEXT, CERT_CHAIN_OPT_IN_WEAK_SIGNATURE, CERT_CHAIN_PARA,
    CERT_CHAIN_POLICY_IGNORE_ALL_REV_UNKNOWN_FLAGS, CERT_CHAIN_POLICY_PARA, CERT_CHAIN_POLICY_SSL,
    CERT_CHAIN_POLICY_STATUS, CERT_CHAIN_REVOCATION_CHECK_CACHE_ONLY,
    CERT_CHAIN_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, CERT_CONTEXT, CERT_OCSP_RESPONSE_PROP_ID,
    CERT_SET_PROPERTY_INHIBIT_PERSIST_FLAG, CERT_STORE_ADD_ALWAYS, CERT_STORE_PROV_MEMORY,
    CERT_USAGE_MATCH, CRYPT_INTEGER_BLOB, CTL_USAGE, CertAddEncodedCertificateToStore,
    CertCloseStore, CertFreeCertificateChain, CertFreeCertificateContext, CertGetCertificateChain,
    CertOpenStore, CertSetCertificateContextProperty, CertVerifyCertificateChainPolicy, HCERTSTORE,
    HTTPSPolicyCallbackData, HTTPSPolicyCallbackData_0, USAGE_MATCH_TYPE_AND, X509_ASN_ENCODING,
    szOID_PKIX_KP_SERVER_AUTH,
};

use super::Attempt;
use super::verifier::{Verifier, build};

const REFUSED: CertificateError = CertificateError::ApplicationVerificationFailure;
const CHECKS: u32 = CERT_CHAIN_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT
    | CERT_CHAIN_REVOCATION_CHECK_CACHE_ONLY
    | CERT_CHAIN_OPT_IN_WEAK_SIGNATURE;

pub(in crate::platform) fn config() -> Result<ClientConfig, Error> {
    build(
        #[cfg(test)]
        super::super::OFFLINE_ROOT.try_with(Clone::clone).ok(),
    )
}

impl Verifier {
    #[cfg_attr(
        not(test),
        expect(
            clippy::unused_self,
            reason = "only offline verification supplies an exclusive root"
        )
    )]
    pub(super) fn verify_chain(
        &self,
        attempt: &Attempt,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        staple: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let peers = Store::memory()?;
        for cert in chain {
            peers.add(cert)?;
        }
        let leaf = peers.add(leaf)?;
        if !staple.is_empty() {
            let response = CRYPT_INTEGER_BLOB {
                cbData: u32::try_from(staple.len()).map_err(|_| REFUSED)?,
                pbData: staple.as_ptr().cast_mut(),
            };
            // SAFETY: the property copies the response bytes from this live blob into the memory context.
            if unsafe {
                CertSetCertificateContextProperty(
                    leaf.0,
                    CERT_OCSP_RESPONSE_PROP_ID,
                    CERT_SET_PROPERTY_INHIBIT_PERSIST_FLAG,
                    (&raw const response).cast(),
                )
            } == 0
            {
                return Err(REFUSED.into());
            }
        }
        #[cfg(not(test))]
        let (engine, flags) = (ptr::null_mut(), CHECKS);
        #[cfg(test)]
        let offline = offline::Engine::new(self.fixture.as_ref())?;
        #[cfg(test)]
        let (engine, flags) = (offline.handle, CHECKS | offline::ONLY);

        let mut server = szOID_PKIX_KP_SERVER_AUTH.cast_mut();
        let mut params = CERT_CHAIN_PARA {
            cbSize: size::<CERT_CHAIN_PARA>(),
            RequestedUsage: CERT_USAGE_MATCH {
                dwType: USAGE_MATCH_TYPE_AND,
                Usage: CTL_USAGE {
                    cUsageIdentifier: 1,
                    rgpszUsageIdentifier: &raw mut server,
                },
            },
            ..Default::default()
        };
        let mut context = ptr::null_mut();
        params.dwUrlRetrievalTimeout = attempt
            .with(|| {
                attempt
                    .by
                    .saturating_duration_since(Instant::now())
                    .min(super::CONNECT_CAP)
                    .as_millis()
            })
            .map_err(|_| REFUSED)?
            .try_into()
            .map_err(|_| REFUSED)?;
        if params.dwUrlRetrievalTimeout == 0 {
            return Err(REFUSED.into());
        }
        // SAFETY: the contexts, store and requested usage outlive the call. Null time means now,
        // null engine means the user's engine. Success gives us one owned chain.
        if unsafe {
            CertGetCertificateChain(
                engine,
                leaf.0,
                ptr::null(),
                peers.0,
                &raw const params,
                flags,
                ptr::null(),
                &raw mut context,
            )
        } == 0
            || context.is_null()
        {
            return Err(REFUSED.into());
        }
        Chain(context).verify(name)
    }
}

fn size<T>() -> u32 {
    u32::try_from(size_of::<T>()).expect("Win32 structure size fits DWORD")
}

struct Chain(*mut CERT_CHAIN_CONTEXT);

impl Chain {
    fn verify(&self, name: &ServerName<'_>) -> Result<ServerCertVerified, Error> {
        let mut host: Vec<_> = name
            .to_str()
            .trim_end_matches('.')
            .encode_utf16()
            .chain([0])
            .collect();
        let mut ssl = HTTPSPolicyCallbackData {
            Anonymous: HTTPSPolicyCallbackData_0 {
                cbSize: size::<HTTPSPolicyCallbackData>(),
            },
            dwAuthType: AUTHTYPE_SERVER,
            fdwChecks: 0,
            pwszServerName: host.as_mut_ptr(),
        };
        let policy = CERT_CHAIN_POLICY_PARA {
            cbSize: size::<CERT_CHAIN_POLICY_PARA>(),
            dwFlags: CERT_CHAIN_POLICY_IGNORE_ALL_REV_UNKNOWN_FLAGS,
            pvExtraPolicyPara: (&raw mut ssl).cast(),
        };
        let mut status = CERT_CHAIN_POLICY_STATUS {
            cbSize: size::<CERT_CHAIN_POLICY_STATUS>(),
            ..Default::default()
        };
        // SAFETY: the chain, SSL policy and NUL-terminated name stay live; status is writable.
        if unsafe {
            CertVerifyCertificateChainPolicy(
                CERT_CHAIN_POLICY_SSL,
                self.0,
                &raw const policy,
                &raw mut status,
            )
        } == 0
        {
            return Err(REFUSED.into());
        }
        match status.dwError.cast_signed() {
            0 => Ok(ServerCertVerified::assertion()),
            CERT_E_UNTRUSTEDROOT | CERT_E_CHAINING => Err(CertificateError::UnknownIssuer.into()),
            CRYPT_E_REVOKED => Err(CertificateError::Revoked.into()),
            _ => Err(REFUSED.into()),
        }
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        // SAFETY: the successful chain build transferred this reference to us.
        unsafe { CertFreeCertificateChain(self.0) };
    }
}

struct Store(HCERTSTORE);

impl Store {
    fn memory() -> Result<Self, Error> {
        // SAFETY: the memory provider takes no parameters and opens no system store.
        let store = unsafe { CertOpenStore(CERT_STORE_PROV_MEMORY, 0, 0, 0, ptr::null()) };
        if store.is_null() {
            return Err(REFUSED.into());
        }
        Ok(Self(store))
    }

    fn add(&self, der: &[u8]) -> Result<Certificate<'_>, Error> {
        let len = u32::try_from(der.len()).map_err(|_| REFUSED)?;
        let mut context = ptr::null_mut();
        // SAFETY: the open store copies len bytes and returns a referenced context on success.
        if unsafe {
            CertAddEncodedCertificateToStore(
                self.0,
                X509_ASN_ENCODING,
                der.as_ptr(),
                len,
                CERT_STORE_ADD_ALWAYS,
                &raw mut context,
            )
        } == 0
            || context.is_null()
        {
            return Err(CertificateError::BadEncoding.into());
        }
        Ok(Certificate(context, std::marker::PhantomData))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: the store is owned and all borrowed contexts have been released.
        unsafe { CertCloseStore(self.0, 0) };
    }
}

struct Certificate<'a>(*mut CERT_CONTEXT, std::marker::PhantomData<&'a Store>);

impl Drop for Certificate<'_> {
    fn drop(&mut self) {
        // SAFETY: we own the reference returned when adding the certificate.
        unsafe { CertFreeCertificateContext(self.0) };
    }
}

#[cfg(test)]
pub(super) type Fixture = std::sync::Arc<std::sync::OnceLock<Vec<u8>>>;

#[cfg(test)]
mod offline {
    use windows_sys::Win32::Security::Cryptography::{
        CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL, CERT_CHAIN_DISABLE_AUTH_ROOT_AUTO_UPDATE,
        CERT_CHAIN_ENGINE_CONFIG, CertCreateCertificateChainEngine, CertFreeCertificateChainEngine,
        HCERTCHAINENGINE,
    };

    use super::*;

    pub(super) const ONLY: u32 =
        CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL | CERT_CHAIN_DISABLE_AUTH_ROOT_AUTO_UPDATE;

    pub(super) struct Engine {
        pub(super) handle: HCERTCHAINENGINE,
        _roots: Store,
    }

    impl Engine {
        pub(super) fn new(fixture: Option<&Fixture>) -> Result<Self, Error> {
            let roots = Store::memory()?;
            if let Some(der) = fixture.and_then(|root| root.get()) {
                roots.add(der)?;
            }
            let config = CERT_CHAIN_ENGINE_CONFIG {
                cbSize: size::<CERT_CHAIN_ENGINE_CONFIG>(),
                hExclusiveRoot: roots.0,
                dwFlags: CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL,
                ..Default::default()
            };
            let mut engine = ptr::null_mut();
            // SAFETY: the exclusive root store outlives this engine; engine is writable.
            if unsafe { CertCreateCertificateChainEngine(&raw const config, &raw mut engine) } == 0
                || engine.is_null()
            {
                return Err(REFUSED.into());
            }
            Ok(Self {
                handle: engine,
                _roots: roots,
            })
        }
    }

    impl Drop for Engine {
        fn drop(&mut self) {
            // SAFETY: this engine belongs to the fixture and its root store is still live.
            unsafe { CertFreeCertificateChainEngine(self.handle) };
        }
    }
}

use std::error::Error;
use std::io;

use super::DownloadError;
use crate::platform::LookupError;

#[derive(Default)]
pub(super) struct Transfer {
    pub(super) step: Step,
    pub(super) bytes: u64,
    pub(super) status: Option<u16>,
}

impl Transfer {
    pub(super) fn warn(&self, error: DownloadError) {
        let step = if error == DownloadError::Timeout {
            Step::Timeout
        } else {
            self.step
        };
        tracing::warn!(
            ?error,
            ?step,
            bytes = self.bytes,
            status = self.status,
            "voice download stopped"
        );
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Step {
    #[default]
    File,
    Lookup,
    Connect,
    Tls,
    Response,
    Timeout,
    Http,
    Body,
}

impl Step {
    pub(super) fn request(error: &reqwest::Error) -> Self {
        if !error.is_connect() {
            return Self::Response;
        }
        Self::connect(error)
    }

    fn connect(error: &(dyn Error + 'static)) -> Self {
        let mut cause = Some(error);
        while let Some(inner) = cause {
            if inner.is::<LookupError>() {
                return Self::Lookup;
            }
            if inner.is::<rustls::Error>() {
                return Self::Tls;
            }
            cause = match inner
                .downcast_ref::<io::Error>()
                .and_then(io::Error::get_ref)
            {
                Some(payload) => Some(payload),
                None => inner.source(),
            };
        }
        Self::Connect
    }
}

#[test]
fn connect_steps_use_typed_causes_not_the_error_text() {
    let refused = io::Error::new(io::ErrorKind::ConnectionRefused, "tls name lookup failed");
    assert!(matches!(Step::connect(&refused), Step::Connect));
    let lookup = io::Error::other(LookupError(refused));
    assert!(matches!(Step::connect(&lookup), Step::Lookup));
    let cert = rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
    assert!(matches!(Step::connect(&io::Error::other(cert)), Step::Tls));
}

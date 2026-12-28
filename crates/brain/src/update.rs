//! The update check: one bounded GET of the signed answer (`docs/development/updates.md`).
//! The request is the same from every copy: it names no version, system or install. Nothing the
//! answer says is used before [`Answer::open`] has admitted it.

#[cfg(test)]
pub(crate) mod tests;

use std::time::Duration;

use kumochi_protocol::constants::{self, ProductIdentity};
use kumochi_protocol::update::{Answer, MAX_BYTES, Refusal};
use reqwest::header::ACCEPT_ENCODING;
use ring::signature::{ED25519, UnparsedPublicKey};
use tokio::time::Instant;
use url::Url;

use crate::platform::{self, TrustDiagnostics};

/// The most redirects one check follows.
const MAX_REDIRECTS: usize = 5;

/// Where this copy asks for a newer version: [`constants::UPDATE_SOURCE`], read once.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub(crate) answer: Url,
    pub(crate) page: &'static str,
    pub(crate) hosts: &'static [&'static str],
    /// Tests trust their own loopback server's certificate instead of the system's roots.
    #[cfg(test)]
    pub(crate) root: Vec<u8>,
}

/// Why a check brought no answer. None carries anything the server sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CheckError {
    #[error("the update check couldn't connect or got no reply")]
    Transport,
    #[error("the update check was sent somewhere it doesn't go, or was refused")]
    Refused,
    #[error("the update check ran out of time")]
    Timeout,
    #[error(transparent)]
    Answer(#[from] Refusal),
}

/// This computer's name in an answer's `files`: `windows-x86_64`, `macos-aarch64`.
pub(crate) fn system() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

impl Source {
    /// The compiled source, or none in a copy that doesn't update itself.
    pub(crate) fn compiled() -> Option<Self> {
        let source = constants::UPDATE_SOURCE?;
        Some(Self {
            answer: Url::parse(source.answer).ok()?,
            page: source.page,
            hosts: source.hosts,
            #[cfg(test)]
            root: Vec::new(),
        })
    }

    /// Whether a request may go to `url`: HTTPS without credentials, to a listed host, on the
    /// port the answer's own address uses.
    fn accepts(&self, url: &Url) -> bool {
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port_or_known_default() == self.answer.port_or_known_default()
            && url
                .host_str()
                .is_some_and(|host| self.hosts.contains(&host))
    }

    fn client(&self) -> Result<reqwest::Client, CheckError> {
        #[cfg(not(test))]
        let tls = platform::native_http_builder(TrustDiagnostics::Quiet);
        #[cfg(test)]
        let tls = platform::client_tls_from_roots(
            Ok(platform::TrustRoots {
                certificates: vec![self.root.clone()],
                skipped: 0,
                unreadable: 0,
            }),
            TrustDiagnostics::Quiet,
        )
        .map(|tls| reqwest::Client::builder().use_preconfigured_tls(tls));
        let redirects = self.clone();
        tls.map_err(|_| CheckError::Transport)?
            .https_only(true)
            .no_proxy()
            .referer(false)
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .user_agent(constants::HTTP_USER_AGENT)
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() > MAX_REDIRECTS || !redirects.accepts(attempt.url()) {
                    attempt.error("update redirect refused")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .map_err(|_| CheckError::Transport)
    }

    /// Fetches the answer and admits it for a profile that has accepted answers up to serial
    /// `accepted`, all within `within`.
    pub(crate) async fn check(
        &self,
        accepted: u64,
        within: Duration,
    ) -> Result<Answer, CheckError> {
        let by = Instant::now() + within;
        let file = platform::connect_timeout_at(by, self.fetch())
            .await
            .map_err(|_| CheckError::Timeout)??;
        let identity = ProductIdentity::ACTIVE;
        Ok(Answer::open(
            &file,
            &identity,
            accepted,
            |key, message, signature| {
                UnparsedPublicKey::new(&ED25519, key)
                    .verify(message, signature)
                    .is_ok()
            },
        )?)
    }

    /// The file at the answer's address, or [`Refusal::TooLarge`] as soon as it's longer than an
    /// answer may be.
    async fn fetch(&self) -> Result<Vec<u8>, CheckError> {
        if !self.accepts(&self.answer) {
            return Err(CheckError::Refused);
        }
        let mut response = self
            .client()?
            .get(self.answer.clone())
            .header(ACCEPT_ENCODING, "identity")
            .send()
            .await
            .map_err(|error| {
                if error.is_redirect() {
                    CheckError::Refused
                } else {
                    CheckError::Transport
                }
            })?;
        if !response.status().is_success() {
            return Err(CheckError::Refused);
        }
        let mut file = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| CheckError::Transport)? {
            if file.len() + chunk.len() > MAX_BYTES {
                return Err(Refusal::TooLarge.into());
            }
            file.extend_from_slice(&chunk);
        }
        Ok(file)
    }
}

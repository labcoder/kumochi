//! The update check and download (`docs/development/updates.md`): one bounded GET of the signed
//! answer, and the fetch of the file it names for this computer. The check is the same from
//! every copy: it names no version, system or install. Nothing the answer says is used before
//! [`Answer::open`] has admitted it.

#[cfg(test)]
pub(crate) mod tests;

use std::path::{Path, PathBuf};
use std::time::Duration;

use kumochi_protocol::constants::{self, ProductIdentity};
use kumochi_protocol::update::{Answer, File, MAX_BYTES, Refusal, unhex};
use reqwest::header::ACCEPT_ENCODING;
use ring::signature::{ED25519, UnparsedPublicKey};
use tokio::sync::watch;
use tokio::time::Instant;
use url::Url;

use crate::platform::{self, TrustDiagnostics};
use crate::voice::download::{DownloadError, Downloader, Progress, Wanted};

/// The most redirects one check follows.
const MAX_REDIRECTS: usize = 5;

/// The folder in the profile's data that holds a newer version until it is installed: the file
/// is [`platform::UPDATE_FILE`] in a folder named by its SHA-256, so what is there is always
/// part of the file the name says.
pub(crate) const FOLDER: &str = "updates";

/// Removes the folders of files other than `keep` from `folder`, and says how many it found.
/// `folder` is checked and held first, as a download's own folder is, so nothing is listed or
/// removed through a link; one that is missing or refused is left to the download. Only folders
/// named by a SHA-256 go: anything else there isn't a download's.
fn clear_others(folder: &Path, keep: &str) -> usize {
    let held =
        platform::validate_model_path(folder).and_then(|()| platform::hold_model_chain(folder));
    let Ok(_held) = held else {
        return 0;
    };
    let others = std::fs::read_dir(folder).into_iter().flatten().flatten();
    others
        .filter(|other| {
            let name = other.file_name();
            name != keep && unhex::<32>(name.as_encoded_bytes()).is_some()
        })
        .inspect(|other| {
            if let Err(error) = platform::remove_model_tree(&other.path()) {
                tracing::warn!(?error, "an earlier update's file wasn't removed");
            }
        })
        .count()
}

/// Where this copy asks for a newer version: [`constants::UPDATE_SOURCE`], read once.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub(crate) answer: Url,
    pub(crate) page: &'static str,
    pub(crate) hosts: &'static [&'static str],
    /// Tests trust their own loopback server's certificate instead of the system's roots.
    #[cfg(test)]
    pub(crate) root: Vec<u8>,
    /// Tests say how much room the disk has.
    #[cfg(test)]
    pub(crate) space: Option<u64>,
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
            #[cfg(test)]
            space: None,
        })
    }

    /// Whether a request may go to `url`: HTTPS without credentials, to a listed host, on the
    /// port the answer's own address uses.
    pub(crate) fn accepts(&self, url: &Url) -> bool {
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

    /// Fetches `file`, which an admitted answer named for this computer, into its own folder in
    /// `folder`, going on from what an earlier try left of it. Other files' folders are removed
    /// first. A file over `most` bytes isn't asked for at all.
    pub(crate) async fn download(
        &self,
        folder: PathBuf,
        file: &File,
        most: u64,
        progress: &watch::Sender<Progress>,
    ) -> Result<(), DownloadError> {
        if file.size > most {
            return Err(DownloadError::Size);
        }
        // The folder's name is 64 hex digits or nothing is fetched: no answer steers a path.
        if unhex::<32>(file.sha256.as_bytes()).is_none() {
            return Err(DownloadError::Hash);
        }
        clear_others(&folder, &file.sha256);
        let wanted = Wanted {
            dir: &file.sha256,
            name: platform::UPDATE_FILE,
            url: &file.url,
            bytes: file.size,
            sha256: &file.sha256,
        };
        // Nothing cancels a download but dropping it: what arrived stays for the next try.
        let (_never, cancel) = watch::channel(false);
        // shortcut: twice the download stands in for the room an install needs, since an answer
        // doesn't carry the installed size; upgrade when a real installer shows the ratio.
        Downloader::for_update(folder, self.clone())?
            .fetch_wanted(&[wanted], file.size.saturating_mul(2), progress, &cancel)
            .await
    }
}

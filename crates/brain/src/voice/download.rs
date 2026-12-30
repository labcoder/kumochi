//! Bounded, resumable downloads: the models of the pinned voice manifest, and a newer version's
//! file that a signed update answer named.

mod archive;
mod diagnostic;
#[cfg(test)]
pub(crate) mod tests;

use std::fs::File;
use std::future::Future;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use kumochi_protocol::constants;
use kumochi_protocol::voice::{GPU_NATIVE_ARCHIVE, ModelFile, NativeFile, VoicePart};
use reqwest::header::{ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio::time::{self, Instant};
use url::{Host, Url};

use crate::platform::{
    self, Left, NativeTlsError, PartialFile, TrustDiagnostics, Untrusted, check_model_final,
    create_model_dir, create_model_write, discard_model, discard_model_partial,
    hold_model_creation, keep_model_final, model_final, open_model_write, publish_model,
    resume_model_write,
};
use crate::update::Source;
use diagnostic::{Step, Transfer};

const IDLE: Duration = Duration::from_secs(30);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

pub(crate) struct Downloader {
    client: reqwest::Client,
    models: PathBuf,
    rules: Rules,
    #[cfg(test)]
    base: Option<Url>,
    #[cfg(test)]
    space: Option<u64>,
}

/// What a fetch is doing now; a change is sent at once, unlike byte counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FetchPhase {
    /// Hashing bytes already on disk.
    Verifying,
    /// Requesting or receiving bytes.
    Downloading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    pub phase: FetchPhase,
    pub done: u64,
    pub total: u64,
}

#[derive(Debug, thiserror::Error, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DownloadError {
    #[error("model downloads are unsupported on this platform")]
    UnsupportedPlatform,
    #[error("insufficient model space")]
    NoSpace { needed: u64 },
    #[error("model request refused")]
    Refused,
    #[error("model size mismatch")]
    Size,
    #[error("model hash mismatch")]
    Hash,
    #[error("model download timed out")]
    Timeout,
    #[error("model transport failed")]
    Transport,
    #[error("model storage failed")]
    Io,
    #[error("model download cancelled")]
    Cancelled,
    #[error("the speech model path is unsafe")]
    ModelPath,
    #[error("the graphics card voice runtime is missing")]
    RuntimeMissing,
}

impl From<NativeTlsError> for DownloadError {
    fn from(error: NativeTlsError) -> Self {
        match error {
            NativeTlsError::TrustStoreUnavailable | NativeTlsError::Configuration => {
                Self::Transport
            }
        }
    }
}

/// A part's fetch, as the installer starts it.
pub(crate) trait Fetch: Send + Sync + std::fmt::Debug {
    fn fetch<'a>(
        &'a self,
        part: VoicePart,
        progress: &'a watch::Sender<Progress>,
        cancel: &'a watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = Result<(), DownloadError>> + Send + 'a>>;
}

/// Fetches into its models folder with a downloader made for each fetch, so start-up builds none.
pub(crate) struct Online(pub(crate) PathBuf);

impl std::fmt::Debug for Online {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Online").finish_non_exhaustive()
    }
}

impl Fetch for Online {
    fn fetch<'a>(
        &'a self,
        part: VoicePart,
        progress: &'a watch::Sender<Progress>,
        cancel: &'a watch::Receiver<bool>,
    ) -> Pin<Box<dyn Future<Output = Result<(), DownloadError>> + Send + 'a>> {
        Box::pin(async move {
            let downloader = Downloader::new(self.0.clone())?;
            downloader
                .fetch(
                    part,
                    progress,
                    cancel,
                    platform::native_workers::gpu_voice_runtime,
                )
                .await
        })
    }
}

/// One file to fetch into the folder `dir` under the downloader's own: where from, and the size
/// and SHA-256 it must have.
#[derive(Clone, Copy)]
pub(crate) struct Wanted<'a> {
    pub(crate) dir: &'a str,
    pub(crate) name: &'a str,
    pub(crate) url: &'a str,
    pub(crate) bytes: u64,
    pub(crate) sha256: &'a str,
}

impl From<&ModelFile> for Wanted<'static> {
    fn from(model: &ModelFile) -> Self {
        Self {
            dir: model.part.dir(),
            name: model.name,
            url: model.url,
            bytes: model.bytes,
            sha256: model.sha256,
        }
    }
}

#[derive(Clone, Default)]
enum Rules {
    #[default]
    Production,
    /// A newer version's file: only where the update source lets a request go.
    Update(Source),
    #[cfg(test)]
    Fixture { port: u16, hosts: Vec<String> },
}

impl Rules {
    fn accepts(&self, url: &Url) -> bool {
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        match self {
            Self::Update(source) => source.accepts(url),
            Self::Production => {
                url.port_or_known_default() == Some(443)
                    && (matches!(url.host(), Some(Host::Domain(host))
                    if host == "huggingface.co" || host.ends_with(".hf.co"))
                        || url.as_str() == GPU_NATIVE_ARCHIVE.url)
            }
            #[cfg(test)]
            Self::Fixture { port, hosts } => {
                url.port_or_known_default() == Some(*port)
                    && url
                        .host_str()
                        .is_some_and(|host| hosts.iter().any(|h| h == host))
            }
        }
    }

    /// Whether a redirect from a request that began at `first` may go to `url`: anywhere a request
    /// may start, and to GitHub's release asset host only from the pinned natives archive.
    fn follows(&self, first: Option<&Url>, url: &Url) -> bool {
        self.accepts(url)
            || (matches!(self, Self::Production)
                && first.is_some_and(|first| first.as_str() == GPU_NATIVE_ARCHIVE.url)
                && url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.port_or_known_default() == Some(443)
                && url.host_str() == Some("release-assets.githubusercontent.com"))
    }
}

impl Downloader {
    pub(crate) fn new(models: PathBuf) -> Result<Self, DownloadError> {
        let tls = platform::native_http_builder(TrustDiagnostics::Quiet)?;
        Self::with_tls(models, tls, Rules::default())
    }

    /// A downloader of a newer version's file into `folder`, going only where `source` allows.
    pub(crate) fn for_update(folder: PathBuf, source: Source) -> Result<Self, DownloadError> {
        #[cfg(test)]
        {
            let (roots, space) = (vec![source.root.clone()], source.space);
            let mut downloader = Self::from_roots(folder, roots, Rules::Update(source))?;
            downloader.space = space;
            Ok(downloader)
        }
        #[cfg(not(test))]
        Self::with_tls(
            folder,
            platform::native_http_builder(TrustDiagnostics::Quiet)?,
            Rules::Update(source),
        )
    }

    #[cfg(test)]
    fn from_roots(
        models: PathBuf,
        roots: Vec<Vec<u8>>,
        rules: Rules,
    ) -> Result<Self, DownloadError> {
        let roots = platform::TrustRoots {
            certificates: roots,
            skipped: 0,
            unreadable: 0,
        };
        let tls = platform::client_tls_from_roots(Ok(roots), TrustDiagnostics::Quiet)?;
        Self::with_tls(
            models,
            reqwest::Client::builder().use_preconfigured_tls(tls),
            rules,
        )
    }

    fn with_tls(
        models: PathBuf,
        tls: reqwest::ClientBuilder,
        rules: Rules,
    ) -> Result<Self, DownloadError> {
        let redirects = rules.clone();
        let agent = if matches!(rules, Rules::Update(_)) {
            // The same from every copy: an update request names no version.
            constants::HTTP_USER_AGENT.to_owned()
        } else {
            format!("{}/{}", constants::DISPLAY_NAME, env!("CARGO_PKG_VERSION"))
        };
        let client = tls
            .https_only(true)
            .no_proxy()
            .referer(false)
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .user_agent(agent)
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() > 5
                    || !redirects.follows(attempt.previous().first(), attempt.url())
                {
                    attempt.error("model redirect refused")
                } else {
                    attempt.follow()
                }
            }))
            .connect_timeout(IDLE)
            .build()
            .map_err(|_| DownloadError::Transport)?;
        Ok(Self {
            client,
            models,
            rules,
            #[cfg(test)]
            base: None,
            #[cfg(test)]
            space: None,
        })
    }

    /// The caller supplies the models folder under `platform::data_dir`; no network value
    /// contributes to any local path. The installer's one fetch is its only caller.
    pub(crate) async fn fetch(
        &self,
        part: VoicePart,
        progress: &watch::Sender<Progress>,
        cancel: &watch::Receiver<bool>,
        gpu_runtime: impl FnOnce() -> std::io::Result<bool>,
    ) -> Result<(), DownloadError> {
        if part == VoicePart::SpokenRepliesGpu && !gpu_runtime().map_err(|_| DownloadError::Io)? {
            return Err(DownloadError::RuntimeMissing);
        }
        let files = part.files().collect::<Vec<_>>();
        self.fetch_with(
            &files,
            part.natives(),
            &GPU_NATIVE_ARCHIVE,
            progress,
            cancel,
        )
        .await
    }

    /// Dev builds only: the GPU part's natives alone, from their pinned archive.
    #[cfg(debug_assertions)]
    pub(crate) async fn fetch_natives(
        &self,
        progress: &watch::Sender<Progress>,
        cancel: &watch::Receiver<bool>,
    ) -> Result<(), DownloadError> {
        let natives = VoicePart::SpokenRepliesGpu.natives();
        self.fetch_with(&[], natives, &GPU_NATIVE_ARCHIVE, progress, cancel)
            .await
    }

    /// Fetches `files`, then replaces `natives` from `archive` unless every one is already
    /// published at its pinned size and SHA-256. Space for the natives is checked up front.
    async fn fetch_with(
        &self,
        files: &[&'static ModelFile],
        natives: &'static [NativeFile],
        archive: &'static ModelFile,
        progress: &watch::Sender<Progress>,
        cancel: &watch::Receiver<bool>,
    ) -> Result<(), DownloadError> {
        let mut files = files.to_vec();
        let unpack = !natives.is_empty() && !self.published(archive, natives, cancel).await?;
        let mut reserve = 0;
        if unpack {
            files.push(archive);
            reserve = natives.iter().map(|native| native.bytes).sum();
        }
        self.fetch_files(&files, reserve, progress, cancel).await?;
        if !unpack {
            return Ok(());
        }
        self.unpack(archive, natives, cancel).await
    }

    /// Whether each of `natives` is published beside `archive` at its pinned size and SHA-256. With
    /// the set whole, an `archive` a crash left behind is deleted.
    async fn published(
        &self,
        archive: &ModelFile,
        natives: &[NativeFile],
        cancel: &watch::Receiver<bool>,
    ) -> Result<bool, DownloadError> {
        let dir = self.models.join(archive.part.dir());
        let mut held = create_model_dir(&self.models).map_err(path_error)?;
        held.extend(create_model_dir(&dir).map_err(path_error)?);
        for native in natives {
            let Some(mut file) = optional_file(model_final(&dir.join(native.name)))? else {
                return Ok(false);
            };
            if file.metadata().map_err(|_| DownloadError::Io)?.len() != native.bytes
                || !hash_matches(hash_file(&mut file, cancel).await?.0, native.sha256)
            {
                return Ok(false);
            }
        }
        let leftover = dir.join(archive.name);
        if let Some(file) = optional_file(model_final(&leftover))? {
            let parent = held.last().expect("the part's folder is held");
            discard_model(file, parent, &leftover).map_err(|_| DownloadError::Io)?;
        }
        Ok(true)
    }

    /// Replaces the part's `natives` with those in its published `archive`, all or none, and
    /// deletes the archive whether or not that worked.
    async fn unpack(
        &self,
        archive: &'static ModelFile,
        natives: &'static [NativeFile],
        cancel: &watch::Receiver<bool>,
    ) -> Result<(), DownloadError> {
        let dir = self.models.join(archive.part.dir());
        let mut held = create_model_dir(&self.models).map_err(path_error)?;
        held.extend(create_model_dir(&dir).map_err(path_error)?);
        let parent = held.last().expect("the part's folder is held");
        let path = dir.join(archive.name);
        let file = model_final(&path).map_err(path_error)?;
        let unpacked = self
            .unpack_from(&file, archive, natives, &dir, parent, cancel)
            .await;
        let removed = discard_model(file, parent, &path).map_err(|_| DownloadError::Io);
        if let Err(error) = unpacked {
            tracing::warn!(?error, "voice natives not installed");
        }
        unpacked.and(removed)
    }

    async fn unpack_from(
        &self,
        file: &File,
        archive: &'static ModelFile,
        natives: &'static [NativeFile],
        dir: &Path,
        parent: &File,
        cancel: &watch::Receiver<bool>,
    ) -> Result<(), DownloadError> {
        let creation = hold_model_creation(&self.models).map_err(path_error)?;
        self.check_space(natives.iter().map(|native| native.bytes).sum(), &creation)?;
        let mut partials = Vec::with_capacity(natives.len());
        for native in natives {
            let path = dir.join(format!("{}.part", native.name));
            let opened = match optional_file(open_model_write(&path)) {
                Ok(Some(file)) => resume_model_write(file, &path).map_err(path_error),
                Ok(None) => create_model_write(&path).map_err(path_error),
                Err(error) => Err(error),
            };
            match opened.and_then(|mut file| {
                file.set_len(0)
                    .and_then(|()| file.rewind())
                    .map(|()| file)
                    .map_err(|_| DownloadError::Io)
            }) {
                Ok(file) => partials.push((path, file)),
                Err(error) => {
                    discard_all(partials, parent);
                    return Err(error);
                }
            }
        }
        drop(creation);
        let (extracted, partials) = extract(file, archive, natives, partials, cancel).await;
        let ready = extracted.and_then(|()| {
            natives.iter().try_for_each(|native| {
                let target = dir.join(native.name);
                match optional_file(model_final(&target))? {
                    Some(old) => discard_model(old, parent, &target).map_err(|_| DownloadError::Io),
                    None => Ok(()),
                }
            })
        });
        if let Err(error) = ready {
            discard_all(partials, parent);
            return Err(error);
        }
        // Each published library's handle, held until the set is whole: on Windows it keeps the name
        // from being replaced, and a rollback deletes only what this unpack published.
        let mut published = Vec::with_capacity(natives.len());
        let mut partials = partials.into_iter().zip(natives);
        while let Some(((partial, file), native)) = partials.next() {
            let target = dir.join(native.name);
            #[cfg(all(test, any(windows, target_os = "macos")))]
            crate::platform::paused(&target);
            let refused = match publish_model(file, parent, &target) {
                Ok(handle) => {
                    published.push((target, handle));
                    continue;
                }
                Err(refused) => refused,
            };
            tracing::warn!(why = ?refused.why, "a voice native file wasn't published");
            let mut rest: Vec<_> = partials.map(|(partial, _)| partial).collect();
            match refused.left {
                Left::Partial(owner) => rest.push((partial, owner)),
                Left::Final(handle) => published.push((target, handle)),
            }
            discard_all(rest, parent);
            for (done, handle) in published {
                if discard_model(handle, parent, &done).is_err() {
                    tracing::warn!("a voice native file wasn't removed");
                }
            }
            return Err(DownloadError::Io);
        }
        drop(published);
        Ok(())
    }

    async fn fetch_files(
        &self,
        files: &[&ModelFile],
        reserve: u64,
        progress: &watch::Sender<Progress>,
        cancel: &watch::Receiver<bool>,
    ) -> Result<(), DownloadError> {
        let files: Vec<Wanted<'_>> = files.iter().map(|&model| model.into()).collect();
        self.fetch_wanted(&files, reserve, progress, cancel).await
    }

    /// Fetches `files`, all of one folder, with `reserve` more bytes free than they need
    /// themselves. A file already there whole is kept; one cut short is resumed.
    #[expect(
        clippy::too_many_lines,
        reason = "every phase shares the held folders and the checked handles of the one before"
    )]
    pub(crate) async fn fetch_wanted(
        &self,
        files: &[Wanted<'_>],
        reserve: u64,
        progress: &watch::Sender<Progress>,
        cancel: &watch::Receiver<bool>,
    ) -> Result<(), DownloadError> {
        let mut report = Reporter {
            sender: progress,
            last: Instant::now(),
            value: Progress {
                phase: FetchPhase::Verifying,
                done: 0,
                total: files.iter().map(|f| f.bytes).sum(),
            },
        };
        report.sender.send_replace(report.value);
        let Some(first) = files.first() else {
            return Ok(());
        };
        if files.iter().any(|model| model.dir != first.dir) {
            return Err(DownloadError::Refused);
        }
        let dir = self.models.join(first.dir);
        let mut held = create_model_dir(&self.models).map_err(path_error)?;
        let root_creation = hold_model_creation(&self.models).map_err(path_error)?;
        #[cfg(all(test, any(windows, target_os = "macos")))]
        crate::platform::paused(&self.models);
        held.extend(create_model_dir(&dir).map_err(path_error)?);
        let part_creation = hold_model_creation(&dir).map_err(path_error)?;
        #[cfg(all(test, any(windows, target_os = "macos")))]
        crate::platform::paused(&dir);
        let mut checked = Vec::new();
        for &model in files {
            check_cancel(cancel)?;
            let path = dir.join(model.name);
            let partial = dir.join(format!("{}.part", model.name));
            let final_file = optional_file(model_final(&path))?;
            let existing = optional_file(open_model_write(&partial))?;
            checked.push((model, path, partial, final_file, existing));
        }
        let mut pending = Vec::new();
        let mut done = 0;
        let mut missing = 0;
        for (model, path, partial, mut final_file, existing) in checked {
            check_cancel(cancel)?;
            if let Some(mut file) = final_file.take() {
                if file.metadata().map_err(|_| DownloadError::Io)?.len() == model.bytes
                    && hash_matches(hash_file(&mut file, cancel).await?.0, model.sha256)
                {
                    keep_model_final(&file, &path).map_err(path_error)?;
                    done += model.bytes;
                    continue;
                }
                #[cfg(all(test, any(windows, target_os = "macos")))]
                crate::platform::paused(&partial);
                check_model_final(&file, &path).map_err(path_error)?;
                final_file = Some(file);
            }
            let length = if let Some(file) = &existing {
                file.len().map_err(|_| DownloadError::Io)?
            } else {
                0
            };
            missing += model.bytes - if length <= model.bytes { length } else { 0 };
            pending.push((model, path, partial, final_file, existing));
        }
        self.check_space(missing + reserve, &root_creation)?;
        let mut acquired = Vec::new();
        for (model, path, partial, final_file, existing) in pending {
            check_cancel(cancel)?;
            let file = match existing {
                Some(file) => file,
                None => create_model_write(&partial).map_err(path_error)?,
            };
            #[cfg(all(test, any(windows, target_os = "macos")))]
            crate::platform::paused(&partial);
            acquired.push((model, path, partial, final_file, file));
        }
        // Only once every file is checked and every partial held, and while the download is still
        // wanted, may a stopped publish be unsealed or an earlier final removed.
        check_cancel(cancel)?;
        let mut ready = Vec::new();
        for (model, path, partial, final_file, file) in acquired {
            let file = resume_model_write(file, &partial).map_err(path_error)?;
            ready.push((model, path, final_file, file));
        }
        drop((root_creation, part_creation));
        report.value.done = done;
        report.sender.send_replace(report.value);
        let parent = held.last().expect("the model directory is held");
        for (model, path, final_file, mut file) in ready {
            if let Some(final_file) = final_file {
                #[cfg(all(test, any(windows, target_os = "macos")))]
                crate::platform::paused(&path);
                check_cancel(cancel)?;
                discard_model(final_file, parent, &path).map_err(|_| DownloadError::Io)?;
            }
            // `fetch_file` hashes the bytes already in the `.part` first.
            report.phase(FetchPhase::Verifying);
            let mut transfer = Transfer::default();
            let result = self
                .fetch_file(model, &mut file, &mut report, cancel, &mut transfer)
                .await;
            if let Err(error) = result {
                if matches!(error, DownloadError::Size | DownloadError::Hash) {
                    let partial = dir.join(format!("{}.part", model.name));
                    discard_model_partial(file, parent, &partial).map_err(|_| DownloadError::Io)?;
                }
                transfer.warn(error);
                return Err(error);
            }
            publish_model(file, parent, &path)
                .map(drop)
                .map_err(|_| DownloadError::Io)?;
            done += model.bytes;
            report.value.done = done;
        }
        report.finish().await;
        Ok(())
    }

    fn check_space(&self, missing: u64, held: &File) -> Result<(), DownloadError> {
        let needed = missing + missing.div_ceil(10);
        let measure =
            || crate::platform::model_free_space(&self.models, held).map_err(|_| DownloadError::Io);
        let available = {
            #[cfg(test)]
            if let Some(space) = self.space {
                space
            } else {
                measure()?
            }
            #[cfg(not(test))]
            measure()?
        };
        if available < needed {
            return Err(DownloadError::NoSpace { needed });
        }
        Ok(())
    }

    async fn request(
        &self,
        url: Url,
        cancel: &watch::Receiver<bool>,
        transfer: &mut Transfer,
    ) -> Result<reqwest::Response, DownloadError> {
        let mut request = self.client.get(url).header(ACCEPT_ENCODING, "identity");
        if transfer.bytes != 0 {
            request = request.header(RANGE, format!("bytes={}-", transfer.bytes));
        }
        transfer.status = None;
        let by = Instant::now() + IDLE;
        let response = bounded(
            platform::connect_scope(by, Some(cancel), request.send()),
            cancel,
            by,
        )
        .await?
        .map_err(|error| {
            transfer.step = Step::request(&error);
            transport_error(&error)
        })?;
        transfer.status = Some(response.status().as_u16());
        transfer.step = Step::Http;
        Ok(response)
    }

    async fn fetch_file(
        &self,
        model: Wanted<'_>,
        file: &mut PartialFile,
        report: &mut Reporter<'_>,
        cancel: &watch::Receiver<bool>,
        transfer: &mut Transfer,
    ) -> Result<(), DownloadError> {
        if file.len().map_err(|_| DownloadError::Io)? > model.bytes {
            file.set_len(0).map_err(|_| DownloadError::Io)?;
        }
        let (mut hash, offset) = hash_file(file, cancel).await?;
        transfer.bytes = offset;
        if offset == model.bytes {
            if !hash_matches(hash, model.sha256) {
                return Err(DownloadError::Hash);
            }
            return file.sync_all().map_err(|_| DownloadError::Io);
        }
        let mut restarted = false;
        let base_done = report.value.done;
        loop {
            let url = Url::parse(model.url).map_err(|_| DownloadError::Refused)?;
            #[cfg(test)]
            let url = if let Some(base) = &self.base {
                base.join(model.name).map_err(|_| DownloadError::Refused)?
            } else {
                url
            };
            if !self.rules.accepts(&url) {
                return Err(DownloadError::Refused);
            }
            report.phase(FetchPhase::Downloading);
            let mut response = self.request(url, cancel, transfer).await?;
            let status = response.status().as_u16();
            if status == 416
                || (status == 206 && !valid_range(response.headers(), transfer.bytes, model.bytes))
            {
                if restarted {
                    return Err(DownloadError::Refused);
                }
                file.set_len(0).map_err(|_| DownloadError::Io)?;
                file.rewind().map_err(|_| DownloadError::Io)?;
                transfer.bytes = 0;
                hash = Sha256::new();
                restarted = true;
                continue;
            }
            if status == 429 || (500..600).contains(&status) {
                return Err(DownloadError::Transport);
            }
            if status != 200 && (status != 206 || transfer.bytes == 0) {
                return Err(DownloadError::Refused);
            }
            if status == 200 {
                if !valid_length(response.headers(), model.bytes) {
                    return Err(DownloadError::Size);
                }
                file.set_len(0).map_err(|_| DownloadError::Io)?;
                file.rewind().map_err(|_| DownloadError::Io)?;
                transfer.bytes = 0;
                hash = Sha256::new();
            }
            transfer.step = Step::Body;
            let mut deadline = Instant::now() + IDLE;
            loop {
                let chunk = bounded(response.chunk(), cancel, deadline)
                    .await?
                    .map_err(|error| transport_error(&error))?;
                let Some(chunk) = chunk else {
                    break;
                };
                if chunk.is_empty() {
                    continue;
                }
                deadline = Instant::now() + IDLE;
                let count = u64::try_from(chunk.len()).map_err(|_| DownloadError::Size)?;
                if count > model.bytes - transfer.bytes {
                    return Err(DownloadError::Size);
                }
                file.write_all(&chunk).map_err(|_| DownloadError::Io)?;
                hash.update(&chunk);
                transfer.bytes += count;
                report.update(base_done + transfer.bytes);
            }
            if transfer.bytes != model.bytes {
                return Err(DownloadError::Transport);
            }
            if !hash_matches(hash, model.sha256) {
                return Err(DownloadError::Hash);
            }
            file.flush().map_err(|_| DownloadError::Io)?;
            return file.sync_all().map_err(|_| DownloadError::Io);
        }
    }
}

/// Extracts off the async thread. The worker owns every partial while it writes and hands them
/// back with its result, so none is ever unlocked or deleted under it. A dropped future leaves them
/// with the worker until it ends; a worker that panics drops them after its last write, and the
/// caller, given none back, deletes nothing.
async fn extract(
    file: &File,
    archive: &'static ModelFile,
    natives: &'static [NativeFile],
    partials: Vec<(PathBuf, PartialFile)>,
    cancel: &watch::Receiver<bool>,
) -> (Result<(), DownloadError>, Vec<(PathBuf, PartialFile)>) {
    let (paths, mut writers): (Vec<_>, Vec<_>) = partials.into_iter().unzip();
    let Ok(mut reader) = file.try_clone() else {
        return (
            Err(DownloadError::Io),
            paths.into_iter().zip(writers).collect(),
        );
    };
    let cancel = cancel.clone();
    // Keyed on the archive's name, which nothing else in an unpack pauses on.
    #[cfg(all(test, any(windows, target_os = "macos")))]
    let gate = paths.first().map(|path| path.with_file_name(archive.name));
    let worked = tokio::task::spawn_blocking(move || {
        #[cfg(all(test, any(windows, target_os = "macos")))]
        if let Some(gate) = &gate {
            crate::platform::paused(gate);
        }
        let result = archive::extract(
            &mut reader,
            (archive.bytes, archive.sha256),
            natives,
            &mut writers,
            &cancel,
        )
        .and_then(|()| {
            writers
                .iter()
                .try_for_each(PartialFile::sync_all)
                .map_err(|_| DownloadError::Io)
        });
        (result, writers)
    })
    .await;
    match worked {
        Ok((result, writers)) => (result, paths.into_iter().zip(writers).collect()),
        Err(_) => (Err(DownloadError::Io), Vec::new()),
    }
}

/// Keeps `bytes` as the file `name` in `dir`, a folder a download made, through the storage a
/// download uses: written whole beside it and then put in its place, so nothing is written
/// through a link and no reader finds half of it.
pub(crate) fn keep_whole(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), DownloadError> {
    let held = create_model_dir(dir).map_err(path_error)?;
    let parent = held.last().ok_or(DownloadError::ModelPath)?;
    let (path, part) = (dir.join(name), dir.join(format!("{name}.part")));
    let mut file = match optional_file(open_model_write(&part))? {
        Some(file) => resume_model_write(file, &part).map_err(path_error)?,
        None => create_model_write(&part).map_err(path_error)?,
    };
    let written = file.set_len(0).and_then(|()| file.rewind());
    written
        .and_then(|()| file.write_all(bytes))
        .and_then(|()| file.sync_all())
        .map_err(|_| DownloadError::Io)?;
    if let Some(old) = optional_file(model_final(&path))? {
        discard_model(old, parent, &path).map_err(|_| DownloadError::Io)?;
    }
    let kept = publish_model(file, parent, &path);
    kept.map(drop).map_err(|_| DownloadError::Io)
}

/// Deletes each partial, logging only that one stayed.
fn discard_all(partials: Vec<(PathBuf, PartialFile)>, parent: &File) {
    for (path, file) in partials {
        if discard_model_partial(file, parent, &path).is_err() {
            tracing::warn!("a voice native file wasn't removed");
        }
    }
}

fn optional_file<T>(opened: Result<T, Untrusted>) -> Result<Option<T>, DownloadError> {
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(Untrusted::Missing) => Ok(None),
        Err(error) => Err(path_error(error)),
    }
}

fn path_error(error: Untrusted) -> DownloadError {
    match error {
        error if error.is_unsupported() => DownloadError::UnsupportedPlatform,
        Untrusted::Reparse | Untrusted::Unsafe => DownloadError::ModelPath,
        _ => DownloadError::Io,
    }
}

async fn hash_file(
    file: &mut (impl Read + Seek),
    cancel: &watch::Receiver<bool>,
) -> Result<(Sha256, u64), DownloadError> {
    file.rewind().map_err(|_| DownloadError::Io)?;
    let mut hash = Sha256::new();
    let mut length = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        check_cancel(cancel)?;
        let count = file.read(&mut buffer).map_err(|_| DownloadError::Io)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        length += u64::try_from(count).map_err(|_| DownloadError::Io)?;
        tokio::task::yield_now().await;
    }
    Ok((hash, length))
}

pub(crate) fn hash_matches(hash: Sha256, expected: &str) -> bool {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    expected.len() == 64
        && hash
            .finalize()
            .iter()
            .zip(expected.as_bytes().as_chunks::<2>().0)
            .all(|(&byte, pair)| {
                *pair == [HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]]
            })
}

fn valid_range(headers: &reqwest::header::HeaderMap, offset: u64, size: u64) -> bool {
    offset > 0
        && size > offset
        && headers.get_all(CONTENT_RANGE).iter().count() == 1
        && headers.get(CONTENT_RANGE).is_some_and(|value| {
            value.as_bytes() == format!("bytes {offset}-{}/{size}", size - 1).as_bytes()
        })
}

fn valid_length(headers: &reqwest::header::HeaderMap, size: u64) -> bool {
    let values = headers.get_all(CONTENT_LENGTH);
    if values.iter().count() > 1 {
        return false;
    }
    values.iter().next().is_none_or(|value| {
        value.to_str().is_ok_and(|text| {
            !text.is_empty()
                && text.bytes().all(|b| b.is_ascii_digit())
                && text.parse::<u64>() == Ok(size)
        })
    })
}

fn check_cancel(cancel: &watch::Receiver<bool>) -> Result<(), DownloadError> {
    if *cancel.borrow() {
        Err(DownloadError::Cancelled)
    } else {
        Ok(())
    }
}

async fn bounded<T>(
    future: impl Future<Output = T>,
    cancel: &watch::Receiver<bool>,
    deadline: Instant,
) -> Result<T, DownloadError> {
    let mut cancel = cancel.clone();
    tokio::select! {
        biased;
        () = async {
            if cancel.wait_for(|value| *value).await.is_err() { std::future::pending::<()>().await; }
        } => Err(DownloadError::Cancelled),
        () = time::sleep_until(deadline) => Err(DownloadError::Timeout),
        value = future => Ok(value),
    }
}

fn transport_error(error: &reqwest::Error) -> DownloadError {
    if error.is_redirect() {
        DownloadError::Refused
    } else if error.is_timeout() {
        DownloadError::Timeout
    } else {
        DownloadError::Transport
    }
}

struct Reporter<'a> {
    sender: &'a watch::Sender<Progress>,
    last: Instant,
    value: Progress,
}

impl Reporter<'_> {
    /// Sent at once when it changes; only byte counts wait for the interval.
    fn phase(&mut self, phase: FetchPhase) {
        if self.value.phase != phase {
            self.value.phase = phase;
            self.sender.send_replace(self.value);
            self.last = Instant::now();
        }
    }

    fn update(&mut self, done: u64) {
        self.value.done = done;
        if self.last.elapsed() >= PROGRESS_INTERVAL {
            self.sender.send_replace(self.value);
            self.last = Instant::now();
        }
    }

    async fn finish(&mut self) {
        if *self.sender.borrow() != self.value {
            time::sleep_until(self.last + PROGRESS_INTERVAL).await;
            self.sender.send_replace(self.value);
        }
    }
}

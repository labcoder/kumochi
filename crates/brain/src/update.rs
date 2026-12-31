//! The update check and download (`docs/development/updates.md`): one bounded GET of the signed
//! answer, and the fetch of the file it names for this computer. The check is the same from
//! every copy: it names no version, system or install. Nothing the answer says is used before
//! [`Answer::open`] has admitted it.

#[cfg(test)]
pub(crate) mod tests;

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kumochi_protocol::constants::{self, ProductIdentity};
use kumochi_protocol::update::{
    Answer, Ed25519Signature, File, Install, MAX_BYTES, Refusal, SlhDsaSignature, Version, unhex,
};
use reqwest::header::ACCEPT_ENCODING;
use ring::signature::{ED25519, UnparsedPublicKey};
use slh_dsa::signature::Verifier as _;
use slh_dsa::{Sha2_128f, VerifyingKey};
use tokio::sync::watch;
use tokio::time::Instant;
use url::Url;

use crate::config::Config;
use crate::connections::anthropic::models::BUILT_INS;
use crate::platform::{self, TrustDiagnostics};
use crate::voice::download::{DownloadError, Downloader, Progress, Wanted, keep_whole};

/// The most redirects one check follows.
const MAX_REDIRECTS: usize = 5;

/// The folder in the profile's data that holds a newer version until it is installed: the file
/// is [`platform::UPDATE_FILE`] in a folder named by its SHA-256, so what is there is always
/// part of the file the name says.
pub(crate) const FOLDER: &str = constants::UPDATE_FOLDER;
pub(crate) const REVIEWS_FOLDER: &str = "update-reviews";

/// The file in [`FOLDER`] that holds the signed answer whose file is whole there. An install
/// reads it again and trusts its signature: nothing else a profile keeps says what to run.
pub(crate) const OFFER: &str = "offer";

/// The file in [`FOLDER`] an install owns from its decision until Setup has ended: the brain
/// opens it alone and Setup inherits it. While it is held nothing else installs, counts a try
/// or uninstalls, and a start ends at once, since Setup opens Kumochi again.
pub(crate) const LOCK: &str = constants::UPDATE_LOCK;
/// The mark, in [`FOLDER`], of a pressed Restart to update whose installer didn't run to its
/// end: the start that opens Kumochi again finds it and installs nothing by itself.
pub(crate) const PRESSED: &str = "pressed";

/// The version of this copy.
pub(crate) fn running() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("this build's version")
}

/// Whether the Ed25519 `key` signed `message`.
fn ed25519(key: &[u8; 32], message: &[u8], signature: &Ed25519Signature) -> bool {
    UnparsedPublicKey::new(&ED25519, key)
        .verify(message, signature)
        .is_ok()
}

/// Whether the SLH-DSA-SHA2-128f `key` signed `message`, as FIPS 205 checks a signature made
/// with no context.
fn slh_dsa(key: &[u8; 32], message: &[u8], signature: &SlhDsaSignature) -> bool {
    let key = VerifyingKey::<Sha2_128f>::try_from(key.as_slice());
    let signature = slh_dsa::Signature::try_from(signature.as_slice());
    let (Ok(key), Ok(signature)) = (key, signature) else {
        return false;
    };
    key.verify(message, &signature).is_ok()
}

/// Checks and holds `folder` as a download's own folder is, so what is listed, read or written
/// there next goes through no link.
fn hold(folder: &Path) -> Result<Vec<std::fs::File>, platform::Untrusted> {
    platform::validate_model_path(folder).and_then(|()| platform::hold_model_chain(folder))
}

/// Removes the folders of files other than `keep` from `folder`, and says how many it found.
/// `folder` is checked and held first, as a download's own folder is, so nothing is listed or
/// removed through a link; one that is missing or refused is left to the download. Only folders
/// named by a SHA-256 go: anything else there isn't a download's.
pub(crate) fn clear_others(folder: &Path, keep: &str) -> usize {
    let Ok(_held) = hold(folder) else {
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
    /// Whether this copy can update itself where it is, asked before a newer version is
    /// fetched: a Mac's app in a folder it can't replace itself in would fetch one in vain.
    pub(crate) place: fn() -> bool,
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
            place: platform::can_install,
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
    /// `accepted`, all within `within`. With it comes the file as it was signed, for
    /// [`Source::download`] to keep.
    pub(crate) async fn check(
        &self,
        accepted: u64,
        within: Duration,
    ) -> Result<(Answer, Vec<u8>), CheckError> {
        let by = Instant::now() + within;
        let file = platform::connect_timeout_at(by, self.fetch())
            .await
            .map_err(|_| CheckError::Timeout)??;
        let answer = Answer::open(&file, &ProductIdentity::ACTIVE, accepted, ed25519, slh_dsa)?;
        Ok((answer, file))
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

    /// Fetches `file`, which the admitted answer `signed` named for this computer, into its own
    /// folder in `folder`, going on from what an earlier try left of it. Other files' folders
    /// are removed first. A file over `most` bytes isn't asked for at all. Once the file is
    /// whole, `signed` is kept beside it as [`OFFER`], inside this same task, so what ends a
    /// download ends that write too.
    pub(crate) async fn download(
        &self,
        folder: PathBuf,
        file: &File,
        signed: &[u8],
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
        Downloader::for_update(folder.clone(), self.clone())?
            .fetch_wanted(&[wanted], file.size.saturating_mul(2), progress, &cancel)
            .await?;
        keep_whole(&folder, OFFER, signed)
    }
}

fn signed_answer(path: &Path, accepted: u64) -> Option<Answer> {
    let mut signed = Vec::new();
    let most = u64::try_from(MAX_BYTES).ok()? + 1;
    let offer = platform::model_file(path).ok()?;
    offer.take(most).read_to_end(&mut signed).ok()?;
    Answer::open(
        &signed,
        &ProductIdentity::ACTIVE,
        accepted,
        ed25519,
        slh_dsa,
    )
    .ok()
}

/// Publishing a whole file may first unlink its predecessor. Alternate names so even a
/// failed replacement leaves the newest verified answer alone.
const REVIEWS: [&str; 2] = ["reviews", "reviews-2"];

fn latest(folder: &Path, accepted: u64) -> Option<(usize, Answer)> {
    let _held = hold(folder).ok()?;
    REVIEWS
        .iter()
        .enumerate()
        .filter_map(|(slot, name)| Some((slot, signed_answer(&folder.join(name), accepted)?)))
        .max_by_key(|(_, answer)| answer.serial)
}

pub(crate) fn keep_reviews(
    profile: &Path,
    serial: u64,
    signed: &[u8],
) -> Result<(), DownloadError> {
    let folder = profile.join(REVIEWS_FOLDER);
    let slot = match latest(&folder, 0) {
        Some((_, current)) if current.serial >= serial => return Ok(()),
        Some((slot, _)) => 1 - slot,
        None => 0,
    };
    keep_whole(&folder, REVIEWS[slot], signed)
}

/// The file can be newer than settings if a save was interrupted after publication.
pub(crate) fn reviews(
    profile: &Path,
    state: &mut crate::config::UpdateState,
) -> Option<Vec<String>> {
    let (_, answer) = latest(&profile.join(REVIEWS_FOLDER), state.serial)?;
    if answer.serial > state.serial {
        state.serial = answer.serial;
        state.checked = None;
        state.newer = answer
            .newer(&running(), &system())
            .map(|_| answer.version.clone());
    }
    Some(reviewed_models(answer))
}

pub(crate) fn reviewed_models(mut answer: Answer) -> Vec<String> {
    if answer.version.cmp_precedence(&running()).is_lt() {
        answer
            .claude_models
            .extend(BUILT_INS.iter().copied().map(str::to_owned));
    }
    answer.claude_models
}

/// What the signed offer names for this copy: its version, the file for this
/// computer, and where that file is kept. None once this copy has reached that version.
fn offered(folder: &Path, accepted: u64) -> Option<(Version, File, PathBuf)> {
    let answer = signed_answer(&folder.join(OFFER), accepted)?;
    let file = answer.newer(&running(), &system())?.clone();
    let path = folder.join(&file.sha256).join(platform::UPDATE_FILE);
    Some((answer.version, file, path))
}

/// The newer version an earlier run left whole in `folder`, for a brain to say so from its
/// start: what the signed offer names, when a file is where a download is put only once it
/// passed its check, in a folder that is the download's own. Nothing is read or hashed here; an
/// install checks it all again.
pub(crate) fn kept(folder: &Path, accepted: u64) -> Option<(Version, File)> {
    let _held = hold(folder).ok()?;
    let (version, file, path) = offered(folder, accepted)?;
    platform::ModelFiles::open(path.parent()?, &[platform::UPDATE_FILE]).ok()?;
    Some((version, file))
}

/// Opens `file`, the download kept at `path`, with every folder above it held, so that nothing
/// changes it before it runs: none unless it has the size and SHA-256 the signed offer names,
/// read from the handle this returns.
fn whole(file: &File, path: &Path) -> Option<platform::ModelFiles> {
    let mut held = platform::ModelFiles::open(path.parent()?, &[platform::UPDATE_FILE]).ok()?;
    platform::check_pin(held.files.first_mut()?, file.size, &file.sha256, None).ok()?;
    Some(held)
}

/// Starts the installer for the newer version `profile` holds, with `run`, which is given the
/// file, the handle that holds it and the [`LOCK`] for the installer to inherit: true once it
/// runs. Nothing is looked at while an erase is owed or its marker can't be read: Delete
/// everything comes first. Nor while another install holds the lock. This is the moment of use, so
/// everything is asked again here: the switch unless the person pressed Restart to update, the
/// signed offer ([`offered`]) and the file's size and SHA-256 ([`whole`]). A file whose
/// installer was started [`constants::UPDATE_INSTALL_TRIES`] times already is left for the
/// next version, before a byte of it is read, and each start is counted before it runs, so an
/// installer that keeps ending badly can't be run at every start.
/// A press whose installer didn't run leaves [`PRESSED`], which the next start takes instead
/// of installing: that start only opens Kumochi again, and the other try is a later start's.
/// A copy of exactly the version its offer names is what that file installs, so it uses up
/// the file's tries, whatever the switch says: an older copy a person puts back then doesn't
/// install the same file again by itself. A copy above that version skipped the file, and
/// counts nothing.
pub(crate) fn install(
    config: &Config,
    profile: &platform::SessionLock,
    asked: Install,
    run: impl FnOnce(&Path, &std::fs::File, std::fs::File) -> std::io::Result<()>,
) -> bool {
    if !matches!(crate::erase::owed_profile(profile), Ok(None)) {
        return false;
    }
    let (mut state, folder) = (config.update_state(), profile.data_dir().join(FOLDER));
    let Ok(_held) = hold(&folder) else {
        return false;
    };
    drop(reviews(profile.data_dir(), &mut state));
    let Some(answer) = signed_answer(&folder.join(OFFER), state.serial) else {
        return false;
    };
    let own = running();
    let Some(file) = answer.newer(&own, &system()) else {
        let same = answer.version.cmp_precedence(&own).is_eq();
        let installed = answer.files.get(&system()).filter(|_| same);
        let spent = installed.map(|file| (file.sha256.clone(), constants::UPDATE_INSTALL_TRIES));
        if spent.is_some() && state.tried != spent {
            state.tried = spent;
            let saved = config.stage_update(&state);
            if let Err(error) = saved.and_then(|pending| pending.write_for(profile)) {
                tracing::warn!(%error, "an installed version's tries weren't used up");
            }
        }
        return false;
    };
    if asked == Install::Start && !config.auto_update() {
        return false;
    }
    let Ok(lock) = platform::open_alone(&folder.join(LOCK)) else {
        return false;
    };
    let pressed = folder.join(PRESSED);
    if std::fs::remove_file(&pressed).is_ok() && asked == Install::Start {
        return false;
    }
    let path = folder.join(&file.sha256).join(platform::UPDATE_FILE);
    let before = state.tried.take().filter(|(of, _)| *of == file.sha256);
    let count = before.map_or(0, |(_, count)| count);
    if count >= constants::UPDATE_INSTALL_TRIES {
        return false;
    }
    let Some(held) = whole(file, &path) else {
        return false;
    };
    // With the switch off no start installs by itself, so only a press with it on is marked.
    let marked = asked == Install::Pressed && config.auto_update();
    if marked && std::fs::File::create_new(&pressed).is_err() {
        return false;
    }
    state.tried = Some((file.sha256.clone(), count + 1));
    let counted = config
        .stage_update(&state)
        .and_then(|pending| pending.write_for(profile));
    let ran = counted.is_ok() && run(&path, &held.files[0], lock).is_ok();
    if ran
        && marked
        && let Err(error) = std::fs::remove_file(&pressed)
    {
        tracing::warn!(%error, "the mark of a pressed install stays for the next start");
    }
    ran
}

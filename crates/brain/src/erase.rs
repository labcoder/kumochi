//! Delete everything (OSC-917): the maintenance start that erases a profile.
//!
//! The running brain records the erase as owed with a marker in the local product folder. Every
//! start reads it under the profile lock before anything opens, and while one stands the start
//! erases: credentials through their authority, then every other file in the local and roaming
//! product folders. The markers go last, only once a fresh listing finds nothing but the locks
//! the running processes hold and, when kept, the speech models and their listing. Each owner's
//! own deletion is used: the vault's sweep, the checked delete through handles, the model
//! storage's unlink.

use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kumochi_protocol::constants::{
    AUTHORITY_FILE, CLAUDE_CODE_DELETING, CLAUDE_CODE_DIR, CLAUDE_CODE_LOCK, CONFIG_FILE,
    ENGINE_DIR, LEGACY_STORE_FILE, LOGS_DIR, SEAL_CONTAINER, SESSION_LOCK, SHELL_LOCK, STORE_FILE,
    SVG_CONTAINER, VOICE_CONTAINER,
};
use kumochi_protocol::message::{Category, Remaining, ThreadId};
use kumochi_protocol::voice::{MODELS_DIR, VoicePart};

use crate::config::Config;
use crate::connections::vault::Vault;
use crate::connections::vault::erase::Erased;
use crate::platform::credential::{CredentialStore, PasteStage};
use crate::platform::{self, EraseFiles, Removal, SessionLock, Untrusted};

/// Pending: the erase is owed. Proved: it's owed and its credentials are proved gone. One name
/// per model choice, so the choice survives a crash; both of one choice may stand after a crash
/// between making the proof and removing the last marker.
const KEEP_PENDING: &str = "erase-keep-models.pending";
const REMOVE_PENDING: &str = "erase-remove-models.pending";
const KEEP_PROVED: &str = "erase-keep-models.proved";
const REMOVE_PROVED: &str = "erase-remove-models.proved";
const REMOVE_PROOF_STAGE: &str = "erase-remove-models.proof-stage";
const MARKERS: [&str; 4] = [KEEP_PENDING, REMOVE_PENDING, KEEP_PROVED, REMOVE_PROVED];
/// How long a file another process still holds may take to lose its name [guess]. It bounds
/// when another pass starts, not one slow call.
const SETTLE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(100);

/// Whether an owed erase keeps the downloaded speech models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Models {
    Keep,
    Remove,
}

/// The wire carries the choice as one bit: true removes the models.
impl From<bool> for Models {
    fn from(remove: bool) -> Self {
        if remove { Self::Remove } else { Self::Keep }
    }
}

impl Models {
    const fn pending(self) -> &'static str {
        match self {
            Self::Keep => KEEP_PENDING,
            Self::Remove => REMOVE_PENDING,
        }
    }

    const fn proved(self) -> &'static str {
        match self {
            Self::Keep => KEEP_PROVED,
            Self::Remove => REMOVE_PROVED,
        }
    }
}

/// An erase the markers say is owed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Owed {
    pub(crate) models: Models,
    /// The credentials are proved gone, and this many generation names other profiles wrote were
    /// left; only their authority's files may be left.
    proved: Option<u32>,
}

/// Where the settings live: in the local product folder itself, as on the Mac, or in a roaming
/// product folder apart from it, as on Windows.
#[derive(Debug)]
pub(crate) enum Settings {
    Local,
    Apart(PathBuf),
}

impl Settings {
    /// `Local` when `settings` is the local product folder `local`, otherwise `Apart`.
    pub(crate) fn of(settings: PathBuf, local: &Path) -> Self {
        if same(&settings, local) {
            Self::Local
        } else {
            Self::Apart(settings)
        }
    }

    /// The folder that holds the settings of the local product folder `local`.
    pub(crate) fn dir<'a>(&'a self, local: &'a Path) -> &'a Path {
        match self {
            Self::Local => local,
            Self::Apart(roaming) => roaming,
        }
    }
}

/// The folders an erase empties besides the local product folder, which is the profile lock's.
#[derive(Debug)]
pub(crate) struct Profile {
    /// The folder that holds the settings.
    pub(crate) settings: Settings,
    /// The folder Claude Code's sign-in folder is made in. Erasing refuses unless it's the local
    /// product folder, so nothing outside the profile is reached through it.
    pub(crate) claude: PathBuf,
    /// The real home Claude Code's launches are told of, under which each question leaves a
    /// log; none where they're told of none. One that couldn't be read names no log, so
    /// Claude Code's folder stays.
    pub(crate) home: io::Result<Option<PathBuf>>,
    /// Where Claude Code keeps this profile's sign-in outside Kumochi's folder, if it does.
    pub(crate) keychain: Option<std::sync::Arc<dyn platform::claude::Keychain>>,
}

impl Profile {
    /// Whether an erase of `local` may use these folders: Claude Code's is `local` itself, and
    /// a roaming folder apart from it neither holds `local` nor sits inside it.
    pub(crate) fn fits(&self, local: &Path) -> bool {
        same(&self.claude, local)
            && match &self.settings {
                Settings::Local => true,
                Settings::Apart(roaming) => !within(roaming, local) && !within(local, roaming),
            }
    }
}

/// The erase owed in `local`, if any. A marker that can't be read or trusted, or markers for both
/// choices, is an error: never "nothing owed".
///
/// # Errors
/// The markers' refusal.
pub(crate) fn owed(local: &Path) -> Result<Option<Owed>, Untrusted> {
    let _held = match platform::hold_chain(local) {
        Err(Untrusted::Missing) => return Ok(None),
        held => held?,
    };
    decide(|name| {
        platform::marker(&local.join(name))?
            .map(|marker| marker.len())
            .transpose()
            .map_err(|_| Untrusted::Io)
    })
}

/// [`owed`] in the product folder custody holds, read through its held chain. Under custody that
/// folder can't be missing, so a chain that no longer passes is an error, never nothing owed.
///
/// # Errors
/// The markers' or the chain's refusal.
pub(crate) fn owed_held(lock: &platform::InstanceLock) -> Result<Option<Owed>, Untrusted> {
    decide(|name| lock.marker_len(name))
}

/// What the markers say is owed, given each one's length as `len` reads it.
fn decide(
    mut len: impl FnMut(&str) -> Result<Option<u64>, Untrusted>,
) -> Result<Option<Owed>, Untrusted> {
    let mut found = [None; MARKERS.len()];
    for (found, name) in found.iter_mut().zip(MARKERS) {
        *found = len(name)?;
    }
    let [keep, remove, keep_proved, remove_proved] = found;
    let models = match (
        keep.or(keep_proved).is_some(),
        remove.or(remove_proved).is_some(),
    ) {
        (true, true) => return Err(Untrusted::Unsafe),
        (true, false) => Models::Keep,
        (false, true) => Models::Remove,
        (false, false) => return Ok(None),
    };
    Ok(Some(Owed {
        models,
        // A proof is one byte longer than the count it found, so a resume never asks the store
        // again, and an empty one, left by a stop before its length was set, proves nothing: the
        // authority is deleted only after the length is, so the erase can verify again.
        proved: keep_proved
            .or(remove_proved)
            .and_then(|len| len.checked_sub(1))
            .map(|count| u32::try_from(count).unwrap_or(u32::MAX)),
    }))
}

/// Records an erase as owed, made and flushed before the brain answers that it will happen.
///
/// # Errors
/// The marker's refusal: then the erase isn't owed, or may be, and the caller fails closed.
#[cfg(all(test, any(windows, target_os = "macos")))]
pub(crate) fn mark(local: &Path, models: Models) -> Result<(), Untrusted> {
    let _held = platform::hold_chain(local)?;
    platform::mark(&local.join(models.pending()))
}

/// Records consent for the profile that the running brain holds.
pub(crate) fn mark_profile(profile: &SessionLock, models: Models) -> Result<(), Untrusted> {
    EraseFiles(profile).mark_len(models.pending(), 0)
}

/// Reads the same profile [`mark_profile`] writes, including after a failed write.
pub(crate) fn owed_profile(profile: &SessionLock) -> Result<Option<Owed>, Untrusted> {
    profile
        .custody()
        .map_or_else(|| owed(profile.data_dir()), owed_held)
}

/// Proof from this maintenance run that only marker removal remains. A final unlink can
/// succeed before its flush fails, so absence alone cannot reconstruct this proof.
#[derive(Default)]
pub(crate) struct Finalization(Option<(Models, u32)>);

impl Finalization {
    pub(crate) fn resume(
        &mut self,
        profile: &SessionLock,
        requested: Models,
    ) -> Option<Result<u32, Remaining>> {
        let (swept, others) = self.0?;
        let files = EraseFiles(profile);
        let Ok(_held) = files.hold_folder(files.local()) else {
            return Some(Err(left(Category::Other)));
        };
        if files.check_session_lock(SESSION_LOCK).is_err() {
            return Some(Err(left(Category::Other)));
        }
        if swept == Models::Keep {
            let Ok(owed) = owed_profile(profile) else {
                return Some(Err(left(Category::Other)));
            };
            if requested == Models::Remove || owed.is_some_and(|owed| owed.models == Models::Remove)
            {
                if publish_remove_proof(&files, owed, others).is_err() {
                    return Some(Err(left(Category::Models)));
                }
                self.0 = None;
                return None;
            }
            if files.unmark(REMOVE_PROOF_STAGE).is_err() {
                return Some(Err(left(Category::Other)));
            }
        }
        Some(self.finish(|name| files.unmark(name)))
    }

    fn finish(
        &mut self,
        mut remove: impl FnMut(&str) -> Result<(), Untrusted>,
    ) -> Result<u32, Remaining> {
        let (models, others) = self.0.expect("the completed sweep left a proof");
        for name in [models.pending(), models.proved()] {
            if remove(name).is_err() {
                return Err(left(Category::Other));
            }
        }
        self.0 = None;
        Ok(others)
    }
}

/// Publishes the old credential proof with the new model choice before the second sweep.
fn publish_remove_proof(
    files: &EraseFiles<'_>,
    owed: Option<Owed>,
    others: u32,
) -> Result<(), Untrusted> {
    let len = u64::from(others) + 1;
    match owed {
        None => {
            files.mark_len(REMOVE_PROOF_STAGE, len)?;
            files.rename_marker(REMOVE_PROOF_STAGE, REMOVE_PROVED)
        }
        Some(Owed {
            proved: Some(count),
            ..
        }) if count == others => {
            choose_removal(files)?;
            files.mark_len(REMOVE_PROVED, len)
        }
        _ => Err(Untrusted::Unsafe),
    }
}

/// Deletes the voice, sealing and drawing workers' container profiles through `delete`, each even
/// when another fails.
///
/// # Errors
/// The first failure.
pub(crate) fn forget_containers(
    delete: impl Fn(&str) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let voice = delete(VOICE_CONTAINER);
    let seal = delete(SEAL_CONTAINER);
    let svg = delete(SVG_CONTAINER);
    voice.and(seal).and(svg)
}

fn left(category: Category) -> Remaining {
    let mut remaining = Remaining::default();
    remaining.add(category);
    remaining
}

/// Erases the profile `lock` holds, which must owe an erase, and removes its markers once
/// nothing is left. It blocks; it runs at start, before logging, the store or the vault open.
/// `models` is Try again's choice: `Remove` turns an owed erase that keeps the models into one that
/// removes them; `Keep` leaves the recorded choice. `forget_container` deletes the workers'
/// containers ([`forget_containers`]), which are outside these folders.
///
/// # Errors
/// What's still on this computer. A complete erase answers how many generation names other
/// profiles wrote its proof found in the credential store, never touched; the proof's length,
/// one more than that count, keeps it for a resume, which never asks the store again.
#[expect(
    clippy::too_many_arguments,
    reason = "the maintenance owner keeps finalization across attempts"
)]
pub(crate) fn run<S: CredentialStore>(
    lock: &Arc<SessionLock>,
    profile: &Profile,
    models: Models,
    credentials: S,
    stage: PasteStage,
    service: &str,
    forget_container: impl FnOnce() -> std::io::Result<()>,
    finalization: &mut Finalization,
) -> Result<u32, Remaining> {
    let mut refused = Remaining::default();
    refused.add(Category::Other);
    let files = EraseFiles(lock);
    let local = files.local();
    let Ok(_held) = files.hold_folder(local) else {
        return Err(refused);
    };
    if !profile.fits(local)
        || (lock.custody().is_some() && !matches!(profile.settings, Settings::Local))
    {
        return Err(refused);
    }
    if models == Models::Remove && choose_removal(&files).is_err() {
        // The models are still left and owed as kept, so the shell goes on offering the choice.
        refused.add(Category::Models);
        return Err(refused);
    }
    let Ok(Some(owed)) = owed_profile(lock) else {
        return Err(refused);
    };
    let settings = profile.settings.dir(local);
    let mut remaining = Remaining::default();
    // Written over the old settings before anything goes, so a retry after a crash still knows
    // what to keep. None: what's kept can't be told, so the models and their settings stay.
    let kept = match owed.models {
        Models::Remove => Some(Vec::new()),
        Models::Keep => kept_parts(&files, settings).filter(|kept| {
            kept.is_empty()
                || files
                    .replace_settings(&settings.join(CONFIG_FILE), listing(kept).as_bytes())
                    .is_ok()
        }),
    };
    if kept.is_none() {
        remaining.add(Category::Models);
    }
    // A resumed proof is flushed again too: its length may be visible before it's durable, and
    // the authority goes only once the proof is.
    let others = owed
        .proved
        .or_else(
            || match Vault::erase(credentials, stage, service, Arc::clone(lock)) {
                Erased::Clean { others } => Some(others),
                Erased::Remains => None,
            },
        )
        .filter(|&others| {
            files
                .mark_len(owed.models.proved(), u64::from(others) + 1)
                .is_ok()
        });
    let proved = others.is_some();
    if !proved {
        remaining.add(Category::Connections);
    }
    if forget_container().is_err() {
        remaining.add(Category::Logs);
    }
    // Holding Claude Code's own lock, opened or made without following a link, keeps any lane
    // and any other brain out while its folder goes. An empty lock file holds no data: it stays,
    // like the profile's lock, and is never reported. One with something in it is Claude's data.
    let claude_lock = ClaudeLock::take(&files, &local.join(CLAUDE_CODE_LOCK));
    let claude = claude_lock.is_some();
    let rules = Rules {
        proved,
        claude,
        home: &profile.home,
        keychain: profile.keychain.as_deref(),
        empty_claude_lock: claude_lock.as_ref().is_some_and(|lock| {
            lock.0
                .0
                .metadata()
                .is_ok_and(|metadata| metadata.len() == 0)
        }),
        kept: kept.as_deref(),
        settings: &profile.settings,
        logs: if lock.custody().is_some() {
            Logs::Empty
        } else {
            Logs::Remove
        },
    };
    let pass = settle(Instant::now() + SETTLE, || {
        let mut pass = Pass::default();
        sweep_local(&files, &rules, &mut pass);
        if let Settings::Apart(roaming) = &profile.settings {
            sweep_roaming(&files, roaming, rules.kept, &mut pass);
        }
        pass
    });
    for category in Category::ALL {
        if pass.remaining.contains(category) {
            remaining.add(category);
        }
    }
    if pass.attempted && pass.remaining.is_empty() {
        // Nothing was left to see, but no pass found nothing to do.
        remaining.add(Category::Other);
    }
    if remaining.is_empty()
        && let Some(others) = others
    {
        finalization.0 = Some((owed.models, others));
        return finalization.finish(|name| files.unmark(name));
    }
    Err(remaining)
}

/// Changes an owed erase that keeps the models to one that removes them. One marker is renamed,
/// so a stop at any point leaves exactly one choice owed; a proof keeps its count. Removing is
/// never changed back: the models may already be gone.
fn choose_removal(files: &EraseFiles<'_>) -> Result<(), Untrusted> {
    if owed_profile(files.0)?.is_none_or(|owed| owed.models == Models::Remove) {
        return Ok(());
    }
    let (from, to) = if files.marker_len(KEEP_PROVED)?.is_some() {
        // A proof standing alone is how a crash between the two leaves them.
        files.unmark(KEEP_PENDING)?;
        // Its name must be gone too, or the rename would leave both choices owed.
        if files.marker_len(KEEP_PENDING)?.is_some() {
            return Err(Untrusted::Io);
        }
        (KEEP_PROVED, REMOVE_PROVED)
    } else {
        (KEEP_PENDING, REMOVE_PENDING)
    };
    files.rename_marker(from, to)
}

/// Sweeps until a pass finds nothing to delete, starting no pass once `deadline` has passed,
/// and returns the last pass.
fn settle(deadline: Instant, mut sweep: impl FnMut() -> Pass) -> Pass {
    loop {
        let pass = sweep();
        if !pass.attempted {
            return pass;
        }
        std::thread::sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
        if Instant::now() >= deadline {
            return pass;
        }
    }
}

/// Whether an erase of `local` could keep the models with the settings in `settings` as they
/// stand: not while the settings or a part can't be read, since what's kept couldn't be told and
/// the erase couldn't finish until they could.
pub(crate) fn can_keep_models(profile: &SessionLock, settings: &Path) -> bool {
    kept_parts(&EraseFiles(profile), settings).is_some()
}

/// The speech parts to keep: those the settings list as installed, which were verified when they
/// were, and whose files are all still there. Nothing unlisted is adopted. None when the
/// settings or a part can't be read; with no models folder there's nothing to keep, so the
/// settings aren't read.
fn kept_parts(files: &EraseFiles<'_>, roaming: &Path) -> Option<Vec<VoicePart>> {
    let models = files.local().join(MODELS_DIR);
    if files.absent(&models) {
        return Some(Vec::new());
    }
    let _held = match files.hold_folder(roaming) {
        Err(Untrusted::Missing) => return Some(Vec::new()),
        held => held.ok()?,
    };
    // The settings must be a plain file of their own before what they list is believed, and are
    // read through the handle that checked them.
    let Some(text) = files
        .plain(&roaming.join(CONFIG_FILE))
        .ok()?
        .map(std::io::read_to_string)
        .transpose()
        .ok()?
    else {
        return Some(Vec::new());
    };
    let config = Config::parse(&text, ThreadId(0))?;
    let mut kept = Vec::new();
    for part in config.installed() {
        if crate::runtime::voice::whole_with(&models, part, |dir, names| {
            files.model_files(dir, names)
        })
        .ok()?
        {
            kept.push(part);
        }
    }
    Some(kept)
}

/// What a sweep may leave and must not touch.
struct Rules<'a> {
    proved: bool,
    /// This erase holds Claude Code's lock.
    claude: bool,
    /// [`Profile::home`].
    home: &'a io::Result<Option<PathBuf>>,
    /// [`Profile::keychain`].
    keychain: Option<&'a dyn platform::claude::Keychain>,
    /// The lock it holds is empty, so its file may stay.
    empty_claude_lock: bool,
    /// None: the models can't be told apart, so they stay.
    kept: Option<&'a [VoicePart]>,
    /// Where the settings are: in the local folder, its sweep treats them as the roaming one does.
    settings: &'a Settings,
    logs: Logs,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Logs {
    /// The parent-bound shell's retained lock still checks this directory at the next READY.
    Empty,
    Remove,
}

/// One pass over the folders: what it found left, and whether it tried to delete anything.
#[derive(Default)]
struct Pass {
    remaining: Remaining,
    attempted: bool,
}

impl Pass {
    fn remove(&mut self, files: &EraseFiles<'_>, path: &Path, category: Category, mode: Removal) {
        self.attempted = true;
        let removed = files.remove(path, mode);
        #[cfg(all(test, target_os = "macos"))]
        if removed.is_ok() {
            platform::paused(path);
        }
        if removed.is_err() || !files.absent(path) {
            self.remaining.add(category);
        }
    }
}

/// Deletes everything in the local folder but the held locks, the markers and what the rules
/// keep.
fn sweep_local(files: &EraseFiles<'_>, rules: &Rules<'_>, pass: &mut Pass) {
    if files.check_session_lock(SESSION_LOCK).is_err() {
        pass.remaining.add(Category::Other);
        return;
    }
    // What Claude Code keeps outside its folder goes first, whether or not the folder is still
    // there: the keychain names need only its path. While any of it stays, so do the folder and
    // the marker of a Disconnect that didn't finish.
    let outside = !rules.claude || forget_outside(files, rules.home, rules.keychain).is_ok();
    if !outside {
        pass.remaining.add(Category::ClaudeSignIn);
    }
    let local = files.local();
    let Ok(entries) = files.names(local) else {
        pass.remaining.add(Category::Other);
        return;
    };
    for entry in entries {
        let Some(name) = entry.ok().and_then(|name| name.into_string().ok()) else {
            pass.remaining.add(Category::Other);
            continue;
        };
        let path = local.join(&name);
        match keep_bookkeeping(files, &path, &name, rules) {
            Ok(false) => {}
            Ok(true) => continue,
            Err(_) => {
                pass.remaining.add(Category::Other);
                continue;
            }
        }
        let category = category(&name);
        let Ok(models) = files.named_entry(local, OsStr::new(&name), MODELS_DIR) else {
            pass.remaining.add(Category::Models);
            continue;
        };
        if models || category == Category::Models {
            if !models || matches!(rules.kept, Some([])) {
                pass.remove(files, &path, Category::Models, Removal::ModelOrLog);
            } else if let Some(kept) = rules.kept {
                keep_only(files, &path, kept, pass);
            }
        } else if (category == Category::Connections && !rules.proved)
            || (category == Category::ClaudeSignIn && !rules.claude)
        {
            pass.remaining.add(category);
        } else if matches!(rules.settings, Settings::Local) && starts(&name, CONFIG_FILE) {
            sweep_setting(files, &path, rules.kept, pass);
        } else if is(&name, LOGS_DIR) && rules.logs == Logs::Empty {
            sweep_logs(files, &path, pass);
        } else if (is(&name, CLAUDE_CODE_DIR) || is(&name, CLAUDE_CODE_DELETING)) && !outside {
            // The launch folders' names are the only keys to the logs that stayed, and either
            // one says a sign-in's entries may still be there.
        } else {
            // A log another process still writes loses its name at once, as a model does.
            let removal = if is(&name, LOGS_DIR) {
                Removal::ModelOrLog
            } else {
                Removal::Tree
            };
            pass.remove(files, &path, category, removal);
        }
    }
}

/// Deletes what Claude Code keeps outside its folder for this profile, as a Disconnect does: its
/// sign-in's keychain entries, each by its exact name, and the log each launch folder still in
/// the folder left under the real home. The launch folders' names are the only keys to those
/// logs, so the caller, which holds Claude Code's lock, keeps the folder when this fails.
fn forget_outside(
    files: &EraseFiles<'_>,
    home: &io::Result<Option<PathBuf>>,
    keychain: Option<&dyn platform::claude::Keychain>,
) -> Result<(), Untrusted> {
    let local = files.local();
    let folder = local.join(CLAUDE_CODE_DIR);
    if let Some(keychain) = keychain {
        let refused = crate::engines::claude_code::lane::remove_entries(keychain, local).is_err();
        // A keychain that gives no answer holds up only a profile that shows a sign-in may have
        // been kept: its folder, or the marker of a Disconnect that didn't finish. Someone who
        // never used Claude Code isn't kept from an erase by a locked keychain. Accepted: after
        // a folder deleted by hand, an entry can then stay unreported.
        let kept = !files.absent(&folder) || !files.absent(&local.join(CLAUDE_CODE_DELETING));
        if refused && kept {
            return Err(Untrusted::Io);
        }
    }
    if matches!(home, Ok(None)) {
        return Ok(());
    }
    let engine = folder.join(ENGINE_DIR);
    // Nothing at the engine folder's name, or a plain file there, holds no launch, so no log
    // and no need of the home.
    if files.absent(&engine) || matches!(files.plain(&engine), Ok(Some(_))) {
        return Ok(());
    }
    let Ok(Some(home)) = home else {
        return Err(Untrusted::Io);
    };
    let names = files.names(&engine)?;
    crate::engines::claude_code::lane::remove_logs(local, home, names, || files.check().is_ok())
}

fn keep_bookkeeping(
    files: &EraseFiles<'_>,
    path: &Path,
    name: &str,
    rules: &Rules<'_>,
) -> Result<bool, Untrusted> {
    for expected in [SESSION_LOCK]
        .into_iter()
        .chain(MARKERS)
        .chain(rules.empty_claude_lock.then_some(CLAUDE_CODE_LOCK))
    {
        if files.named_entry(files.local(), OsStr::new(name), expected)? {
            return Ok(true);
        }
    }
    if shell_lock_name(name) {
        files.held_shell_lock(path)
    } else {
        Ok(false)
    }
}

fn sweep_logs(files: &EraseFiles<'_>, logs: &Path, pass: &mut Pass) {
    if matches!(files.plain(logs), Ok(Some(_))) {
        pass.remove(files, logs, Category::Logs, Removal::ModelOrLog);
        return;
    }
    let _held = match files.hold_model_folder(logs) {
        Ok(held) => held,
        Err(Untrusted::Missing) => return,
        Err(_) => {
            pass.remaining.add(Category::Logs);
            return;
        }
    };
    let entries = match files.names(logs) {
        Ok(entries) => entries,
        Err(Untrusted::Missing) => return,
        Err(_) => {
            pass.remaining.add(Category::Logs);
            return;
        }
    };
    for entry in entries {
        match entry {
            Ok(name) => pass.remove(files, &logs.join(name), Category::Logs, Removal::ModelOrLog),
            Err(_) => pass.remaining.add(Category::Logs),
        }
    }
}

/// Deletes every entry under `models` that isn't a kept part's manifest file.
fn keep_only(files: &EraseFiles<'_>, models: &Path, kept: &[VoicePart], pass: &mut Pass) {
    let Ok(_held) = files.hold_model_folder(models) else {
        pass.remaining.add(Category::Models);
        return;
    };
    let Ok(parts) = files.names(models) else {
        pass.remaining.add(Category::Models);
        return;
    };
    for name in parts {
        let Ok(name) = name else {
            pass.remaining.add(Category::Models);
            continue;
        };
        let path = models.join(&name);
        let kept = match match_model(
            files,
            models,
            &name,
            kept.iter().map(|part| (part.dir(), part)),
        ) {
            Ok(Some(kept)) => kept,
            Ok(None) => {
                pass.remove(files, &path, Category::Models, Removal::ModelOrLog);
                continue;
            }
            Err(_) => {
                pass.remaining.add(Category::Models);
                continue;
            }
        };
        let manifest: Vec<&str> = kept
            .files()
            .map(|file| file.name)
            .chain(kept.natives().iter().map(|file| file.name))
            .collect();
        let Ok(_part) = files.hold_model_folder(&path) else {
            pass.remaining.add(Category::Models);
            continue;
        };
        let Ok(entries) = files.names(&path) else {
            pass.remaining.add(Category::Models);
            continue;
        };
        for name in entries {
            let Ok(name) = name else {
                pass.remaining.add(Category::Models);
                continue;
            };
            match match_model(files, &path, &name, manifest.iter().map(|&kept| (kept, ()))) {
                Ok(Some(())) => {}
                Ok(None) => pass.remove(
                    files,
                    &path.join(name),
                    Category::Models,
                    Removal::ModelOrLog,
                ),
                Err(_) => pass.remaining.add(Category::Models),
            }
        }
    }
}

fn match_model<'a, T>(
    files: &EraseFiles<'_>,
    folder: &Path,
    listed: &OsStr,
    candidates: impl Iterator<Item = (&'a str, T)>,
) -> Result<Option<T>, Untrusted> {
    for (name, matched) in candidates {
        if files.named_entry(folder, listed, name)? {
            return Ok(Some(matched));
        }
    }
    Ok(None)
}

/// Empties the roaming folder in place, except for the kept models' listing. Settings whose
/// models can't be told apart stay with them.
fn sweep_roaming(
    files: &EraseFiles<'_>,
    roaming: &Path,
    kept: Option<&[VoicePart]>,
    pass: &mut Pass,
) {
    let Some(kept) = kept else {
        pass.remaining.add(Category::Settings);
        return;
    };
    let _held = match files.hold_folder(roaming) {
        Err(Untrusted::Missing) => return,
        Err(_) => {
            pass.remaining.add(Category::Settings);
            return;
        }
        Ok(held) => held,
    };
    let Ok(entries) = files.names(roaming) else {
        pass.remaining.add(Category::Settings);
        return;
    };
    for name in entries {
        let Ok(name) = name else {
            pass.remaining.add(Category::Settings);
            continue;
        };
        sweep_setting(files, &roaming.join(name), Some(kept), pass);
    }
}

/// Deletes one settings entry, except the kept models' listing; settings whose models can't be
/// told apart stay with them.
fn sweep_setting(files: &EraseFiles<'_>, path: &Path, kept: Option<&[VoicePart]>, pass: &mut Pass) {
    let Some(kept) = kept else {
        pass.remaining.add(Category::Settings);
        return;
    };
    let config = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| is(name, CONFIG_FILE));
    if config && !kept.is_empty() {
        // Its listing is all that says what's kept, so one that differs stays, reported.
        if !only_listing(files, path, kept) {
            pass.remaining.add(Category::Settings);
        }
        return;
    }
    pass.remove(files, path, Category::Settings, Removal::Tree);
}

/// The settings that list `kept` as installed, and nothing else.
fn listing(kept: &[VoicePart]) -> String {
    let names: Vec<String> = kept
        .iter()
        .map(|part| format!("{:?}", part.dir()))
        .collect();
    format!("[voice]\ninstalled = [{}]\n", names.join(", "))
}

fn only_listing(files: &EraseFiles<'_>, path: &Path, kept: &[VoicePart]) -> bool {
    matches!(files.plain(path), Ok(Some(file)) if std::io::read_to_string(&file).is_ok_and(|text| text == listing(kept)))
}

fn shell_lock_name(name: &str) -> bool {
    let Some(rest) = name
        .get(..SHELL_LOCK.len())
        .filter(|head| head.eq_ignore_ascii_case(SHELL_LOCK))
        .and_then(|_| name.get(SHELL_LOCK.len()..))
    else {
        return false;
    };
    rest.rsplit_once('.').is_some_and(|(session, suffix)| {
        suffix.eq_ignore_ascii_case("lock")
            && (session.is_empty()
                || session.strip_prefix('-').is_some_and(|id| {
                    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
                }))
    })
}

/// Claude Code's lock, held for this erase. Dropping unlocks it, so a handle another process
/// inherited can't keep it held after the erase.
struct ClaudeLock(platform::UnlockOnDrop);

impl ClaudeLock {
    /// The lock file opened or made without following a link, locked without waiting.
    fn take(files: &EraseFiles<'_>, path: &Path) -> Option<Self> {
        let file = files.plain_lock(path).ok()?;
        file.try_lock().ok()?;
        Some(Self(platform::UnlockOnDrop(file)))
    }
}

/// Product names compare as the file system does: without case.
fn is(name: &str, product: &str) -> bool {
    name.eq_ignore_ascii_case(product)
}

fn starts(name: &str, product: &str) -> bool {
    name.get(..product.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(product))
}

fn category(name: &str) -> Category {
    if starts(name, STORE_FILE) || starts(name, LEGACY_STORE_FILE) {
        Category::History
    } else if starts(name, AUTHORITY_FILE) {
        Category::Connections
    } else if starts(name, CLAUDE_CODE_DIR) {
        Category::ClaudeSignIn
    } else if is(name, LOGS_DIR) {
        Category::Logs
    } else if is(name, MODELS_DIR) {
        Category::Models
    } else {
        Category::Other
    }
}

fn same(a: &Path, b: &Path) -> bool {
    within(a, b) && within(b, a)
}

/// Whether `inner` is `outer` or inside it, comparing names without case.
fn within(inner: &Path, outer: &Path) -> bool {
    let name = |component: Component<'_>| component.as_os_str().to_string_lossy().to_lowercase();
    let mut inner = inner.components().map(name);
    outer
        .components()
        .map(name)
        .all(|part| inner.next() == Some(part))
}

pub(crate) mod uninstall;

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;

#[cfg(test)]
mod policy_tests;

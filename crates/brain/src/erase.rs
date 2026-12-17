//! Delete everything (OSC-917): the maintenance start that erases a profile.
//!
//! The running brain records the erase as owed with a marker in the local product folder. Every
//! start reads it under the profile lock before anything opens, and while one stands the start
//! erases: credentials through their authority, then every other file in the local and roaming
//! product folders. The markers go last, only once a fresh listing finds nothing but the locks
//! the running processes hold and, when kept, the speech models and their listing. Each owner's
//! own deletion is used: the vault's sweep, the checked delete through handles, the model
//! storage's unlink.

use std::fs::{File, TryLockError};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kumochi_protocol::constants::{
    AUTHORITY_FILE, CLAUDE_CODE_DIR, CLAUDE_CODE_LOCK, CONFIG_FILE, LEGACY_STORE_FILE, LOGS_DIR,
    SESSION_LOCK, SHELL_LOCK, STORE_FILE,
};
use kumochi_protocol::message::{Category, Remaining, ThreadId};
use kumochi_protocol::voice::{MODELS_DIR, VoicePart};

use crate::config::Config;
use crate::connections::vault::Vault;
use crate::connections::vault::erase::Erased;
use crate::platform::credential::{CredentialStore, PasteStage};
use crate::platform::{self, SessionLock, Untrusted};

/// Pending: the erase is owed. Proved: it's owed and its credentials are proved gone. One name
/// per model choice, so the choice survives a crash; both of one choice may stand after a crash
/// between making the proof and removing the last marker.
const KEEP_PENDING: &str = "erase-keep-models.pending";
const REMOVE_PENDING: &str = "erase-remove-models.pending";
const KEEP_PROVED: &str = "erase-keep-models.proved";
const REMOVE_PROVED: &str = "erase-remove-models.proved";
const MARKERS: [&str; 4] = [KEEP_PENDING, REMOVE_PENDING, KEEP_PROVED, REMOVE_PROVED];
/// Made by the brain that accepted the erase once every remote sign-out confirmed; absent after a
/// crash or a timeout, so the next start reports them unconfirmed. It outlives an incomplete
/// attempt and goes first once the erase is complete, so it never vouches for a later erase.
const REMOTE_CONFIRMED: &str = "erase-remote.confirmed";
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
pub(crate) fn mark(local: &Path, models: Models) -> Result<(), Untrusted> {
    let _held = platform::hold_chain(local)?;
    platform::mark(&local.join(models.pending()))
}

/// Records that every remote sign-out of an accepted erase was confirmed.
///
/// # Errors
/// The marker's refusal; the next start then reports the sign-outs unconfirmed.
pub(crate) fn confirm_remote(local: &Path) -> Result<(), Untrusted> {
    let _held = platform::hold_chain(local)?;
    platform::mark(&local.join(REMOTE_CONFIRMED))
}

/// Whether the brain that accepted the owed erase confirmed its remote sign-outs. Read before
/// [`run`], which deletes the record with everything else.
pub(crate) fn remote_confirmed(local: &Path) -> bool {
    platform::hold_chain(local).is_ok()
        && matches!(platform::marker(&local.join(REMOTE_CONFIRMED)), Ok(Some(_)))
}

/// Proof from this maintenance run that only marker removal remains. A final unlink can
/// succeed before its flush fails, so absence alone cannot reconstruct this proof.
#[derive(Default)]
pub(crate) struct Finalization(Option<(Models, u32)>);

impl Finalization {
    pub(crate) fn resume(&mut self, local: &Path) -> Option<Result<u32, Remaining>> {
        self.0.map(|_| {
            self.finish(|name| match platform::marker(&local.join(name))? {
                Some(marker) => platform::unmark(marker),
                None => Ok(()),
            })
        })
    }

    fn finish(
        &mut self,
        mut remove: impl FnMut(&str) -> Result<(), Untrusted>,
    ) -> Result<u32, Remaining> {
        let (models, others) = self.0.expect("the completed sweep left a proof");
        for name in [REMOTE_CONFIRMED, models.pending(), models.proved()] {
            if remove(name).is_err() {
                let mut remaining = Remaining::default();
                remaining.add(Category::Other);
                return Err(remaining);
            }
        }
        self.0 = None;
        Ok(others)
    }
}

/// Erases the profile `lock` holds, which must owe an erase, and removes its markers once
/// nothing is left. It blocks; it runs at start, before logging, the store or the vault open.
/// `models` is Try again's choice: `Remove` turns an owed erase that keeps the models into one that
/// removes them; `Keep` leaves the recorded choice. `forget_container` deletes the voice worker's
/// container, which is outside these folders.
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
    let local = lock.data_dir();
    let Ok(_held) = platform::hold_chain(local) else {
        return Err(refused);
    };
    if !profile.fits(local) {
        return Err(refused);
    }
    if models == Models::Remove && choose_removal(local).is_err() {
        // The models are still left and owed as kept, so the shell goes on offering the choice.
        refused.add(Category::Models);
        return Err(refused);
    }
    let Ok(Some(owed)) = owed(local) else {
        return Err(refused);
    };
    let settings = profile.settings.dir(local);
    let mut remaining = Remaining::default();
    // Written over the old settings before anything goes, so a retry after a crash still knows
    // what to keep. None: what's kept can't be told, so the models and their settings stay.
    let kept = match owed.models {
        Models::Remove => Some(Vec::new()),
        Models::Keep => kept_parts(local, settings).filter(|kept| {
            kept.is_empty()
                || platform::write_settings(&settings.join(CONFIG_FILE), listing(kept).as_bytes())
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
            platform::mark_len(&local.join(owed.models.proved()), u64::from(others) + 1).is_ok()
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
    let claude_lock = ClaudeLock::take(&local.join(CLAUDE_CODE_LOCK));
    let claude = claude_lock.is_some();
    let rules = Rules {
        proved,
        claude,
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
        sweep_local(local, &rules, &mut pass);
        if let Settings::Apart(roaming) = &profile.settings {
            sweep_roaming(roaming, rules.kept, &mut pass);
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
        return finalization.resume(local).expect("the proof was set");
    }
    Err(remaining)
}

/// Changes an owed erase that keeps the models to one that removes them. One marker is renamed,
/// so a stop at any point leaves exactly one choice owed; a proof keeps its count. Removing is
/// never changed back: the models may already be gone.
fn choose_removal(local: &Path) -> Result<(), Untrusted> {
    if owed(local)?.is_none_or(|owed| owed.models == Models::Remove) {
        return Ok(());
    }
    let (from, to) = if platform::marker(&local.join(KEEP_PROVED))?.is_some() {
        // A proof standing alone is how a crash between the two leaves them.
        if let Some(pending) = platform::marker(&local.join(KEEP_PENDING))? {
            platform::unmark(pending)?;
        }
        // Its name must be gone too, or the rename would leave both choices owed.
        if platform::marker(&local.join(KEEP_PENDING))?.is_some() {
            return Err(Untrusted::Io);
        }
        (KEEP_PROVED, REMOVE_PROVED)
    } else {
        (KEEP_PENDING, REMOVE_PENDING)
    };
    std::fs::rename(local.join(from), local.join(to)).map_err(|_| Untrusted::Io)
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
pub(crate) fn can_keep_models(local: &Path, settings: &Path) -> bool {
    kept_parts(local, settings).is_some()
}

/// The speech parts to keep: those the settings list as installed, which were verified when they
/// were, and whose files are all still there. Nothing unlisted is adopted. None when the
/// settings or a part can't be read; with no models folder there's nothing to keep, so the
/// settings aren't read.
fn kept_parts(local: &Path, roaming: &Path) -> Option<Vec<VoicePart>> {
    let models = local.join(MODELS_DIR);
    if absent(&models) {
        return Some(Vec::new());
    }
    let _held = match platform::hold_chain(roaming) {
        Err(Untrusted::Missing) => return Some(Vec::new()),
        held => held.ok()?,
    };
    // The settings must be a plain file of their own before what they list is believed, and are
    // read through the handle that checked them.
    let Some(text) = platform::hold_plain(&roaming.join(CONFIG_FILE))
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
        if crate::runtime::voice::whole(&models, part).ok()? {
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

/// How an entry is deleted: through checked handles, or unlinked at once even while another
/// process holds it open, as the model storage does.
type Remover = fn(&Path) -> Result<(), Untrusted>;

/// One pass over the folders: what it found left, and whether it tried to delete anything.
#[derive(Default)]
struct Pass {
    remaining: Remaining,
    attempted: bool,
}

impl Pass {
    fn remove(&mut self, path: &Path, category: Category, remove: Remover) {
        self.attempted = true;
        if remove(path).is_err() || !absent(path) {
            self.remaining.add(category);
        }
    }
}

/// Deletes everything in the local folder but the held locks, the markers and what the rules
/// keep.
fn sweep_local(local: &Path, rules: &Rules<'_>, pass: &mut Pass) {
    let Ok(entries) = std::fs::read_dir(local) else {
        pass.remaining.add(Category::Other);
        return;
    };
    for entry in entries {
        let Some(name) = entry
            .ok()
            .and_then(|entry| entry.file_name().into_string().ok())
        else {
            pass.remaining.add(Category::Other);
            continue;
        };
        let path = local.join(&name);
        if is(&name, SESSION_LOCK)
            || MARKERS.iter().any(|marker| is(&name, marker))
            || is(&name, REMOTE_CONFIRMED)
            || (rules.empty_claude_lock && is(&name, CLAUDE_CODE_LOCK))
            || held_shell_lock(&path, &name)
        {
            continue;
        }
        let category = category(&name);
        if (category == Category::Connections && !rules.proved)
            || (category == Category::ClaudeSignIn && !rules.claude)
        {
            pass.remaining.add(category);
        } else if matches!(rules.settings, Settings::Local) && starts(&name, CONFIG_FILE) {
            sweep_setting(&path, rules.kept, pass);
        } else if is(&name, LOGS_DIR) && rules.logs == Logs::Empty {
            sweep_logs(&path, pass);
        } else if is(&name, MODELS_DIR) {
            match rules.kept {
                None => {}
                Some([]) => pass.remove(&path, category, platform::remove_model_entry),
                Some(kept) => keep_only(&path, kept, pass),
            }
        } else {
            // A log another process still writes loses its name at once, as a model does.
            let remove: Remover = if is(&name, LOGS_DIR) {
                platform::remove_model_entry
            } else {
                platform::remove_tree
            };
            pass.remove(&path, category, remove);
        }
    }
}

fn sweep_logs(logs: &Path, pass: &mut Pass) {
    let _held = match platform::hold_model_chain(logs) {
        Ok(held) => held,
        Err(Untrusted::Missing) => return,
        Err(_) => {
            pass.remaining.add(Category::Logs);
            return;
        }
    };
    let Ok(entries) = std::fs::read_dir(logs) else {
        pass.remaining.add(Category::Logs);
        return;
    };
    for entry in entries {
        match entry {
            Ok(entry) => pass.remove(&entry.path(), Category::Logs, platform::remove_model_entry),
            Err(_) => pass.remaining.add(Category::Logs),
        }
    }
}

/// Deletes every entry under `models` that isn't a kept part's manifest file.
fn keep_only(models: &Path, kept: &[VoicePart], pass: &mut Pass) {
    let Ok(_held) = platform::hold_model_chain(models) else {
        pass.remaining.add(Category::Models);
        return;
    };
    let Ok(parts) = std::fs::read_dir(models) else {
        pass.remaining.add(Category::Models);
        return;
    };
    for part in parts {
        let Ok(part) = part else {
            pass.remaining.add(Category::Models);
            continue;
        };
        let path = part.path();
        let name = part.file_name();
        let Some(kept) = kept
            .iter()
            .find(|kept| name.to_str().is_some_and(|name| is(name, kept.dir())))
        else {
            pass.remove(&path, Category::Models, platform::remove_model_entry);
            continue;
        };
        let manifest: Vec<&str> = kept
            .files()
            .map(|file| file.name)
            .chain(kept.natives().iter().map(|file| file.name))
            .collect();
        let Ok(_part) = platform::hold_model_chain(&path) else {
            pass.remaining.add(Category::Models);
            continue;
        };
        let Ok(files) = std::fs::read_dir(&path) else {
            pass.remaining.add(Category::Models);
            continue;
        };
        for file in files {
            let Ok(file) = file else {
                pass.remaining.add(Category::Models);
                continue;
            };
            if !file
                .file_name()
                .to_str()
                .is_some_and(|name| manifest.iter().any(|kept| is(name, kept)))
            {
                pass.remove(&file.path(), Category::Models, platform::remove_model_entry);
            }
        }
    }
}

/// Empties the roaming folder in place, except for the kept models' listing. Settings whose
/// models can't be told apart stay with them.
fn sweep_roaming(roaming: &Path, kept: Option<&[VoicePart]>, pass: &mut Pass) {
    let Some(kept) = kept else {
        pass.remaining.add(Category::Settings);
        return;
    };
    let _held = match platform::hold_chain(roaming) {
        Err(Untrusted::Missing) => return,
        Err(_) => {
            pass.remaining.add(Category::Settings);
            return;
        }
        Ok(held) => held,
    };
    let Ok(entries) = std::fs::read_dir(roaming) else {
        pass.remaining.add(Category::Settings);
        return;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            pass.remaining.add(Category::Settings);
            continue;
        };
        sweep_setting(&entry.path(), Some(kept), pass);
    }
}

/// Deletes one settings entry, except the kept models' listing; settings whose models can't be
/// told apart stay with them.
fn sweep_setting(path: &Path, kept: Option<&[VoicePart]>, pass: &mut Pass) {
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
        if !only_listing(path, kept) {
            pass.remaining.add(Category::Settings);
        }
        return;
    }
    pass.remove(path, Category::Settings, platform::remove_tree);
}

/// The settings that list `kept` as installed, and nothing else.
fn listing(kept: &[VoicePart]) -> String {
    let names: Vec<String> = kept
        .iter()
        .map(|part| format!("{:?}", part.dir()))
        .collect();
    format!("[voice]\ninstalled = [{}]\n", names.join(", "))
}

fn only_listing(path: &Path, kept: &[VoicePart]) -> bool {
    matches!(platform::hold_plain(path), Ok(Some(file)) if std::io::read_to_string(&file).is_ok_and(|text| text == listing(kept)))
}

/// Whether `name` is a shell's instance lock that a running shell holds: an empty file it needs
/// for its whole life. One nobody holds is deleted like anything else.
fn held_shell_lock(path: &Path, name: &str) -> bool {
    let Some(rest) = name
        .get(..SHELL_LOCK.len())
        .filter(|head| head.eq_ignore_ascii_case(SHELL_LOCK))
        .and_then(|_| name.get(SHELL_LOCK.len()..))
    else {
        return false;
    };
    let session = rest
        .strip_suffix(".lock")
        .or_else(|| rest.strip_suffix(".LOCK"));
    let named = session.is_some_and(|session| {
        session.is_empty()
            || session
                .strip_prefix('-')
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
    });
    // Only metadata is read first: the shell's own handle shares no exclusive access.
    named
        && std::fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_type().is_file() && metadata.len() == 0)
        && File::open(path)
            .is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

/// Claude Code's lock, held for this erase. Dropping unlocks it, so a handle another process
/// inherited can't keep it held after the erase.
struct ClaudeLock(platform::UnlockOnDrop);

impl ClaudeLock {
    /// The lock file opened or made without following a link, locked without waiting.
    fn take(path: &Path) -> Option<Self> {
        let file = platform::hold_or_create_plain(path).ok()?;
        file.try_lock().ok()?;
        Some(Self(platform::UnlockOnDrop(file)))
    }
}

/// Only a definite "not found" counts as gone.
fn absent(path: &Path) -> bool {
    matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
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

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;

#[cfg(test)]
mod policy_tests;

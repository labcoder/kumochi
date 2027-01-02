//! What the uninstaller takes from a profile (OSC-963): its connections always, and the rest only
//! when asked. It runs before the uninstaller removes a file, with no window, engine or network,
//! and logs nothing.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::Arc;

use kumochi_protocol::constants::{
    CLAUDE_CODE_DELETING, CLAUDE_CODE_DIR, CLAUDE_CODE_LOCK, INSTANCE_ACCOUNT, INSTANCE_SERVICE,
    SESSION_LOCK, instance_target,
};
use kumochi_protocol::message::{Category, Remaining};

use super::{
    ClaudeLock, Finalization, Models, Profile, REMOVE_PROVED, Settings, choose_removal,
    forget_outside, is, owed_profile, shell_lock_name,
};
use crate::connections::vault::Vault;
use crate::connections::vault::erase::Erased;
use crate::platform::credential::{CredentialStore, CredentialStoreError, PasteStage};
use crate::platform::{EraseFiles, Removal, SessionLock, Untrusted, host_machine};

/// How much of a profile an uninstall takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The saved keys and sign-ins, and Claude Code's folder.
    Connections,
    /// The whole profile, downloaded models included.
    Everything,
}

/// Why an uninstall stopped before it removed anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// Kumochi runs, or may.
    Open,
    /// The profile couldn't be looked at, so what it holds isn't known.
    Unknown,
}

/// What an uninstall that ran left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Left {
    /// What it should have removed.
    pub(crate) remaining: Remaining,
    /// How many generation names in the credential store this profile has no record of.
    pub(crate) others: u32,
    /// An erase that began earlier is still owed: this uninstall wasn't asked to finish it.
    pub(crate) owed: bool,
}

/// Removes what `scope` names from the profile `lock` holds. The rest of the profile goes only once
/// this run has proved its connections gone, through the same recorded erase Delete everything uses,
/// so one that's cut short is finished by the next start.
///
/// # Errors
/// [`Stopped`], with nothing removed.
pub(crate) fn run<S: CredentialStore>(
    lock: &Arc<SessionLock>,
    profile: &Profile,
    scope: Scope,
    open: impl Fn() -> Result<(S, PasteStage), CredentialStoreError>,
    service: &str,
    forget_container: impl FnOnce() -> io::Result<()>,
) -> Result<Left, Stopped> {
    let files = EraseFiles(lock);
    let local = files.local();
    if !profile.fits(local) {
        return Err(Stopped::Unknown);
    }
    let held = files.hold_folder(local).map_err(|_| Stopped::Unknown)?;
    // The profile lock keeps every brain out. A shell holds its own lock even with no brain.
    // Setup holds an update's lock while it replaces the programs this uninstall would remove.
    let update = local.join(crate::update::FOLDER).join(crate::update::LOCK);
    if shell_runs(&files).map_err(|_| Stopped::Unknown)? || locked(&update) {
        return Err(Stopped::Open);
    }
    let mut left = connections(&files, profile, lock, &open, service);
    if scope == Scope::Connections && !files.remove_shader_cache() {
        left.remaining.add(Category::Other);
    }
    match scope {
        Scope::Connections => match owed_profile(lock) {
            Ok(owed) => left.owed = owed.is_some(),
            Err(_) => left.remaining.add(Category::Other),
        },
        Scope::Everything if left.remaining.is_empty() => {
            // The check that just passed replaces any an earlier run recorded, so the erase
            // doesn't ask the store again and can't sweep after a second check that fails.
            let recorded = choose_removal(&files)
                .and_then(|()| files.mark_len(REMOVE_PROVED, u64::from(left.others) + 1));
            match (recorded, open()) {
                (Err(_), _) => left.remaining.add(Category::Other),
                (_, Err(_)) => left.remaining.add(Category::Connections),
                (Ok(()), Ok((store, stage))) => {
                    if let Err(remaining) = super::run(
                        lock,
                        profile,
                        Models::Remove,
                        store,
                        stage,
                        service,
                        forget_container,
                        &mut Finalization::default(),
                    ) {
                        left.remaining = remaining;
                    }
                }
            }
        }
        Scope::Everything => {}
    }
    if !left.remaining.is_empty() {
        return Ok(left);
    }
    // Another profile's connections still need the anchor.
    if scope == Scope::Everything
        && left.others == 0
        && local
            .parent()
            .is_none_or(|root| host_machine::forget_anchor(root).is_err())
    {
        left.remaining.add(Category::Other);
        return Ok(left);
    }
    drop(held);
    tidy(&files, profile);
    Ok(left)
}

/// Whether a shell holds its lock.
fn shell_runs(files: &EraseFiles<'_>) -> Result<bool, Untrusted> {
    for name in files.names(files.local())? {
        let name = name?;
        if name.to_str().is_some_and(shell_lock_name) && locked(&files.local().join(&name)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the lock at `path` is held. One that can't be opened or tried may be held, so it counts.
fn locked(path: &Path) -> bool {
    match File::open(path) {
        Ok(lock) => {
            let held = lock.try_lock().is_err();
            // A look that took the lock gives it back before it closes, as every lock here does.
            if !held {
                drop(crate::platform::UnlockOnDrop(lock));
            }
            held
        }
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

/// Removes the profile's connections, each kind even when another stays, and proves them gone. An
/// earlier erase's proof isn't taken for it: a credential store can bring a deleted name back. For
/// the same reason the store comes last, right before that proof is recorded.
fn connections<S: CredentialStore>(
    files: &EraseFiles<'_>,
    profile: &Profile,
    lock: &Arc<SessionLock>,
    open: &impl Fn() -> Result<(S, PasteStage), CredentialStoreError>,
    service: &str,
) -> Left {
    let mut left = Left::default();
    if forget_claude(files, profile).is_err() {
        left.remaining.add(Category::ClaudeSignIn);
    }
    let gone = open().is_ok_and(|(store, stage)| {
        let capabilities = forget_capabilities(&store).unwrap_or(false);
        match Vault::erase(store, stage, service, Arc::clone(lock)) {
            Erased::Clean { others } => {
                left.others = others;
                capabilities
            }
            Erased::Remains => false,
        }
    });
    if !gone {
        left.remaining.add(Category::Connections);
    }
    left
}

/// Deletes the capabilities that brains which didn't end cleanly left, one per Windows session:
/// whether a second listing finds none, since a deletion that succeeds can leave its name.
fn forget_capabilities(store: &impl CredentialStore) -> Result<bool, CredentialStoreError> {
    let listed = || -> Result<Vec<String>, CredentialStoreError> {
        let mut names: Vec<_> = store
            .owned(&format!("{INSTANCE_ACCOUNT}-"))?
            .into_iter()
            .map(|entry| entry.target)
            .collect();
        names.retain(|name| capability(name));
        Ok(names)
    };
    for name in listed()? {
        store.delete(&name).ok();
    }
    Ok(listed()?.is_empty())
}

/// Whether `target` is exactly the name a Windows session's capability gets.
fn capability(target: &str) -> bool {
    target
        .split(['-', '.'])
        .nth(1)
        .and_then(|session| session.parse().ok())
        .is_some_and(|session| instance_target(INSTANCE_SERVICE, session) == target)
}

/// Deletes Claude Code's folder under its own lock, after what it keeps outside that folder,
/// then the marker of a Disconnect that didn't finish, which must outlive the folder. As
/// there, anything else at the marker's name is refused.
fn forget_claude(files: &EraseFiles<'_>, profile: &Profile) -> Result<(), Untrusted> {
    let local = files.local();
    let _lock = ClaudeLock::take(files, &local.join(CLAUDE_CODE_LOCK)).ok_or(Untrusted::Io)?;
    let folder = local.join(CLAUDE_CODE_DIR);
    forget_outside(files, &profile.home, profile.keychain.as_deref())?;
    if !files.absent(&folder) {
        files.remove(&folder, Removal::Tree)?;
    }
    if !files.absent(&folder) {
        return Err(Untrusted::Io);
    }
    files.unmark(CLAUDE_CODE_DELETING)
}

/// Removes the profile's folders once only unused lock files are left in them. The profile lock's
/// name goes while it's still held, so no other brain can be left holding a lock nobody else sees.
fn tidy(files: &EraseFiles<'_>, profile: &Profile) {
    if let Settings::Apart(roaming) = &profile.settings {
        remove_empty(roaming);
    }
    let local = files.local();
    let Ok(names) = files
        .names(local)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
    else {
        return;
    };
    if names.iter().all(|name| unused_lock(files, name)) {
        for name in names {
            fs::remove_file(local.join(name)).ok();
        }
        remove_empty(local);
    }
}

/// Whether `name` is one of the profile's lock files, plain and empty, that no one else holds.
fn unused_lock(files: &EraseFiles<'_>, name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let own = is(name, SESSION_LOCK);
    if !own && !is(name, CLAUDE_CODE_LOCK) && !shell_lock_name(name) {
        return false;
    }
    let Ok(Some(lock)) = files.plain(&files.local().join(name)) else {
        return false;
    };
    lock.metadata().is_ok_and(|found| found.len() == 0) && (own || lock.try_lock().is_ok())
}

/// Removes `folder` if it's an empty folder. Removing a link would remove the link itself, whatever
/// is behind it.
fn remove_empty(folder: &Path) {
    if fs::symlink_metadata(folder).is_ok_and(|found| found.is_dir()) {
        fs::remove_dir(folder).ok();
    }
}

//! What the uninstaller takes from a profile (OSC-963): its connections always, and the rest only
//! when asked. It runs before the uninstaller removes a file, with no window, engine or network,
//! and logs nothing.

use std::ffi::OsStr;
use std::sync::Arc;

use kumochi_protocol::constants::{
    CLAUDE_CODE_DELETING, CLAUDE_CODE_DIR, CLAUDE_CODE_LOCK, HOST_ANCHOR_DIR, INSTANCE_ACCOUNT,
    INSTANCE_SERVICE, SESSION_LOCK,
};
use kumochi_protocol::message::{Category, Remaining};

use super::{
    ClaudeLock, Finalization, Models, Owed, Profile, Settings, is, left, mark_profile,
    owed_profile, shell_lock_name,
};
use crate::connections::vault::Vault;
use crate::connections::vault::erase::Erased;
use crate::platform::credential::{CredentialStore, CredentialStoreError, PasteStage};
use crate::platform::{self, EraseFiles, Removal, SessionLock, Untrusted};

/// How much of a profile an uninstall takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The saved keys and sign-ins, and Claude Code's folder.
    Connections,
    /// The whole profile, downloaded models included.
    Everything,
}

/// Why an uninstall stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// Kumochi runs, so nothing was removed.
    Open,
    /// These are still on this computer.
    Left(Remaining),
}

/// Removes what `scope` names from the profile `lock` holds. The rest of the profile goes only once
/// its connections are proved gone, through the same recorded erase Delete everything uses, so one
/// that's cut short is finished by the next start.
///
/// # Errors
/// [`Stopped`]. A complete one answers how many generation names other profiles wrote are left.
pub(crate) fn run<S: CredentialStore>(
    lock: &Arc<SessionLock>,
    profile: &Profile,
    scope: Scope,
    open: impl Fn() -> Result<(S, PasteStage), CredentialStoreError>,
    service: &str,
    forget_container: impl FnOnce() -> std::io::Result<()>,
) -> Result<u32, Stopped> {
    let files = EraseFiles(lock);
    let other = Stopped::Left(left(Category::Other));
    if !profile.fits(files.local()) {
        return Err(other);
    }
    let held = files.hold_folder(files.local()).map_err(|_| other)?;
    // The profile lock keeps every brain out. A shell holds its own lock even with no brain.
    if shell_runs(&files).map_err(|_| other)? {
        return Err(Stopped::Open);
    }
    let mut others = connections(&files, lock, &open, service).map_err(Stopped::Left)?;
    if scope == Scope::Everything {
        if owed_profile(lock).map_err(|_| other)?.is_none() {
            mark_profile(lock, Models::Remove).map_err(|_| other)?;
        }
        let (store, stage) = open().map_err(|_| Stopped::Left(left(Category::Connections)))?;
        others = super::run(
            lock,
            profile,
            Models::Remove,
            store,
            stage,
            service,
            forget_container,
            &mut Finalization::default(),
        )
        .map_err(Stopped::Left)?;
    }
    drop(held);
    tidy(&files, profile);
    // Another profile's connections still need the anchor.
    if scope == Scope::Everything && others == 0 {
        let anchor = files.local().with_file_name(HOST_ANCHOR_DIR);
        if !files.absent(&anchor) && platform::remove_tree(&anchor).is_err() {
            return Err(other);
        }
    }
    Ok(others)
}

fn shell_runs(files: &EraseFiles<'_>) -> Result<bool, Untrusted> {
    for name in files.names(files.local())? {
        let name = name?;
        if name.to_str().is_some_and(shell_lock_name)
            && files.held_shell_lock(&files.local().join(&name))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes the profile's connections, each kind even when another stays, and proves them gone.
fn connections<S: CredentialStore>(
    files: &EraseFiles<'_>,
    lock: &Arc<SessionLock>,
    open: &impl Fn() -> Result<(S, PasteStage), CredentialStoreError>,
    service: &str,
) -> Result<u32, Remaining> {
    let mut remaining = Remaining::default();
    let others = open().ok().and_then(|(store, stage)| {
        let capabilities = forget_capabilities(&store);
        // An erase that proved its credentials gone may have deleted the authority already.
        let others = match owed_profile(lock).ok()? {
            Some(Owed {
                proved: Some(others),
                ..
            }) => others,
            _ => match Vault::erase(store, stage, service, Arc::clone(lock)) {
                Erased::Clean { others } => others,
                Erased::Remains => return None,
            },
        };
        capabilities.ok().map(|()| others)
    });
    if others.is_none() {
        remaining.add(Category::Connections);
    }
    if forget_claude(files).is_err() {
        remaining.add(Category::ClaudeSignIn);
    }
    others.filter(|_| remaining.is_empty()).ok_or(remaining)
}

/// Deletes the capabilities that brains which didn't end cleanly left, one per Windows session.
fn forget_capabilities(store: &impl CredentialStore) -> Result<(), CredentialStoreError> {
    let edition = format!(".{INSTANCE_SERVICE}");
    for entry in store.owned(&format!("{INSTANCE_ACCOUNT}-"))? {
        if entry.target.ends_with(&edition) {
            store.delete(&entry.target)?;
        }
    }
    Ok(())
}

/// Deletes Claude Code's folder under its own lock, then the marker of a Disconnect that didn't
/// finish, which must outlive the folder.
fn forget_claude(files: &EraseFiles<'_>) -> Result<(), Untrusted> {
    let local = files.local();
    let _lock = ClaudeLock::take(files, &local.join(CLAUDE_CODE_LOCK)).ok_or(Untrusted::Io)?;
    for name in [CLAUDE_CODE_DIR, CLAUDE_CODE_DELETING] {
        let path = local.join(name);
        if !files.absent(&path) {
            files.remove(&path, Removal::Tree)?;
        }
        if !files.absent(&path) {
            return Err(Untrusted::Io);
        }
    }
    Ok(())
}

/// Removes the profile's folders once only unused lock files are left in them. The profile lock's
/// name goes while it's still held, so no other brain can be left holding a lock nobody else sees.
fn tidy(files: &EraseFiles<'_>, profile: &Profile) {
    let local = files.local();
    if let Settings::Apart(roaming) = &profile.settings {
        std::fs::remove_dir(roaming).ok();
    }
    let Ok(names) = files
        .names(local)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
    else {
        return;
    };
    let lock = |name: &OsStr| {
        name.to_str().is_some_and(|name| {
            is(name, SESSION_LOCK) || is(name, CLAUDE_CODE_LOCK) || shell_lock_name(name)
        })
    };
    if names.iter().all(|name| lock(name)) {
        for name in names {
            std::fs::remove_file(local.join(name)).ok();
        }
        std::fs::remove_dir(local).ok();
    }
}

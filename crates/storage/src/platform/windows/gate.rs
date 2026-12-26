//! One private run. The shell claims an empty pair; the brain claims its own fresh anchor folder.

use std::fs::{self, File, TryLockError};
use std::num::{NonZeroU32, NonZeroU128};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use kumochi_protocol::constants::{
    self, DATA_DIR, GATE_IDENTITY, GATE_RUN_ENV, HOST_ANCHOR_DIR, LOGS_DIR, SCOPED_GATE,
    SCOPED_GATE_DIR, SHELL_LOCK, WINDOW_STATE_DIR,
};
use windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData;

use super::folders::{AppDataError, Pair};
use super::{
    existing_product_folder, hold_chain, hold_plain, known_folder, new_owner_only_dir, private_dir,
};

const INVALID: AppDataError = AppDataError::InvalidOverride;
static RUN: OnceLock<GateRun> = OnceLock::new();

/// The validated public scope and its pinned pair of roots, held for this process.
pub struct GateRun {
    label: NonZeroU128,
    shell: NonZeroU32,
    pair: Pair,
    _held: Vec<File>,
}

impl std::fmt::Debug for GateRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GateRun").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
enum Claim<'a> {
    Shell,
    Brain {
        session: u32,
        live: &'a dyn Fn() -> bool,
    },
}

impl GateRun {
    /// Consumes the launch owner's empty pair before the shell starts.
    ///
    /// # Errors
    /// Refuses a missing, mixed, occupied or unsafe scope or a second claim.
    pub fn shell() -> Result<(), AppDataError> {
        Self::claim(
            Claim::Shell,
            NonZeroU32::new(std::process::id()).ok_or(INVALID)?,
        )
    }

    /// Admits the initiating shell's pair before the brain starts.
    ///
    /// # Errors
    /// As for [`Self::shell`]; also refuses a missing shell lock or prior brain.
    pub fn brain(
        shell: NonZeroU32,
        session: u32,
        live: impl Fn() -> bool,
    ) -> Result<(), AppDataError> {
        Self::claim(
            Claim::Brain {
                session,
                live: &live,
            },
            shell,
        )
    }

    fn claim(claim: Claim<'_>, shell: NonZeroU32) -> Result<(), AppDataError> {
        if !SCOPED_GATE
            || RUN.get().is_some()
            || [
                constants::PIPE_TAP_ENV,
                constants::FIXTURE_ENV,
                constants::SCREEN_FAULT_ENV,
                constants::LIVE_CHATGPT_TEXT_ENV,
                constants::DRAW_NARRATED_ENV,
                constants::DRAW_MARKS_ENV,
                constants::LIVE_BUDGET_ENV,
                constants::LIVE_KEY_CATALOG_BUDGET_ENV,
                constants::LIVE_KEY_MESSAGES_BUDGET_ENV,
            ]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        {
            return Err(INVALID);
        }
        let local = known_folder(FOLDERID_LocalAppData).map_err(|_| INVALID)?;
        let id = std::env::var(constants::GATE_RUN_ENV).map_err(|_| INVALID)?;
        let pair = Pair {
            local: std::env::var_os(constants::LOCAL_APPDATA_OVERRIDE)
                .ok_or(INVALID)?
                .into(),
            roaming: std::env::var_os(constants::ROAMING_APPDATA_OVERRIDE)
                .ok_or(INVALID)?
                .into(),
        };
        let label = validate(&id, &local, &pair)?;
        let held = claim_pair(&pair, claim, label, shell)?;
        super::admit::admitted(&pair)?;
        RUN.set(Self {
            label,
            shell,
            pair,
            _held: held,
        })
        .map_err(|_| INVALID)
    }

    /// Window state and activation id for this run's native shell.
    ///
    /// # Errors
    /// Refuses an unclaimed run.
    pub fn shell_host() -> Result<(PathBuf, String), AppDataError> {
        let run = RUN.get().ok_or(INVALID)?;
        Ok((
            run.pair.local.join(DATA_DIR).join(WINDOW_STATE_DIR),
            qualified(constants::SHELL_APP_ID, run.label, run.shell),
        ))
    }

    /// Qualifies an IPC name without ever falling back from a scoped build.
    ///
    /// # Errors
    /// Refuses a scoped process that hasn't claimed its run.
    pub fn name(base: String) -> Result<String, AppDataError> {
        if !SCOPED_GATE {
            return Ok(base);
        }
        let run = RUN.get().ok_or(INVALID)?;
        Ok(qualified(&base, run.label, run.shell))
    }

    /// The account under [`constants::INSTANCE_SERVICE`] for this process's capability: a scoped
    /// pair's claimed name, a Gate harness run's run-qualified name, or the Windows session's own.
    ///
    /// # Errors
    /// Refuses a scoped process that hasn't claimed its run, or a malformed harness run id.
    pub fn instance(session: u32) -> Result<String, AppDataError> {
        if SCOPED_GATE {
            return Self::name(constants::instance_entry(session));
        }
        account(GATE_IDENTITY.then(|| std::env::var(GATE_RUN_ENV)), session)
    }
}

/// The instance account for a process of `session`: a Gate harness run's run-qualified name when
/// `run` names one, or the session's own. `run` is `None` when this build never reads it (Release
/// and Dev), so their names can't change; a malformed id refuses instead of falling back to the
/// desk package's shared name.
fn account(
    run: Option<Result<String, std::env::VarError>>,
    session: u32,
) -> Result<String, AppDataError> {
    match run {
        Some(Ok(id)) => Ok(constants::run_instance_entry(&run_id(&id)?)),
        None | Some(Err(std::env::VarError::NotPresent)) => Ok(constants::instance_entry(session)),
        Some(Err(std::env::VarError::NotUnicode(_))) => Err(INVALID),
    }
}

/// `id` when it is a Gate run id: 32 lowercase hexadecimal digits.
fn run_id(id: &str) -> Result<String, AppDataError> {
    constants::is_run_id(id)
        .then(|| id.to_owned())
        .ok_or(INVALID)
}

fn qualified(base: &str, label: NonZeroU128, shell: NonZeroU32) -> String {
    format!("{base}-run-{label:032x}-{shell}")
}

pub(super) fn roots() -> Result<&'static Pair, AppDataError> {
    RUN.get().map(|run| &run.pair).ok_or(INVALID)
}

fn validate(id: &str, local: &Path, pair: &Pair) -> Result<NonZeroU128, AppDataError> {
    run_id(id)?;
    let root = local.join(SCOPED_GATE_DIR).join(id);
    if pair.local.as_os_str() != root.join("local").as_os_str()
        || pair.roaming.as_os_str() != root.join("roaming").as_os_str()
    {
        return Err(INVALID);
    }
    u128::from_str_radix(id, 16)
        .ok()
        .and_then(NonZeroU128::new)
        .ok_or(INVALID)
}

fn contents(folder: &Path, expected: &[&str]) -> Result<(), AppDataError> {
    let mut count = 0;
    for item in fs::read_dir(folder).map_err(|_| INVALID)? {
        let name = item.map_err(|_| INVALID)?.file_name();
        if !expected.iter().any(|&item| name == item) {
            return Err(INVALID);
        }
        count += 1;
    }
    (count == expected.len()).then_some(()).ok_or(INVALID)
}

fn hold(folder: &Path) -> Result<File, AppDataError> {
    let file = existing_product_folder(folder).map_err(|_| INVALID)?;
    private_dir(&file).map_err(|_| INVALID)?;
    Ok(file)
}

fn claim_pair(
    pair: &Pair,
    claim: Claim<'_>,
    label: NonZeroU128,
    shell: NonZeroU32,
) -> Result<Vec<File>, AppDataError> {
    let parent = pair.local.parent().ok_or(INVALID)?;
    let mut held = hold_chain(parent).map_err(|_| INVALID)?;
    held.extend([hold(parent)?, hold(&pair.local)?, hold(&pair.roaming)?]);
    contents(parent, &["local", "roaming"])?;
    let data = pair.local.join(DATA_DIR);
    let windows = data.join(WINDOW_STATE_DIR);
    match claim {
        Claim::Shell => {
            claim_empty(pair)?;
            held.push(new_owner_only_dir(&data).map_err(|_| INVALID)?);
            held.push(new_owner_only_dir(&windows).map_err(|_| INVALID)?);
        }
        Claim::Brain { session, live } => {
            let roaming = pair.roaming.join(DATA_DIR);
            let logs = data.join(LOGS_DIR);
            held.extend([hold(&data)?, hold(&roaming)?, hold(&logs)?, hold(&windows)?]);
            let lock = format!(
                "{}.lock",
                qualified(&format!("{SHELL_LOCK}-{session}"), label, shell)
            );
            contents(&pair.local, &[DATA_DIR])?;
            contents(&pair.roaming, &[DATA_DIR])?;
            contents(&roaming, &[])?;
            contents(&data, &[LOGS_DIR, &lock, WINDOW_STATE_DIR])?;
            for entry in fs::read_dir(logs).map_err(|_| INVALID)? {
                let name = entry.map_err(|_| INVALID)?.file_name();
                if Path::new(&name).extension().is_none_or(|ext| ext != "log")
                    || !name
                        .to_str()
                        .is_some_and(|s| s.starts_with(constants::SHELL_LOG))
                {
                    return Err(INVALID);
                }
            }
            let file = hold_plain(&data.join(lock))
                .map_err(|_| INVALID)?
                .ok_or(INVALID)?;
            if !matches!(file.try_lock(), Err(TryLockError::WouldBlock)) || !live() {
                return Err(INVALID);
            }
            held.push(new_owner_only_dir(&pair.local.join(HOST_ANCHOR_DIR)).map_err(|_| INVALID)?);
        }
    }
    Ok(held)
}

pub(super) fn claim_empty(pair: &Pair) -> Result<(), AppDataError> {
    contents(&pair.local, &[])?;
    contents(&pair.roaming, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use kumochi_protocol::frame::Pipe;

    #[test]
    fn scoped_gate_names_require_the_exact_parent_and_ordered_roots() {
        let local = Path::new(r"C:\Users\me\AppData\Local");
        let pair = |id: &str| {
            let parent = local.join(SCOPED_GATE_DIR).join(id);
            Pair {
                local: parent.join("local"),
                roaming: parent.join("roaming"),
            }
        };
        let id = "0123456789abcdef0123456789abcdef";
        let other = "0123456789abcdef0123456789abcde0";
        for bad in [
            "",
            &id[..31],
            &format!("{id}0"),
            &id.to_uppercase(),
            "00000000000000000000000000000000",
            "g123456789abcdef0123456789abcdef",
        ] {
            assert_eq!(validate(bad, local, &pair(bad)), Err(INVALID));
        }
        let mut mixed = pair(id);
        mixed.local = pair(other).local;
        assert_eq!(validate(id, local, &mixed), Err(INVALID));
        let mut swapped = pair(id);
        std::mem::swap(&mut swapped.local, &mut swapped.roaming);
        assert_eq!(validate(id, local, &swapped), Err(INVALID));
        let shell = NonZeroU32::new(42).unwrap();
        let a = validate(id, local, &pair(id)).unwrap();
        let b = validate(other, local, &pair(other)).unwrap();
        for base in [
            Pipe::Control.name(3),
            Pipe::Data.name(3),
            constants::instance_entry(3),
        ] {
            assert_eq!(qualified(&base, a, shell), format!("{base}-run-{id}-42"));
            assert_ne!(qualified(&base, a, shell), qualified(&base, b, shell));
        }
    }

    #[test]
    fn a_harness_run_id_is_thirty_two_lowercase_hex_digits() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(run_id(id), Ok(id.to_owned()));
        for bad in [
            "",
            &id[..31],
            &format!("{id}0"),
            &id.to_uppercase(),
            "g123456789abcdef0123456789abcdef",
            "0123456789abcdef0123456789abcde-",
        ] {
            assert_eq!(run_id(bad), Err(INVALID), "{bad:?}");
        }
    }

    #[test]
    fn the_instance_account_reads_a_run_id_only_in_a_gate_build() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(account(None, 7), Ok(constants::instance_entry(7)));
        assert_eq!(
            account(Some(Err(std::env::VarError::NotPresent)), 7),
            Ok(constants::instance_entry(7))
        );
        assert_eq!(
            account(Some(Ok(id.to_owned())), 7),
            Ok(constants::run_instance_entry(id))
        );
        for bad in [
            String::new(),
            id.to_uppercase(),
            id[..31].to_owned(),
            format!("{id}0"),
            "g".repeat(32),
        ] {
            assert_eq!(account(Some(Ok(bad.clone())), 7), Err(INVALID), "{bad:?}");
        }
        assert_eq!(
            account(
                Some(Err(std::env::VarError::NotUnicode(
                    std::ffi::OsString::from("x")
                ))),
                7
            ),
            Err(INVALID)
        );
    }

    #[test]
    fn scoped_gate_consumes_each_claim_once_and_refuses_a_copied_authority() {
        let scratch = super::super::trusted_scratch("gate-claims");
        let root = scratch.join("run");
        let pair = Pair {
            local: root.join("local"),
            roaming: root.join("roaming"),
        };
        for dir in [&root, &pair.local, &pair.roaming] {
            new_owner_only_dir(dir).unwrap();
        }
        let label = NonZeroU128::new(42).unwrap();
        let shell = NonZeroU32::new(17).unwrap();
        let _held = claim_pair(&pair, Claim::Shell, label, shell).unwrap();
        assert_eq!(
            claim_pair(&pair, Claim::Shell, label, shell).unwrap_err(),
            INVALID
        );
        let data = pair.local.join(DATA_DIR);
        new_owner_only_dir(&data.join(LOGS_DIR)).unwrap();
        new_owner_only_dir(&pair.roaming.join(DATA_DIR)).unwrap();
        let lock = File::create_new(data.join(format!(
            "{SHELL_LOCK}-3-run-0000000000000000000000000000002a-17.lock"
        )))
        .unwrap();
        let live = Claim::Brain {
            session: 3,
            live: &|| true,
        };
        let brain = || claim_pair(&pair, live, label, shell);
        assert_eq!(brain().unwrap_err(), INVALID);
        lock.lock().unwrap();
        assert_eq!(
            claim_pair(&pair, live, label, NonZeroU32::MIN).unwrap_err(),
            INVALID
        );
        let copied = data.join(constants::AUTHORITY_FILE);
        fs::write(&copied, b"kept").unwrap();
        assert_eq!(brain().unwrap_err(), INVALID);
        assert_eq!(fs::read(&copied).unwrap(), b"kept");
        fs::remove_file(copied).unwrap();
        let dead = Claim::Brain {
            session: 3,
            live: &|| false,
        };
        assert_eq!(claim_pair(&pair, dead, label, shell).unwrap_err(), INVALID);
        assert!(!pair.local.join(HOST_ANCHOR_DIR).exists());
        let placement = pair
            .local
            .join(DATA_DIR)
            .join(WINDOW_STATE_DIR)
            .join("storage.json");
        fs::write(&placement, b"bounds").unwrap();
        let _held = brain().unwrap();
        assert_eq!(fs::read(placement).unwrap(), b"bounds");
        assert!(pair.local.join(HOST_ANCHOR_DIR).is_dir());
        assert_eq!(brain().unwrap_err(), INVALID);
    }
}

//! How a shell starts before its frontend runs, shared by every shell. Off macOS, [`start`] admits
//! the lock before the log opens, logs bad launch flags once, then takes the lock; macOS composes
//! [`acquire`] and [`logged_flags`] in its own order, lock first.

use std::fmt::Display;
use std::process::ExitCode;
use std::time::Duration;

use crate::instance::{InstanceLock, SessionLockError};
use crate::logging::LoggingError;

/// Why a start stopped before the frontend ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Another shell holds this session's lock.
    AnotherShell,
    /// Admission, logging, the launch flags or the lock failed.
    Failed,
}

impl Refused {
    /// Success when another shell already runs, failure otherwise.
    pub fn exit_code(self) -> ExitCode {
        match self {
            Self::AnotherShell => ExitCode::SUCCESS,
            Self::Failed => ExitCode::FAILURE,
        }
    }
}

/// Admits the lock with `admit`, starts logging, reports bad flags, then takes the lock.
pub fn start<F, E: Display>(
    admit: impl FnOnce() -> Result<(), SessionLockError>,
    flags: Result<F, E>,
    init_logging: impl FnOnce() -> Result<(), LoggingError>,
) -> Result<(F, InstanceLock), Refused> {
    start_with(admit, flags, init_logging, acquire)
}

/// [`start`] with its acquisition step, so tests can see whether a refusal reaches the lock.
fn start_with<F, E: Display, L>(
    admit: impl FnOnce() -> Result<(), SessionLockError>,
    flags: Result<F, E>,
    init_logging: impl FnOnce() -> Result<(), LoggingError>,
    acquire: impl FnOnce() -> Result<L, Refused>,
) -> Result<(F, L), Refused> {
    // The lock's folder and name are admitted before the log opens, so a refusal opens neither the
    // log nor the lock; admission itself may create the product folder.
    admit().map_err(|_| Refused::Failed)?;
    let flags = logged_flags(flags, init_logging).ok_or(Refused::Failed)?;
    Ok((flags, acquire()?))
}

/// Starts logging, then logs a flag error once by its fixed text; `None` when either failed.
/// The error's Display must be fixed text with no argument value; each shell's parser test holds it.
pub fn logged_flags<F, E: Display>(
    flags: Result<F, E>,
    init_logging: impl FnOnce() -> Result<(), LoggingError>,
) -> Option<F> {
    init_logging().ok()?;
    flags
        .inspect_err(|error| tracing::error!(%error, "invalid launch flags"))
        .ok()
}

/// The current session's lock, or why the shell must not run.
pub fn acquire() -> Result<InstanceLock, Refused> {
    held(InstanceLock::try_acquire_current_session())
}

fn held(lock: Result<Option<InstanceLock>, SessionLockError>) -> Result<InstanceLock, Refused> {
    match lock {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => {
            tracing::info!("another shell is running in this session");
            Err(Refused::AnotherShell)
        }
        Err(failure) => {
            if let Some(error) = std::error::Error::source(&failure) {
                tracing::error!(%error, "{failure}");
            } else {
                tracing::error!("{failure}");
            }
            Err(Refused::Failed)
        }
    }
}

/// The shell's first act at a start, with its lock held and before any brain runs: whether the
/// installer of a newer version runs, so that this shell ends at once and both programs can be
/// replaced. `data` is the profile's data folder and `file` the name a whole download has
/// there. An installer that is already at work holds the install's lock and opens Kumochi again
/// itself, so every start ends while it does. `run`, which only a copy that updates itself
/// has, asks the brain beside this shell to install and gives its exit code, or none once it
/// was ended at its time limit; it is asked only when a whole download is there, so a start
/// with nothing to install costs two looks at a folder. The brain decides everything else, at
/// the moment of use.
pub fn installing(
    data: &std::path::Path,
    file: &str,
    run: Option<impl FnOnce() -> std::io::Result<Option<i32>>>,
) -> bool {
    use std::io::ErrorKind::{NotFound, PermissionDenied};

    use kumochi_protocol::constants::{UPDATE_FOLDER, UPDATE_INSTALLING, UPDATE_LOCK};

    let folder = data.join(UPDATE_FOLDER);
    let at_work = || match std::fs::File::open(folder.join(UPDATE_LOCK)) {
        Ok(lock) => lock.try_lock().is_err(),
        // Windows opens it for no one else. A lock this account may not open isn't one.
        Err(error) => !matches!(error.kind(), NotFound | PermissionDenied),
    };
    if at_work() {
        return true;
    }
    let Some(run) = run else {
        return false;
    };
    let mut held = std::fs::read_dir(&folder).into_iter().flatten().flatten();
    if !held.any(|held| held.path().join(file).is_file()) {
        return false;
    }
    match run() {
        Ok(code) if code == Some(UPDATE_INSTALLING.into()) => true,
        // Nothing was started, as far as this brain says: another start's installer may be.
        Ok(_) => at_work(),
        Err(error) => {
            tracing::warn!(%error, "couldn't ask the brain to install the newer version");
            false
        }
    }
}

/// Waits at most `within` for `child` to end and gives its exit code. One still running then is
/// ended first and gives none, so nothing it would have done comes later.
///
/// # Errors
/// Fails when the child can't be asked, ended or waited for.
pub fn ended_within(
    mut child: std::process::Child,
    within: Duration,
) -> std::io::Result<Option<i32>> {
    let by = std::time::Instant::now() + within;
    loop {
        if let Some(ended) = child.try_wait()? {
            return Ok(ended.code());
        }
        if std::time::Instant::now() >= by {
            child.kill()?;
            return child.wait().map(|_| None);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The deadline `--quit-after-ms=<value>` names: 1 to 120000 milliseconds.
#[must_use]
pub fn quit_after_ms(value: &str) -> Option<Duration> {
    let millis = value.parse::<u64>().ok()?;
    (1..=120_000)
        .contains(&millis)
        .then_some(Duration::from_millis(millis))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fmt;
    use std::fs;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::scratch;

    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Captured {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A subscriber that writes plain lines into the returned buffer.
    fn capturing() -> (Arc<Mutex<Vec<u8>>>, impl tracing::Subscriber + Send + Sync) {
        let out = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_target(false)
            .with_writer({
                let out = Arc::clone(&out);
                move || Captured(Arc::clone(&out))
            })
            .finish();
        (out, subscriber)
    }

    /// What `run` logs while a capturing subscriber is the default.
    fn logged(run: impl FnOnce()) -> String {
        let (out, subscriber) = capturing();
        tracing::subscriber::with_default(subscriber, run);
        let bytes = out.lock().unwrap();
        String::from_utf8(bytes.clone()).unwrap()
    }

    /// A flag error whose Debug holds the argument and whose Display doesn't.
    #[derive(Debug)]
    struct Flaw {
        _value: &'static str,
    }

    impl fmt::Display for Flaw {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("--quit-after-ms must be between 1 and 120000")
        }
    }

    const MARKER: &str = "private-fixture-value";

    /// The steps `start_with` took, in order.
    type Steps = RefCell<Vec<&'static str>>;

    #[test]
    fn a_refusal_never_reaches_the_lock() {
        type Admit = fn() -> Result<(), SessionLockError>;
        type Log = fn() -> Result<(), LoggingError>;
        let admitted: Admit = || Ok(());
        let refused: Admit = || Err(SessionLockError::DataDirectory);
        let opened: Log = || Ok(());
        let unopened: Log = || Err(LoggingError::NoLocalAppData);
        for (case, admit, flags, init_logging, expected) in [
            ("admission refused", refused, Ok(()), opened, vec!["admit"]),
            (
                "bad flags",
                admitted,
                Err(Flaw { _value: MARKER }),
                opened,
                vec!["admit", "log"],
            ),
            (
                "logging failed",
                admitted,
                Ok(()),
                unopened,
                vec!["admit", "log"],
            ),
        ] {
            let steps = Steps::default();
            let started = start_with(
                || {
                    steps.borrow_mut().push("admit");
                    admit()
                },
                flags,
                || {
                    steps.borrow_mut().push("log");
                    init_logging()
                },
                || {
                    steps.borrow_mut().push("acquire");
                    Ok("lock")
                },
            );
            assert_eq!(started.err(), Some(Refused::Failed), "{case} refuses");
            assert_eq!(*steps.borrow(), expected, "{case} stops before the lock");
        }
    }

    #[test]
    fn an_admitted_start_takes_the_lock_once_and_last() {
        let steps = Steps::default();
        let started = start_with(
            || {
                steps.borrow_mut().push("admit");
                Ok(())
            },
            Ok::<u8, Flaw>(7),
            || {
                steps.borrow_mut().push("log");
                Ok(())
            },
            || {
                steps.borrow_mut().push("acquire");
                Ok("lock")
            },
        );
        assert_eq!(started, Ok((7, "lock")), "the flags and the lock come back");
        assert_eq!(
            *steps.borrow(),
            ["admit", "log", "acquire"],
            "the lock is taken once, last"
        );
    }

    #[test]
    fn invalid_launch_flags_get_one_actionable_redacted_diagnostic() {
        let (out, subscriber) = capturing();
        let mut logger = None;
        let flags = logged_flags(Err::<(), _>(Flaw { _value: MARKER }), || {
            logger = Some(tracing::subscriber::set_default(subscriber));
            Ok(())
        });
        drop(logger);
        let bytes = out.lock().unwrap();
        let log = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(flags, None, "bad flags stop the start");
        assert_eq!(
            log, "ERROR invalid launch flags error=--quit-after-ms must be between 1 and 120000\n",
            "one fixed diagnostic"
        );
        assert!(!log.contains(MARKER), "no argument value is logged");
        assert!(
            !log.contains(&format!("{:?}", MARKER.as_bytes())),
            "no argument value is logged as a byte list"
        );
    }

    #[test]
    fn valid_flags_pass_silently_and_a_logging_failure_stops_the_start() {
        let mut flags = None;
        let log = logged(|| flags = logged_flags(Ok::<u8, Flaw>(7), || Ok(())));
        assert_eq!(flags, Some(7), "valid flags pass through");
        assert_eq!(log, "", "nothing is logged for valid flags");
        assert_eq!(
            logged_flags(Ok::<u8, Flaw>(7), || Err(LoggingError::NoLocalAppData)),
            None,
            "no shell runs without its log"
        );
    }

    #[test]
    fn a_held_lock_is_another_shell_and_exits_successfully() {
        let dir = scratch::dir("startup-held");
        let path = dir.join("shell-1.lock");
        let _first = InstanceLock::try_acquire(&path)
            .expect("the lock opens")
            .expect("the first shell holds it");
        let mut refused = None;
        let log = logged(|| {
            refused = held(InstanceLock::try_acquire(&path).map_err(SessionLockError::Lock)).err();
        });
        assert_eq!(
            refused,
            Some(Refused::AnotherShell),
            "the second shell defers"
        );
        assert_eq!(
            Refused::AnotherShell.exit_code(),
            ExitCode::SUCCESS,
            "deferring is a success"
        );
        assert_eq!(
            log, " INFO another shell is running in this session\n",
            "one fixed line"
        );
    }

    #[test]
    fn a_lock_that_cannot_open_fails_with_exit_failure() {
        let dir = scratch::dir("startup-broken");
        fs::create_dir_all(dir.join("shell-1.lock")).expect("a directory where the file goes");
        let mut refused = None;
        let log = logged(|| {
            refused = held(
                InstanceLock::try_acquire(&dir.join("shell-1.lock"))
                    .map_err(SessionLockError::Lock),
            )
            .err();
        });
        assert_eq!(
            refused,
            Some(Refused::Failed),
            "a broken lock is not another shell"
        );
        assert_eq!(
            Refused::Failed.exit_code(),
            ExitCode::FAILURE,
            "a failure exits with failure"
        );
        // The OS error's text varies by system and language, so only its line's start is fixed.
        assert!(
            log.starts_with("ERROR can't take the single-instance lock error="),
            "one error line names the failure: {log:?}"
        );
        assert_eq!(log.lines().count(), 1, "one line");
    }

    #[test]
    fn a_start_asks_the_brain_only_for_a_whole_download_and_ends_only_when_setup_runs() {
        let data = scratch::dir("startup-update");
        let updates = data.join(kumochi_protocol::constants::UPDATE_FOLDER);
        let asked = std::cell::Cell::new(0);
        let installing = |code| {
            let run = || {
                asked.set(asked.get() + 1);
                code
            };
            installing(&data, "Setup.exe", Some(run))
        };
        assert!(!installing(Ok(Some(81))), "no folder");
        fs::create_dir_all(updates.join("ab")).expect("a download's folder");
        fs::write(updates.join("offer"), b"signed").expect("the offer");
        fs::write(updates.join("ab").join("Setup.exe.part"), b"half").expect("a part");
        assert!(!installing(Ok(Some(81))), "a part isn't a whole download");
        assert_eq!(asked.get(), 0, "so the brain isn't started");
        fs::write(updates.join("ab").join("Setup.exe"), b"whole").expect("the file");
        assert!(installing(Ok(Some(81))), "Setup runs");
        for code in [
            Ok(Some(0)),
            Ok(Some(82)),
            Ok(None),
            Err(std::io::ErrorKind::NotFound.into()),
        ] {
            assert!(!installing(code), "nothing was started: Kumochi opens");
        }
        assert_eq!(asked.get(), 5);
    }

    /// While Setup works it holds the install's lock, and every start ends: one that would ask
    /// the brain, before it asks; one whose brain started nothing or was ended at its limit;
    /// and one in a copy that doesn't update itself. Without the look at the lock a start
    /// would open the programs Setup is about to replace.
    #[test]
    fn a_start_ends_while_setup_holds_the_installs_lock() {
        use kumochi_protocol::constants::{UPDATE_FOLDER, UPDATE_LOCK};

        let data = scratch::dir("startup-update-lock");
        let updates = data.join(UPDATE_FOLDER);
        fs::create_dir_all(updates.join("ab")).expect("a download's folder");
        fs::write(updates.join("ab").join("Setup.exe"), b"whole").expect("the file");
        let lock = updates.join(UPDATE_LOCK);
        let asked = std::cell::Cell::new(0);
        let none = None::<fn() -> std::io::Result<Option<i32>>>;
        // The brain's own answer is that nothing was started; with `setup`, Setup takes the
        // lock while that brain runs, as another start's would.
        let installing = |setup: Option<&fs::File>| {
            let run = || {
                asked.set(asked.get() + 1);
                if let Some(setup) = setup {
                    setup.try_lock().expect("the lock");
                }
                Ok(None)
            };
            installing(&data, "Setup.exe", Some(run))
        };
        assert!(!installing(None), "no lock: Kumochi opens");
        assert!(!super::installing(&data, "Setup.exe", none), "nor here");
        let setup = fs::File::create(&lock).expect("the lock's file");
        assert!(!installing(None), "a lock nobody holds");
        assert!(installing(Some(&setup)), "taken while the brain ran");
        assert_eq!(asked.get(), 3);
        assert!(installing(None), "held before the brain is asked");
        assert_eq!(asked.get(), 3, "so the brain isn't started");
        assert!(super::installing(&data, "Setup.exe", none), "in every copy");
        drop(setup);
        assert!(!installing(None), "Setup ended");
    }

    /// The child a test starts to wait on: this test binary, running this test alone. Told to
    /// by `KUMOCHI_TEST_WAITS`, it goes on long past any limit that test sets.
    #[test]
    fn a_child_that_waits() {
        if std::env::var_os("KUMOCHI_TEST_WAITS").is_some() {
            std::thread::sleep(Duration::from_secs(120));
        }
    }

    /// A one-shot that ends gives its exit code, and one that doesn't is ended at the limit
    /// and gives none. Without the limit a brain that hangs would keep Kumochi from opening.
    #[test]
    fn a_child_is_waited_for_until_it_ends_or_its_limit_passes() {
        let child = |waits: bool| {
            let mut child = std::process::Command::new(std::env::current_exe().expect("this"));
            child.args(["--exact", "startup::tests::a_child_that_waits"]);
            child.stdout(std::process::Stdio::null());
            if waits {
                child.env("KUMOCHI_TEST_WAITS", "1");
            }
            #[expect(clippy::disallowed_methods, reason = "a child that only waits")]
            child.spawn().expect("started")
        };
        let ended = ended_within(child(false), Duration::from_secs(60));
        assert_eq!(ended.expect("waited"), Some(0), "it ended by itself");
        let started = std::time::Instant::now();
        let ended = ended_within(child(true), Duration::from_millis(300));
        assert_eq!(ended.expect("waited"), None, "it went on past the limit");
        assert!(started.elapsed() < Duration::from_secs(60), "the limit");
    }

    #[test]
    fn quit_after_ms_takes_one_to_120000() {
        for (value, expected) in [
            ("1", Some(Duration::from_millis(1))),
            ("120000", Some(Duration::from_millis(120_000))),
            ("0", None),
            ("120001", None),
            ("", None),
            ("x", None),
            ("-1", None),
            ("5ms", None),
        ] {
            assert_eq!(quit_after_ms(value), expected, "--quit-after-ms={value}");
        }
    }
}

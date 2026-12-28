//! Installing a newer version on the Mac, where no installer does it. This brain unpacks the
//! zipped app into a hidden folder beside the app it runs from, admits it, and exchanges the two
//! in one step, so the app's place always holds a whole app (`docs/development/updates.md`).

use std::ffi::CStr;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use core_foundation::{bundle::CFBundle, string::CFString, url::CFURL};
use kumochi_process::{AppleSigner, ended_within};
use kumochi_protocol::constants::{
    AppleIds, BRAIN_HELPER, CHECK_ARG, CHECK_OK, ProductIdentity, UPDATE_INSTALL_WAIT,
};
use rustix::fs::{Access, CWD, RenameFlags, access, renameat_with};

/// The unpacked app's name in its hidden folder. Never `.app`: macOS would take it for a second
/// Kumochi.
const COPY: &str = "app";

/// Where an install stopped: the one fixed word a person's report can carry, never a path.
type Step = &'static str;

/// The app the brain at `exe` is nested in.
fn app_of(exe: &Path) -> Option<&Path> {
    let nested = Path::new("Contents").join(BRAIN_HELPER);
    let app = exe.ancestors().nth(nested.components().count())?;
    exe.ends_with(&nested).then_some(app)
}

/// The app this brain was started from, by the path it was started at.
fn own_app() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(app_of(&exe).ok_or(ErrorKind::NotFound)?.to_path_buf())
}

/// The hidden folder beside `app` that `word` names for the edition whose shell is `id`:
/// `.ai.kumochi.shell.update` beside `Kumochi.app`. Named after the identifier and not the app,
/// which a person can rename, so the name is Kumochi's own and what it holds may be removed.
fn beside(app: &Path, id: &str, word: &str) -> PathBuf {
    app.with_file_name(format!(".{id}.{word}"))
}

/// Removes the folder at `path` and all in it, through no link. None there is fine.
fn clear(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Exchanges two folders in one step: each name then holds the other's files, whole.
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    Ok(renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE)?)
}

/// Which folder is at `app` now: its device and number, which another app in that place
/// doesn't have.
fn place(app: &Path) -> io::Result<(u64, u64)> {
    fs::symlink_metadata(app).map(|app| (app.dev(), app.ino()))
}

/// Whether `app` can be replaced where it is: this account may write the app's own folder,
/// which moving it needs, and two folders in a hidden one beside it can be exchanged, as an
/// install does.
fn replaceable(app: &Path, id: &str) -> bool {
    let probe = beside(app, id, "probe");
    let (a, b) = (probe.join("a"), probe.join("b"));
    let exchanged = || {
        let made = clear(&probe).and_then(|()| fs::create_dir(&probe));
        let done = made
            .and_then(|()| fs::create_dir(&a))
            .and_then(|()| fs::create_dir(&b))
            .and_then(|()| exchange(&a, &b));
        done.and(clear(&probe))
    };
    access(app, Access::WRITE_OK).is_ok() && exchanged().is_ok()
}

/// Whether this copy can update itself where it is, asked before a newer version is fetched.
/// Not in a folder this account can't write, not an app another account owns, not on a disk
/// that can't exchange two folders, and not in the read-only place macOS runs a downloaded copy
/// from until it is moved.
pub(crate) fn can_install() -> bool {
    let ids = AppleIds::admitted(ProductIdentity::ACTIVE);
    let app = ids.zip(own_app().ok());
    app.is_some_and(|(ids, app)| replaceable(&app, ids.shell))
}

/// The first three numbers of a dotted version, a missing one 0: `14.0` is `[14, 0, 0]`.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut numbers = [0; 3];
    for (number, part) in numbers.iter_mut().zip(version.split('.')) {
        *number = part.parse().ok()?;
    }
    Some(numbers)
}

/// Whether the app at `app` says it opens on a system with version `system`: its
/// `LSMinimumSystemVersion` isn't above it. macOS refuses to open one that is, though its
/// programs still run by path, so the staged brain's check can't tell. An app that doesn't
/// say is refused.
fn opens_on(app: &Path, system: Option<[u32; 3]>) -> bool {
    let lowest = CFURL::from_path(app, true)
        .and_then(CFBundle::new)
        .and_then(|bundle| {
            let key = CFString::from_static_string("LSMinimumSystemVersion");
            let lowest = bundle
                .info_dictionary()
                .find(&key)?
                .downcast::<CFString>()?;
            numbers(&lowest.to_string())
        });
    lowest
        .zip(system)
        .is_some_and(|(lowest, system)| lowest <= system)
}

/// This system's version.
fn system() -> Option<[u32; 3]> {
    let version = super::capture::os_version()?;
    numbers(CStr::from_bytes_until_nul(&version).ok()?.to_str().ok()?)
}

/// Runs `command`, which reads `input` and says nothing, and gives its exit code: none once it
/// was ended, after a third of the time the shell waits for this brain.
#[expect(clippy::disallowed_methods, reason = "spawns while holding spawn_lock")]
fn run(command: &mut Command, input: Stdio) -> io::Result<Option<i32>> {
    command
        .stdin(input)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = {
        let _spawning = crate::platform::spawn_lock();
        command.spawn()?
    };
    ended_within(child, UPDATE_INSTALL_WAIT / 3)
}

/// Unpacks the zipped app in `held` into the empty folder `stage` and gives where it is. ditto
/// reads the open file, not a path, so what is unpacked is what was hashed. The archive holds
/// one folder, the app, which loses its `.app` name before anything else looks at it.
fn unpack(held: &File, stage: &Path) -> io::Result<PathBuf> {
    let mut ditto = Command::new("/usr/bin/ditto");
    ditto.args(["-x", "-k", "/dev/fd/0"]).arg(stage);
    if run(&mut ditto, held.try_clone()?.into())? != Some(0) {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut unpacked = fs::read_dir(stage)?;
    let (Some(only), None) = (unpacked.next().transpose()?, unpacked.next()) else {
        return Err(ErrorKind::InvalidData.into());
    };
    if !only.file_type()?.is_dir() {
        return Err(ErrorKind::InvalidData.into());
    }
    let copy = stage.join(COPY);
    fs::rename(only.path(), &copy)?;
    Ok(copy)
}

/// Puts the app zipped in `held` in the place of `app`, an app of the edition whose shell is
/// `id`, when `admit` says yes to the unpacked copy and the folder at `app` is still `seen`,
/// the one this brain decided for: another account may have installed since. Until the
/// exchange `app` is untouched; after it the old app is kept whole beside the new one, hidden.
/// What an earlier try left goes first, and a try that fails leaves nothing.
fn replace(
    app: &Path,
    id: &str,
    seen: (u64, u64),
    held: &File,
    admit: impl FnOnce(&Path) -> Result<(), Step>,
) -> Result<(), Step> {
    let (stage, previous) = (beside(app, id, "update"), beside(app, id, "previous"));
    let unpacked = clear(&stage)
        .and_then(|()| fs::create_dir(&stage))
        .and_then(|()| unpack(held, &stage));
    let replaced = unpacked.map_err(|_| "unpack").and_then(|copy| {
        admit(&copy)?;
        let still = place(app).is_ok_and(|now| now == seen);
        let exchanged = still.then(|| exchange(app, &copy));
        exchanged.and_then(Result::ok).ok_or("exchange")
    });
    // Keeping the old app can fail without undoing the install; a failed try keeps nothing.
    let kept = match replaced {
        Ok(()) => clear(&previous).and_then(|()| fs::rename(&stage, &previous)),
        Err(_) => clear(&stage),
    };
    if let Err(error) = kept {
        tracing::warn!(%error, "the update's folder beside the app wasn't tidied");
    }
    replaced
}

/// Notes which app this brain runs from, as the one-shot's first act and before anything is
/// decided, and gives what installs over it: the newer version zipped in the open file whose
/// size and SHA-256 the caller just checked. The unpacked app must be sealed, nested code and
/// all, by the team and certificate class that signed this brain, must open on this system,
/// and its own brain must answer [`CHECK_ARG`]. The caller holds the lock it gives until this
/// returns, and the shell that asked then opens the app again. A refusal leaves the app
/// untouched and its step in the log.
pub(crate) fn installer() -> impl FnOnce(&Path, &File, File) -> io::Result<()> {
    let noted = own_app().and_then(|app| Ok((place(&app)?, app)));
    move |_archive, held, _lock| {
        let ids = AppleIds::admitted(ProductIdentity::ACTIVE).ok_or(ErrorKind::Unsupported)?;
        let (seen, app) = noted?;
        let installed = replace(&app, ids.shell, seen, held, |copy| {
            let mut brain = Command::new(copy.join("Contents").join(BRAIN_HELPER));
            brain.arg(CHECK_ARG);
            if !AppleSigner::sealed_as_own(copy, ids.brain, ids.shell) {
                return Err("seal");
            }
            if !opens_on(copy, system()) {
                return Err("system");
            }
            let checked = run(&mut brain, Stdio::null());
            let fits = checked.is_ok_and(|code| code == Some(CHECK_OK.into()));
            fits.then_some(()).ok_or("check")
        });
        installed.map_err(|step| {
            tracing::warn!(step, "the newer version wasn't installed");
            ErrorKind::Other.into()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::fixture_support::Scratch;

    /// A made-up edition's identifier, which names the hidden folders.
    const ID: &str = "test.kumochi.shell";

    /// A made-up app at `dir/<name>` that says `mark`.
    fn app(dir: &Path, name: &str, mark: &str) -> PathBuf {
        let app = dir.join(name);
        fs::create_dir_all(app.join("Contents")).expect("an app");
        fs::write(app.join("Contents/mark"), mark).expect("its mark");
        app
    }

    /// A `ditto` zip of `source` beside it: with `--keepParent`, the archive a release has.
    #[expect(
        clippy::disallowed_methods,
        reason = "a test's own ditto, which inherits nothing"
    )]
    fn zipped(source: &Path, how: &[&str]) -> File {
        let zip = source.with_extension("zip");
        let made = Command::new("/usr/bin/ditto")
            .args(["-c", "-k"])
            .args(how)
            .args([source, &zip])
            .status();
        assert!(made.expect("ditto ran").success());
        File::open(zip).expect("the archive")
    }

    fn says(app: &Path) -> String {
        fs::read_to_string(app.join("Contents/mark")).unwrap_or_default()
    }

    /// The installed app, and the archive of a newer one made in another folder of `scratch`.
    fn pair(scratch: &Scratch) -> (PathBuf, File) {
        let newer = app(&scratch.dir().join("made"), "Kumochi.app", "new");
        let installed = app(&scratch.dir().join("place"), "Kumochi.app", "old");
        (installed, zipped(&newer, &["--keepParent"]))
    }

    /// [`replace`] over the app that is at `installed` now.
    fn replaced(
        installed: &Path,
        held: &File,
        admit: impl FnOnce(&Path) -> Result<(), Step>,
    ) -> Result<(), Step> {
        replace(installed, ID, place(installed).expect("there"), held, admit)
    }

    /// Without this the brain would look for its app above the wrong folder, or take any
    /// program's folder for one.
    #[test]
    fn the_app_is_the_one_the_brain_is_nested_in() {
        let nested = Path::new("/X/Kumochi Dev.app/Contents").join(BRAIN_HELPER);
        assert_eq!(app_of(&nested), Some(Path::new("/X/Kumochi Dev.app")));
        assert_eq!(app_of(Path::new("/X/target/debug/kumochid")), None);
        let hidden = beside(Path::new("/X/Kumochi Dev.app"), ID, "update");
        assert_eq!(hidden, Path::new("/X/.test.kumochi.shell.update"));
    }

    /// The whole install: the new app is in the old one's place, the old one is kept whole and
    /// hidden under a name that isn't an app's, and what earlier tries left is gone.
    #[test]
    fn the_new_app_takes_the_old_ones_place_and_the_old_one_is_kept() {
        let scratch = Scratch::new("update-mac-replaces");
        let (installed, held) = pair(&scratch);
        let (stage, previous) = (
            beside(&installed, ID, "update"),
            beside(&installed, ID, "previous"),
        );
        fs::create_dir_all(stage.join("half")).expect("a stale unpack");
        app(&previous, COPY, "older");
        let admit = |copy: &Path| (says(copy) == "new").then_some(()).ok_or("seal");
        assert_eq!(replaced(&installed, &held, admit), Ok(()));
        assert_eq!(says(&installed), "new");
        assert_eq!(says(&previous.join(COPY)), "old");
        assert!(!stage.exists(), "nothing staged stays");
    }

    /// The hidden folders are named after the edition, not after the app, which a person can
    /// rename. Folders beside a renamed app that carry its name are someone's own and keep what
    /// they hold: named after the app, an install would empty them.
    #[test]
    fn folders_named_after_a_renamed_app_are_left_alone() {
        let scratch = Scratch::new("update-mac-renamed");
        let newer = app(&scratch.dir().join("made"), "Kumochi.app", "new");
        let installed = app(&scratch.dir().join("place"), "Work.app", "old");
        let held = zipped(&newer, &["--keepParent"]);
        let own = [".Work.update", ".Work.previous", ".Work.probe"].map(|name| {
            let kept = installed.with_file_name(name).join("kept");
            fs::create_dir_all(&kept).expect("a person's folder");
            kept
        });
        assert!(replaceable(&installed, ID));
        assert_eq!(replaced(&installed, &held, |_| Ok(())), Ok(()));
        assert_eq!(says(&installed), "new");
        assert_eq!(replaced(&installed, &held, |_| Err("seal")), Err("seal"));
        assert!(own.iter().all(|kept| kept.is_dir()), "{own:?}");
    }

    /// An app that isn't admitted replaces nothing and leaves nothing, the copy kept from the
    /// last install stays, and the step it stopped at is the refusal's own.
    #[test]
    fn an_app_that_is_not_admitted_replaces_nothing() {
        let scratch = Scratch::new("update-mac-refused");
        let (installed, held) = pair(&scratch);
        let previous = beside(&installed, ID, "previous");
        app(&previous, COPY, "older");
        for step in ["seal", "system", "check"] {
            assert_eq!(replaced(&installed, &held, |_| Err(step)), Err(step));
            assert_eq!(says(&installed), "old");
            assert_eq!(says(&previous.join(COPY)), "older");
            let stage = beside(&installed, ID, "update");
            assert!(!stage.exists(), "nothing staged stays");
        }
    }

    /// Another account may install while this brain unpacks. The app this brain decided for is
    /// then no longer the one in that place, and the one that is stays: without the look right
    /// before the exchange, an older version would go over a newer one.
    #[test]
    fn an_app_another_install_put_there_meanwhile_stays() {
        let scratch = Scratch::new("update-mac-moved");
        let (installed, held) = pair(&scratch);
        let other = app(&scratch.dir().join("other"), "Kumochi.app", "newest");
        let meanwhile = |_: &Path| exchange(&installed, &other).map_err(|_| "seal");
        assert_eq!(replaced(&installed, &held, meanwhile), Err("exchange"));
        assert_eq!(says(&installed), "newest");
        assert_eq!(says(&other), "old");
    }

    /// Only an archive with the app as its one root is unpacked into the app's place: not one
    /// with something beside the app, and not other bytes.
    #[test]
    fn an_archive_that_is_not_one_app_replaces_nothing() {
        let scratch = Scratch::new("update-mac-archive");
        let (installed, _) = pair(&scratch);
        let two = scratch.dir().join("two");
        app(&two, "Kumochi.app", "new");
        fs::write(two.join("beside"), "x").expect("a second root");
        let other = scratch.dir().join("other");
        fs::write(&other, "not a zip").expect("other bytes");
        for held in [zipped(&two, &[]), File::open(other).expect("opened")] {
            assert_eq!(replaced(&installed, &held, |_| Ok(())), Err("unpack"));
            assert_eq!(says(&installed), "old");
        }
    }

    /// A copy whose folder can't be written, or that this account may not write itself, as
    /// one another account put there, can't update itself and is told so before anything is
    /// fetched; one that can leaves no trace of the question. Without the look at the app
    /// itself the exchange of the two empty folders passes and every install then fails.
    #[test]
    fn only_an_app_this_account_can_move_is_replaceable() {
        let scratch = Scratch::new("update-mac-place");
        let (installed, _) = pair(&scratch);
        let place = installed.parent().expect("place");
        assert!(replaceable(&installed, ID));
        assert_eq!(fs::read_dir(place).expect("listed").count(), 1, "no trace");
        for locked in [place, &installed] {
            fs::set_permissions(locked, fs::Permissions::from_mode(0o555)).expect("read-only");
            let refused = !replaceable(&installed, ID);
            fs::set_permissions(locked, fs::Permissions::from_mode(0o755)).expect("writable");
            assert!(refused, "{}", locked.display());
        }
    }

    /// An app says the lowest macOS it opens on, and macOS refuses to open it below that while
    /// its programs still run by path. One that needs a newer system than this one, or doesn't
    /// say, takes no app's place: it would be an app that can't be opened.
    #[test]
    fn an_app_for_a_newer_system_is_not_admitted() {
        let scratch = Scratch::new("update-mac-system");
        let says = |name: &str, key: &str| {
            let app = app(scratch.dir(), name, "new");
            let info = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
                <key>{key}</key><string>14.0</string></dict></plist>"#
            );
            fs::write(app.join("Contents/Info.plist"), info).expect("its Info.plist");
            app
        };
        let lowest = says("lowest", "LSMinimumSystemVersion");
        assert!(opens_on(&lowest, Some([14, 0, 0])));
        assert!(opens_on(&lowest, Some([26, 5, 1])));
        assert!(!opens_on(&lowest, Some([13, 6, 7])), "an older system");
        assert!(!opens_on(&lowest, None), "a system that didn't say");
        let silent = says("silent", "CFBundleName");
        assert!(!opens_on(&silent, Some([26, 5, 1])), "no lowest system");
        let bare = app(scratch.dir(), "bare", "new");
        assert!(!opens_on(&bare, Some([26, 5, 1])), "no Info.plist");
        assert!(system().is_some_and(|system| system >= [14, 0, 0]));
        assert_eq!(numbers("14"), Some([14, 0, 0]));
        assert_eq!(numbers("x.1"), None);
    }
}

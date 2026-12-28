//! Installing a newer version on the Mac, where no installer does it. This brain unpacks the
//! zipped app into a hidden folder beside the app it runs from, admits it, and exchanges the two
//! in one step, so the app's place always holds a whole app (`docs/development/updates.md`).

use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use kumochi_process::{AppleSigner, ended_within};
use kumochi_protocol::constants::{
    AppleIds, BRAIN_HELPER, CHECK_ARG, CHECK_OK, ProductIdentity, UPDATE_INSTALL_WAIT,
};
use rustix::fs::{CWD, RenameFlags, renameat_with};

/// The unpacked app's name in its hidden folder. Never `.app`: macOS would take it for a second
/// Kumochi.
const COPY: &str = "app";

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

/// The hidden folder beside `app` that `word` names: `.Kumochi.update` beside `Kumochi.app`.
fn beside(app: &Path, word: &str) -> io::Result<PathBuf> {
    let stem = app.file_stem().and_then(|stem| stem.to_str());
    let stem = stem.ok_or(ErrorKind::InvalidInput)?;
    Ok(app.with_file_name(format!(".{stem}.{word}")))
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

/// Whether `app` can be replaced where it is: a hidden folder is made beside it and two
/// folders in it are exchanged, as an install does.
fn replaceable(app: &Path) -> bool {
    let tried = beside(app, "probe").and_then(|probe| {
        let (a, b) = (probe.join("a"), probe.join("b"));
        let made = clear(&probe).and_then(|()| fs::create_dir(&probe));
        let done = made
            .and_then(|()| fs::create_dir(&a))
            .and_then(|()| fs::create_dir(&b))
            .and_then(|()| exchange(&a, &b));
        done.and(clear(&probe))
    });
    tried.is_ok()
}

/// Whether this copy can update itself where it is, asked before a newer version is fetched.
/// Not in a folder this account can't write, not on a disk that can't exchange two folders,
/// and not in the read-only place macOS runs a downloaded copy from until it is moved.
pub(crate) fn can_install() -> bool {
    own_app().is_ok_and(|app| replaceable(&app))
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

/// Puts the app zipped in `held` in `app`'s place when `admit` says yes to the unpacked copy.
/// Until the exchange `app` is untouched; after it the old app is kept whole beside the new
/// one, hidden. What an earlier try left goes first, and a try that fails leaves nothing.
fn replace(app: &Path, held: &File, admit: impl FnOnce(&Path) -> bool) -> io::Result<()> {
    let (stage, previous) = (beside(app, "update")?, beside(app, "previous")?);
    clear(&stage)?;
    fs::create_dir(&stage)?;
    let replaced = unpack(held, &stage).and_then(|copy| {
        if !admit(&copy) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        exchange(app, &copy)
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

/// Installs the newer version zipped in `held`, the open file whose size and SHA-256 the caller
/// just checked, over the app this brain runs from. The unpacked app must be sealed, nested
/// code and all, by the team and certificate class that signed this brain, and its own brain
/// must answer [`CHECK_ARG`]. The caller holds `_lock` until this returns, and the shell that
/// asked then opens the app again.
///
/// # Errors
/// Fails, with the app untouched, when this brain isn't nested in an app of an edition the Mac
/// admits, or the archive can't be unpacked, admitted or exchanged.
pub fn run_installer(_archive: &Path, held: &File, _lock: File) -> io::Result<()> {
    let ids = AppleIds::admitted(ProductIdentity::ACTIVE).ok_or(ErrorKind::Unsupported)?;
    replace(&own_app()?, held, |copy| {
        let mut brain = Command::new(copy.join("Contents").join(BRAIN_HELPER));
        brain.arg(CHECK_ARG);
        AppleSigner::sealed_as_own(copy, ids.brain, ids.shell)
            && run(&mut brain, Stdio::null()).is_ok_and(|code| code == Some(CHECK_OK.into()))
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::fixture_support::Scratch;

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

    /// Without this the brain would look for its app above the wrong folder, or take any
    /// program's folder for one.
    #[test]
    fn the_app_is_the_one_the_brain_is_nested_in() {
        let nested = Path::new("/X/Kumochi Dev.app/Contents").join(BRAIN_HELPER);
        assert_eq!(app_of(&nested), Some(Path::new("/X/Kumochi Dev.app")));
        assert_eq!(app_of(Path::new("/X/target/debug/kumochid")), None);
        let hidden = beside(Path::new("/X/Kumochi Dev.app"), "update").expect("named");
        assert_eq!(hidden, Path::new("/X/.Kumochi Dev.update"));
    }

    /// The whole install: the new app is in the old one's place, the old one is kept whole and
    /// hidden under a name that isn't an app's, and what earlier tries left is gone.
    #[test]
    fn the_new_app_takes_the_old_ones_place_and_the_old_one_is_kept() {
        let scratch = Scratch::new("update-mac-replaces");
        let (installed, held) = pair(&scratch);
        let place = installed.parent().expect("place");
        fs::create_dir_all(place.join(".Kumochi.update/half")).expect("a stale unpack");
        app(&place.join(".Kumochi.previous"), COPY, "older");
        replace(&installed, &held, |copy| says(copy) == "new").expect("installed");
        assert_eq!(says(&installed), "new");
        assert_eq!(says(&place.join(".Kumochi.previous").join(COPY)), "old");
        assert!(
            !place.join(".Kumochi.update").exists(),
            "nothing staged stays"
        );
    }

    /// An app that isn't admitted replaces nothing and leaves nothing, and the copy kept from
    /// the last install stays.
    #[test]
    fn an_app_that_is_not_admitted_replaces_nothing() {
        let scratch = Scratch::new("update-mac-refused");
        let (installed, held) = pair(&scratch);
        let place = installed.parent().expect("place");
        app(&place.join(".Kumochi.previous"), COPY, "older");
        let refused = replace(&installed, &held, |_| false).expect_err("refused");
        assert_eq!(refused.kind(), ErrorKind::PermissionDenied);
        assert_eq!(says(&installed), "old");
        assert_eq!(says(&place.join(".Kumochi.previous").join(COPY)), "older");
        assert!(
            !place.join(".Kumochi.update").exists(),
            "nothing staged stays"
        );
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
            let refused = replace(&installed, &held, |_| true).expect_err("refused");
            assert_eq!(refused.kind(), ErrorKind::InvalidData);
            assert_eq!(says(&installed), "old");
        }
    }

    /// A copy whose folder can't be written can't update itself, and is told so before
    /// anything is fetched; one that can leaves no trace of the question.
    #[test]
    fn only_an_app_in_a_folder_it_can_write_is_replaceable() {
        let scratch = Scratch::new("update-mac-place");
        let (installed, _) = pair(&scratch);
        let place = installed.parent().expect("place");
        assert!(replaceable(&installed));
        assert_eq!(fs::read_dir(place).expect("listed").count(), 1, "no trace");
        fs::set_permissions(place, fs::Permissions::from_mode(0o555)).expect("read-only");
        let refused = !replaceable(&installed);
        fs::set_permissions(place, fs::Permissions::from_mode(0o755)).expect("writable again");
        assert!(refused);
    }
}

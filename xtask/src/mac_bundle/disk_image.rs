//! `cargo xtask mac-disk-image`: the disk image a Mac build is downloaded in. It holds the app, a
//! link to Applications beside it, the sunrise picture behind both, the layout file that opens
//! the window at its size with each icon in its place, and the app icon as the volume's own. The
//! app goes in as it is: nothing here signs, notarizes or changes it.
//! More: `docs/development/mac-disk-image.md`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};

use super::layout::{self, Layout, PICTURE_FILE, PICTURE_FOLDER};
use super::{icon, private_output, process};

pub(crate) const USAGE: &str = "  mac-disk-image <Name.app> <new-file.dmg>
                    Copy that app, as it is, into a compressed disk image named after it.
                    Its window opens on the sunrise picture with the app on the left and
                    Applications on the right. The image is opened hidden and checked before
                    it gets its name: the app, the link, the layout, the picture and the
                    volume's icon. A run that fails keeps its work folder, <new-file>.work.
                    Signs and notarizes nothing";

/// The picture behind the icons: one TIFF holding 2560 x 1600 pt at 1x and at 2x, so a window
/// pulled larger than it opens still shows sky.
const PICTURE: &[u8] = include_bytes!("../../../assets/installer/mac-disk-image.tiff");
/// The window's left, top, width and height: 400 pt of picture under macOS 26's 32 pt title bar.
const WINDOW: [u32; 4] = [200, 120, 680, 432];
/// An icon's slot, in which Finder draws the app's icon at about 102 pt.
const ICON_SIZE: u8 = 128;
const TEXT_SIZE: u8 = 12;
/// The centres of the two icons, at either end of the picture's arrow.
const APP_AT: (u32, u32) = (176, 238);
const APPLICATIONS_AT: (u32, u32) = (504, 238);
const APPLICATIONS: &str = "Applications";
const LAYOUT_FILE: &str = ".DS_Store";
/// The file Finder shows as a volume's icon when the volume carries [`CUSTOM_ICON`].
const VOLUME_ICON: &str = ".VolumeIcon.icns";
const FINDER_INFO: &str = "com.apple.FinderInfo";
/// Finder's information for a folder with one flag set: it has a custom icon.
const CUSTOM_ICON: &str = "0000000000000000040000000000000000000000000000000000000000000000";
const HDIUTIL: &str = "/usr/bin/hdiutil";
const XATTR: &str = "/usr/bin/xattr";
/// The longest one copy, image or mount step may take.
const STEP_WAIT: Duration = Duration::from_mins(5);
/// What hdiutil says when something else still holds an image or a volume.
const BUSY: &str = "Resource busy";
/// How long a busy image or volume gets before the one further try.
const BUSY_WAIT: Duration = Duration::from_secs(2);
/// Why a failed run's folder stays, and what to do with it.
const KEPT: &str = "the work folder beside the image is kept, since a volume may still be mounted \
    in it: detach any that `hdiutil info` lists there, then delete the folder";

pub(crate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let (Some(app), Some(image), None) = (args.next(), args.next(), args.next()) else {
        bail!("mac-disk-image takes an app and a new .dmg file");
    };
    build(Path::new(&app), Path::new(&image))?;
    println!("mac-disk-image: built and checked; the image isn't signed or notarized");
    Ok(())
}

/// Builds `image` from `app`: packed and checked in a work folder, then given its name.
pub(super) fn build(app: &Path, image: &Path) -> Result<()> {
    let name = app.file_name().and_then(|name| name.to_str());
    let named = name.and_then(|name| Some((name, name.strip_suffix(".app")?)));
    let (name, volume) = named.context("the app is a folder named <Name>.app")?;
    ensure!(
        !app.is_symlink() && app.join("Contents").is_dir(),
        "the app is a folder named <Name>.app"
    );
    ensure!(
        image
            .extension()
            .is_some_and(|extension| extension == "dmg")
            && !image.try_exists()?,
        "the image is a new .dmg file"
    );
    let mut items = [
        (name, APP_AT.0, APP_AT.1),
        (APPLICATIONS, APPLICATIONS_AT.0, APPLICATIONS_AT.1),
    ];
    items.sort_by_key(|(name, ..)| name.to_lowercase());
    let layout = layout::write(&Layout {
        volume,
        window: WINDOW,
        icon_size: ICON_SIZE,
        text_size: TEXT_SIZE,
        items: &items,
    })?;
    in_work(image, |work| {
        let packed = pack(app, name, volume, &layout, work)?;
        mounted(&packed, &work.join("check"), &["-readonly"], |root| {
            inspect(root, name, volume, &layout)
        })?;
        Ok(packed)
    })
}

/// Runs `make` in a new private folder beside `image` and gives the image it returns its name.
/// Only then is the folder removed. After any failure it stays as it is: a volume may still be
/// mounted in it, and deleting through one would empty its image. Nothing else is ever deleted.
fn in_work(image: &Path, make: impl FnOnce(&Path) -> Result<PathBuf>) -> Result<()> {
    let work = image.with_extension("work");
    private_output(&work)?;
    // A hard link refuses a name that was taken meanwhile; a rename would replace that file.
    let named = make(&work).and_then(|made| {
        fs::hard_link(made, image).context("naming the image, which must not exist yet")
    });
    match named {
        Ok(()) => fs::remove_dir_all(&work).context("removing the work folder"),
        Err(error) => Err(error.context(KEPT)),
    }
}

/// Stages the volume's files in `work`, makes a writable image of them, sets the volume's icon
/// flag on it mounted, and compresses it; the compressed image, still in `work`.
fn pack(app: &Path, name: &str, volume: &str, layout: &[u8], work: &Path) -> Result<PathBuf> {
    let root = work.join("root");
    fs::create_dir_all(root.join(PICTURE_FOLDER))?;
    // Asked for by name, so no setting in the environment drops what a signature seals.
    let whole = ["--rsrc", "--extattr", "--acl"];
    tool("/usr/bin/ditto", &whole, &[app, &root.join(name)])?;
    std::os::unix::fs::symlink("/Applications", root.join(APPLICATIONS))?;
    fs::write(root.join(PICTURE_FOLDER).join(PICTURE_FILE), PICTURE)?;
    fs::write(root.join(LAYOUT_FILE), layout)?;
    fs::write(root.join(VOLUME_ICON), icon::app_icon()?)?;
    let create = ["create", "-fs", "HFS+", "-format", "UDRW"];
    let create = [&create[..], &["-volname", volume, "-srcfolder"]].concat();
    // A new image can be busy for a moment; the second try writes a fresh file.
    let writable = [work.join("writable.dmg"), work.join("writable-2.dmg")];
    let made = hdiutil(&[
        (&create, &[&root, &writable[0]]),
        (&create, &[&root, &writable[1]]),
    ])?;
    // The flag belongs to the volume's own folder, which no staged file can carry.
    mounted(&writable[made], &work.join("volume"), &[], |volume| {
        tool(XATTR, &["-wx", FINDER_INFO, CUSTOM_ICON], &[volume]).map(drop)
    })?;
    let packed = work.join("packed.dmg");
    let convert = [
        "convert",
        "-format",
        "UDZO",
        "-imagekey",
        "zlib-level=9",
        "-o",
    ];
    hdiutil(&[(&convert, &[&packed, &writable[made]])])?;
    Ok(packed)
}

/// Refuses the mounted volume at `root` unless it holds what [`pack`] put there: the volume's
/// name, the app, the link, the layout, the picture and the icon.
fn inspect(root: &Path, name: &str, volume: &str, layout: &[u8]) -> Result<()> {
    let picture = format!("{PICTURE_FOLDER}/{PICTURE_FILE}");
    for (file, bytes) in [
        (LAYOUT_FILE, layout),
        (&picture, PICTURE),
        (VOLUME_ICON, &icon::app_icon()?),
    ] {
        ensure!(
            fs::read(root.join(file)).ok().as_deref() == Some(bytes),
            "the image's {file} isn't the one this task writes"
        );
    }
    ensure!(
        root.join(name).join("Contents").is_dir(),
        "the image holds no app"
    );
    ensure!(
        fs::read_link(root.join(APPLICATIONS)).ok().as_deref() == Some(Path::new("/Applications")),
        "the image's Applications isn't a link to /Applications"
    );
    let flag = tool(XATTR, &["-px", FINDER_INFO], &[root])?;
    let flag: String = String::from_utf8_lossy(&flag).split_whitespace().collect();
    ensure!(
        flag == CUSTOM_ICON,
        "the image's volume doesn't carry its icon flag"
    );
    // The picture is found by the volume's name, so a wrong name opens a white window.
    let info = tool("/usr/sbin/diskutil", &["info"], &[root])?;
    let named = String::from_utf8_lossy(&info)
        .lines()
        .any(|line| line.trim().strip_prefix("Volume Name:").map(str::trim) == Some(volume));
    ensure!(named, "the image's volume isn't named after the app");
    Ok(())
}

/// Runs `act` on `image` mounted at the new folder `at`, where neither Finder nor the desktop
/// shows it, and unmounts it whatever `act` returned.
fn mounted(
    image: &Path,
    at: &Path,
    access: &[&str],
    act: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    fs::create_dir(at)?;
    let attach = ["attach", "-nobrowse", "-noautoopen"];
    let attach = [&attach[..], access, &["-mountpoint"]].concat();
    hdiutil(&[(&attach, &[at, image])])?;
    let acted = act(at);
    // A volume that stays mounted outranks what `act` found: its folder must then be kept.
    hdiutil(&[(&["detach"], &[at]), (&["detach", "-force"], &[at])])
        .context("unmounting the image")?;
    acted
}

/// Runs hdiutil with each of `tries`, arguments then paths, until one succeeds; which one did.
/// Only a failure that says [`BUSY`] moves on to the next try, after [`BUSY_WAIT`]. Its output
/// can name paths, so none of it is shown.
// shortcut: busy is read from hdiutil's message, because `create` exits 1 for it like any
// failure; match an exit code instead if every verb gets one.
fn hdiutil(tries: &[(&[&str], &[&Path])]) -> Result<usize> {
    for (index, (args, paths)) in tries.iter().enumerate() {
        let mut command = Command::new(HDIUTIL);
        command.args(*args).args(*paths);
        let output = process::output(HDIUTIL, &mut command, None, STEP_WAIT)?;
        if output.status.success() {
            return Ok(index);
        }
        let busy = String::from_utf8_lossy(&output.stderr).contains(BUSY);
        ensure!(
            busy && index + 1 < tries.len(),
            "hdiutil {} failed ({}, {} bytes of stderr withheld)",
            args.first().copied().unwrap_or_default(),
            output.status,
            output.stderr.len()
        );
        std::thread::sleep(BUSY_WAIT);
    }
    bail!("hdiutil was given nothing to run")
}

/// Runs `program` with `args` and then `paths`, for at most [`STEP_WAIT`]; its stdout.
fn tool(program: &str, args: &[&str], paths: &[&Path]) -> Result<Vec<u8>> {
    let mut command = Command::new(program);
    command.args(args).args(paths);
    process::bounded(program, &mut command, None, STEP_WAIT)
}

#[cfg(test)]
mod tests {
    use std::mem::ManuallyDrop;
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    /// Text only, so no image is made or mounted.
    #[test]
    fn a_run_that_fails_keeps_its_work_folder_and_names_no_image() {
        let scratch = crate::scratch::dir("mac-disk-image-kept");
        let refused = scratch.join("refused.dmg");
        let error = in_work(&refused, |work| {
            fs::write(work.join("packed.dmg"), b"unchecked")?;
            bail!("the check refused it")
        })
        .expect_err("a refused image was named");
        assert_eq!(error.to_string(), KEPT, "what the error says first");
        assert_eq!(error.root_cause().to_string(), "the check refused it");
        assert!(!refused.exists(), "a refused image got its name");
        let left = fs::read(scratch.join("refused.work/packed.dmg")).expect("the kept file");
        assert_eq!(left, b"unchecked", "the work folder's file");

        // A file that takes the name while the image is being made is not replaced.
        let taken = scratch.join("taken.dmg");
        in_work(&taken, |work| {
            fs::write(&taken, b"someone else's")?;
            fs::write(work.join("packed.dmg"), b"checked")?;
            Ok(work.join("packed.dmg"))
        })
        .expect_err("a taken name was replaced");
        let theirs = fs::read(&taken).expect("the other file");
        assert_eq!(theirs, b"someone else's", "the file that took the name");
        assert!(
            scratch.join("taken.work/packed.dmg").exists(),
            "the work folder went"
        );

        let named = scratch.join("named.dmg");
        in_work(&named, |work| {
            fs::write(work.join("packed.dmg"), b"checked")?;
            Ok(work.join("packed.dmg"))
        })
        .expect("a checked image");
        assert_eq!(
            fs::read(&named).expect("the image"),
            b"checked",
            "the image"
        );
        assert!(
            !scratch.join("named.work").exists(),
            "the work folder stayed"
        );
    }

    /// Builds a real image with hdiutil and opens it hidden, which takes a few seconds.
    #[test]
    fn an_image_of_any_app_holds_it_whole_behind_the_window_and_fails_another_window() {
        // Dropped only at the end: after a failure a volume may still be mounted inside.
        let scratch = ManuallyDrop::new(crate::scratch::dir("mac-disk-image"));
        let app = scratch.join("Sample App.app");
        let file = app.join("Contents/Info.plist");
        fs::create_dir_all(app.join("Contents")).expect("a stand-in app");
        fs::write(&file, b"stand-in").expect("its file");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o751)).expect("its mode");
        std::os::unix::fs::symlink("Info.plist", app.join("Contents/Linked")).expect("its link");
        tool(XATTR, &["-w", "com.example.mark", "kept"], &[&file]).expect("its attribute");
        let image = scratch.join("Sample App.dmg");

        build(&app, &image).expect("a disk image");

        assert!(
            !image.with_extension("work").exists(),
            "the work folder stayed"
        );
        let items = [("Applications", 504, 238), ("Sample App.app", 176, 238)];
        let mut window = Layout {
            volume: "Sample App",
            window: [200, 120, 680, 432],
            icon_size: 128,
            text_size: 12,
            items: &items,
        };
        let same = layout::write(&window).expect("the layout");
        window.window[3] = 428;
        let shorter = layout::write(&window).expect("another layout");
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/installer");
        let source = fs::read(assets.join("mac-disk-image.tiff")).expect("the picture");
        let (mut held, mut pictured, mut verdicts) = (None, false, Vec::new());
        // Kept open past the look, so its first unmount is busy and the forced one, after the
        // tool's own two-second wait, has to work.
        let mut open = None;
        mounted(&image, &scratch.join("look"), &["-readonly"], |root| {
            let inside = root.join("Sample App.app/Contents");
            held = Some((
                fs::read(inside.join("Info.plist"))?,
                fs::metadata(inside.join("Info.plist"))?
                    .permissions()
                    .mode()
                    & 0o777,
                fs::read_link(inside.join("Linked"))?,
                tool(
                    XATTR,
                    &["-p", "com.example.mark"],
                    &[&inside.join("Info.plist")],
                )?,
                fs::read_link(root.join("Applications"))?,
            ));
            pictured = fs::read(root.join(".background/background.tiff"))? == source;
            open = Some(fs::File::open(inside.join("Info.plist"))?);
            for (volume, layout) in [
                ("Sample App", &same),
                ("Sample App", &shorter),
                ("Sample", &same),
            ] {
                let verdict = inspect(root, "Sample App.app", volume, layout);
                verdicts.push(verdict.map_err(|error| error.to_string()));
            }
            Ok(())
        })
        .expect("a look inside, unmounted while busy");
        drop(open);
        let whole = (
            b"stand-in".to_vec(),
            0o751,
            PathBuf::from("Info.plist"),
            b"kept\n".to_vec(),
            PathBuf::from("/Applications"),
        );
        assert_eq!(
            held,
            Some(whole),
            "the app's file, mode, link and attribute, and the link"
        );
        assert!(pictured, "the picture isn't the checked-in one");
        let refusals = [
            Ok(()),
            Err("the image's .DS_Store isn't the one this task writes".to_owned()),
            Err("the image's volume isn't named after the app".to_owned()),
        ];
        assert_eq!(
            verdicts, refusals,
            "this window, a shorter one, another name"
        );

        let before = fs::read(&image).expect("the image");
        build(&app, &image).expect_err("an existing image was replaced");
        assert!(
            fs::read(&image).expect("the image") == before,
            "the image changed"
        );
        drop(ManuallyDrop::into_inner(scratch));
    }
}

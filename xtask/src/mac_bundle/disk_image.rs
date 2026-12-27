//! `cargo xtask mac-disk-image`: the disk image a Mac build is downloaded in. It holds the app, a
//! link to Applications beside it, the sunrise picture behind both, the layout file that opens
//! the window at its size with each icon in its place, and the app icon as the volume's own. The
//! app goes in as it is: nothing here signs, notarizes or changes it.
//! More: `docs/development/mac-disk-image.md`.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};

use super::layout::{self, Layout, PICTURE_FILE, PICTURE_FOLDER};
use super::{icon, private_output, process};

pub(crate) const USAGE: &str = "  mac-disk-image <Name.app> <new-file.dmg>
                    Copy that app, as it is, into a compressed disk image named after it.
                    Its window opens on the sunrise picture with the app on the left and
                    Applications on the right. The image is then opened hidden and checked:
                    the app, the link, the layout, the picture and the volume's icon.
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

pub(crate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let (Some(app), Some(image), None) = (args.next(), args.next(), args.next()) else {
        bail!("mac-disk-image takes an app and a new .dmg file");
    };
    build(Path::new(&app), Path::new(&image))?;
    println!("mac-disk-image: built and checked; the image isn't signed or notarized");
    Ok(())
}

/// Builds `image` from `app` in a private work folder beside it, checks it, and removes the
/// folder; an image that fails its check is removed too.
fn build(app: &Path, image: &Path) -> Result<()> {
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
    let work = image.with_extension("work");
    private_output(&work)?;
    let built = pack(app, name, volume, &layout, &work, image)
        .and_then(|()| check(image, &work.join("check"), name, volume, &layout));
    let unchecked = if built.is_err() && image.exists() {
        fs::remove_file(image).context("removing the image that wasn't checked")
    } else {
        Ok(())
    };
    let removed = fs::remove_dir_all(&work).context("removing the work folder");
    built?;
    unchecked?;
    removed
}

/// Stages the volume's files in `work`, makes a writable image of them, sets the volume's icon
/// flag on it mounted, and compresses it to `image`.
fn pack(
    app: &Path,
    name: &str,
    volume: &str,
    layout: &[u8],
    work: &Path,
    image: &Path,
) -> Result<()> {
    let root = work.join("root");
    fs::create_dir_all(root.join(PICTURE_FOLDER))?;
    // ditto keeps what a signature seals: links, permissions and extended attributes.
    tool("/usr/bin/ditto", &[], &[app, &root.join(name)])?;
    std::os::unix::fs::symlink("/Applications", root.join(APPLICATIONS))?;
    fs::write(root.join(PICTURE_FOLDER).join(PICTURE_FILE), PICTURE)?;
    fs::write(root.join(LAYOUT_FILE), layout)?;
    fs::write(root.join(VOLUME_ICON), icon::app_icon()?)?;
    let writable = work.join("writable.dmg");
    let create = ["create", "-quiet", "-fs", "HFS+", "-format", "UDRW"];
    tool(
        HDIUTIL,
        &[&create[..], &["-volname", volume, "-srcfolder"]].concat(),
        &[&root, &writable],
    )?;
    // The flag belongs to the volume's own folder, which no staged file can carry.
    mounted(&writable, &work.join("volume"), &[], |volume| {
        tool(XATTR, &["-wx", FINDER_INFO, CUSTOM_ICON], &[volume]).map(drop)
    })?;
    let convert = ["convert", "-quiet", "-format", "UDZO"];
    tool(
        HDIUTIL,
        &[&convert[..], &["-imagekey", "zlib-level=9", "-o"]].concat(),
        &[image, &writable],
    )?;
    Ok(())
}

/// Opens `image` hidden and read-only at `at` and refuses it unless it holds what [`pack`] put
/// there: the volume's name, the app, the link, the layout, the picture and the icon.
fn check(image: &Path, at: &Path, name: &str, volume: &str, layout: &[u8]) -> Result<()> {
    mounted(image, at, &["-readonly"], |root| {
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
            fs::read_link(root.join(APPLICATIONS)).ok().as_deref()
                == Some(Path::new("/Applications")),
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
    })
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
    let attach = ["attach", "-quiet", "-nobrowse", "-noautoopen"];
    tool(
        HDIUTIL,
        &[&attach[..], access, &["-mountpoint"]].concat(),
        &[at, image],
    )?;
    let acted = act(at);
    let detach = |force: &[&str]| tool(HDIUTIL, &[&["detach", "-quiet"], force].concat(), &[at]);
    let unmounted = detach(&[]).or_else(|_| detach(&["-force"]));
    acted?;
    unmounted.context("unmounting the image")?;
    Ok(())
}

/// Runs `program` with `args` and then `paths`, for at most [`STEP_WAIT`]; its stdout.
fn tool(program: &str, args: &[&str], paths: &[&Path]) -> Result<Vec<u8>> {
    let mut command = Command::new(program);
    command.args(args).args(paths);
    process::bounded(program, &mut command, None, STEP_WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a real image with hdiutil and opens it hidden, which takes a few seconds.
    #[test]
    fn an_image_of_any_app_holds_the_window_and_a_different_layout_fails_its_check() {
        let scratch = crate::scratch::dir("mac-disk-image");
        let app = scratch.join("Sample App.app");
        fs::create_dir_all(app.join("Contents")).expect("a stand-in app");
        fs::write(app.join("Contents/Info.plist"), b"stand-in").expect("its file");
        let image = scratch.join("Sample App.dmg");

        build(&app, &image).expect("a disk image");

        assert!(
            !image.with_extension("work").exists(),
            "the work folder stayed"
        );
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/installer");
        mounted(&image, &scratch.join("look"), &["-readonly"], |root| {
            let inside = fs::read(root.join("Sample App.app/Contents/Info.plist"))?;
            assert_eq!(inside, b"stand-in", "the app's file");
            let link = fs::read_link(root.join("Applications"))?;
            assert_eq!(link, Path::new("/Applications"), "the link");
            let picture = fs::read(root.join(".background/background.tiff"))?;
            let source = fs::read(assets.join("mac-disk-image.tiff"))?;
            assert!(picture == source, "the picture isn't the checked-in one");
            Ok(())
        })
        .expect("a look inside");

        let items = [("Applications", 504, 238), ("Sample App.app", 176, 238)];
        let mut window = Layout {
            volume: "Sample App",
            window: [200, 120, 680, 432],
            icon_size: 128,
            text_size: 12,
            items: &items,
        };
        let same = layout::write(&window).expect("the layout");
        check(
            &image,
            &scratch.join("same"),
            "Sample App.app",
            "Sample App",
            &same,
        )
        .expect("the image holds this window");
        window.window[3] = 428;
        let shorter = layout::write(&window).expect("another layout");
        check(
            &image,
            &scratch.join("shorter"),
            "Sample App.app",
            "Sample App",
            &shorter,
        )
        .expect_err("a window of another height passed");
        check(
            &image,
            &scratch.join("renamed"),
            "Sample App.app",
            "Sample",
            &same,
        )
        .expect_err("another volume name passed");

        let before = fs::read(&image).expect("the image");
        build(&app, &image).expect_err("an existing image was replaced");
        assert!(
            fs::read(&image).expect("the image") == before,
            "the image changed"
        );
    }
}

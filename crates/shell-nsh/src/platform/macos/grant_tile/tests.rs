use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use kumochi_protocol::constants::SHELL_EXE;
use nsh_platform_macos::objc2_app_kit::NSPasteboardWriting as _;
use rustix::fs::CWD;

use super::*;

use crate::scratch;

#[test]
fn the_tile_only_offers_copy_to_another_application() {
    assert_eq!(
        operations(NSDraggingContext::OutsideApplication),
        NSDragOperation::Copy
    );
    assert_eq!(
        operations(NSDraggingContext::WithinApplication),
        NSDragOperation::None
    );
}

/// A click that slips a point or two is no drag, so letting go can't be a drop on the pane that
/// brings up macOS's prompt. Mutation: drag at the first movement.
#[test]
fn a_press_becomes_a_drag_four_points_away() {
    let pressed = NSPoint::new(100.0, 20.0);
    for (dx, dy, drags) in [
        (0.0, 0.0, false),
        (2.0, 2.0, false),
        (-3.9, 0.0, false),
        (4.0, 0.0, true),
        (-3.0, -3.0, true),
    ] {
        let now = NSPoint::new(pressed.x + dx, pressed.y + dy);
        assert_eq!(slipped(pressed, now), drags, "{dx}, {dy}");
    }
}

/// The drag's picture is narrower than the row, so a row grabbed past its name would leave the
/// picture behind the pointer. Mutation: always start the picture where the icon and name lay.
#[test]
fn the_picture_lies_under_the_pointer_wherever_the_row_was_grabbed() {
    let (picture, row) = (110.0, 460.0);
    assert!(
        under(40.0, picture, row).abs() < f64::EPSILON,
        "on the name"
    );
    for pointer in [111.0, 230.0, 400.0, 459.0] {
        let start = under(pointer, picture, row);
        assert!(
            (start..=start + picture).contains(&pointer) && start + picture <= row,
            "{pointer}: {start}"
        );
    }
}

fn stage(bundle: &Path) -> FileId {
    let macos = bundle.join("Contents/MacOS");
    fs::create_dir_all(&macos).expect("a fixture bundle");
    let image = macos.join(SHELL_EXE);
    fs::write(&image, b"identical contents in both bundles").expect("a fixture shell");
    FileId::executable_at(CWD, &image).expect("the fixture shell's identity")
}

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath_isDirectory(
        &NSString::from_str(path.to_str().expect("fixture path")),
        true,
    )
}

#[test]
fn loaded_image_matches_the_kernel_vnode_of_this_executable() {
    let exe = std::env::current_exe().expect("the test executable");
    assert_eq!(
        FileId::running_image(),
        Some(FileId::executable_at(CWD, &exe).expect("the named image"))
    );
}

#[test]
fn the_tile_rejects_duplicates_redirects_and_other_editions_bundles() {
    let scratch = scratch::dir("grant-tile-identity");
    let bundle = scratch.join("Running.app");
    let image = stage(&bundle);
    let dev = NSString::from_str(AppleIds::DEV.shell);
    for (edition, own) in [
        (ProductIdentity::DEV, Some(AppleIds::DEV.shell)),
        (ProductIdentity::RELEASE, Some(AppleIds::RELEASE.shell)),
        (ProductIdentity::GATE, None),
    ] {
        for id in [
            AppleIds::DEV.shell,
            AppleIds::RELEASE.shell,
            ProductIdentity::GATE.shell_app_id,
            AppleIds::DEV.brain,
            AppleIds::RELEASE.brain,
        ] {
            let bound = bind(edition, &NSString::from_str(id), &file_url(&bundle), image);
            assert_eq!(bound.is_some(), own == Some(id), "{edition:?} {id}");
        }
    }
    let web = NSURL::URLWithString(ns_string!("https://example.invalid/Running.app")).expect("URL");
    assert!(bind(ProductIdentity::DEV, &dev, &web, image).is_none());
    assert!(
        bind(
            ProductIdentity::DEV,
            &dev,
            &file_url(&scratch.join("Bare")),
            image
        )
        .is_none()
    );

    let redirected = scratch.join("Redirected.app");
    symlink(&bundle, &redirected).expect("a link, not the running bundle");
    assert!(bind(ProductIdentity::DEV, &dev, &file_url(&redirected), image).is_none());
    let moved = scratch.join("Moved.app");
    fs::rename(&bundle, &moved).expect("rename the running bundle");
    assert_ne!(stage(&bundle), image);
    assert!(bind(ProductIdentity::DEV, &dev, &file_url(&bundle), image).is_none());
}

#[test]
fn a_held_directory_can_supply_its_reference_after_a_move() {
    let scratch = scratch::dir("grant-tile-held-directory");
    let original = scratch.join("Original.app");
    let image = stage(&original);
    let directory = open(&original, DIRECTORY, Mode::empty()).expect("hold the fixture bundle");
    let moved = scratch.join("Moved.app");
    fs::rename(&original, &moved).expect("move the fixture bundle");

    let reference = bind_directory(&directory, image).expect("reference to the held bundle");
    let expected = file_url(&moved).fileReferenceURL().expect("moved bundle");
    assert_eq!(
        reference.absoluteString().expect("held reference"),
        expected.absoluteString().expect("moved reference")
    );
}

#[test]
fn a_reference_must_name_the_held_inode_without_any_path_tail() {
    let prefix = "file:///.file/id=";
    for valid in ["12.345", "12.345/"] {
        assert!(leaf_reference(&format!("{prefix}{valid}"), 345));
    }
    for rejected in [
        "",
        "12.",
        ".345",
        "x.345",
        "12.34",
        "12.345/Contents",
        "12.345//",
    ] {
        assert!(!leaf_reference(&format!("{prefix}{rejected}"), 345));
    }
    assert!(!leaf_reference("file:///Applications/Kumochi.app/", 345));
}

#[test]
fn appkits_file_url_payload_cannot_follow_a_replaced_bundle_path() {
    let scratch = scratch::dir("grant-tile-payload");
    let original = scratch.join("Running.app");
    let image = stage(&original);
    let dev = NSString::from_str(AppleIds::DEV.shell);
    let original_url = file_url(&original);
    let reference =
        bind(ProductIdentity::DEV, &dev, &original_url, image).expect("the process's bundle");
    let serialize = |writer: &NSURL| {
        writer
            .pasteboardPropertyListForType(ns_string!("public.file-url"))
            .expect("AppKit's file URL payload")
            .downcast::<NSString>()
            .expect("text file reference")
    };
    let old_path = serialize(&original_url);
    let pinned = serialize(&reference);
    let moved = scratch.join("Moved.app");
    fs::rename(&original, &moved).expect("rename the source");
    let replacement = stage(&original);
    let resolved_image = |payload: &NSString| {
        let path = NSURL::URLWithString(payload)?.filePathURL()?.path()?;
        FileId::executable_at(
            CWD,
            Path::new(&path.to_string())
                .join("Contents/MacOS")
                .join(SHELL_EXE),
        )
    };
    assert_eq!(resolved_image(&old_path), Some(replacement));
    assert_eq!(resolved_image(&pinned), Some(image));
}

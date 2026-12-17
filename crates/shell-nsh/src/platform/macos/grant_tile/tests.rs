use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use kumochi_protocol::constants::SHELL_EXE;
use nsh_platform_macos::objc2_app_kit::NSPasteboardWriting as _;
use rustix::fs::CWD;

use super::*;

#[path = "../../../../../../tests/support/scratch.rs"]
mod scratch;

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
fn the_tile_rejects_duplicates_redirects_and_non_dev_bundles() {
    let scratch = scratch::dir("grant-tile-identity");
    let bundle = scratch.join("Running.app");
    let image = stage(&bundle);
    let dev = NSString::from_str(AppleIds::DEV.shell);
    assert!(bind(&dev, &file_url(&bundle), image).is_some());
    for wrong in [AppleIds::RELEASE.shell, AppleIds::DEV.brain] {
        assert!(bind(&NSString::from_str(wrong), &file_url(&bundle), image).is_none());
    }
    let web = NSURL::URLWithString(ns_string!("https://example.invalid/Running.app")).expect("URL");
    assert!(bind(&dev, &web, image).is_none());
    assert!(bind(&dev, &file_url(&scratch.join("Bare")), image).is_none());

    let redirected = scratch.join("Redirected.app");
    symlink(&bundle, &redirected).expect("a link, not the running bundle");
    assert!(bind(&dev, &file_url(&redirected), image).is_none());
    let moved = scratch.join("Moved.app");
    fs::rename(&bundle, &moved).expect("rename the running bundle");
    assert_ne!(stage(&bundle), image);
    assert!(bind(&dev, &file_url(&bundle), image).is_none());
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
    let reference = bind(&dev, &original_url, image).expect("the process's bundle");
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

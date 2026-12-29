use super::*;
use crate::mac_bundle::{Mode, sign};

const TEAM: &str = "ABCDE12345";
const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn the_staged_copy_must_match_the_pin_before_signing() {
    let root = crate::scratch::dir("speech-input");
    let pin = NativeFile {
        name: "input",
        bytes: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    };
    let input = root.join(pin.name);
    fs::write(&input, b"abc").unwrap();
    let staged = root.join("staged");
    copy(&root, &staged, &pin).unwrap();
    assert_eq!(fs::read(&staged).unwrap(), b"abc");
    fs::write(&input, b"abd").unwrap();
    assert!(copy(&root, &root.join("changed"), &pin).is_err());
    fs::remove_file(&input).unwrap();
    std::os::unix::fs::symlink(&staged, &input).unwrap();
    assert!(copy(&root, &root.join("linked"), &pin).is_err());
}

#[test]
fn neither_a_missing_library_nor_a_third_library_is_an_approved_pair() {
    let root = crate::scratch::dir("speech-folder");
    File::create_new(root.join(ORT.name)).unwrap();
    assert!(check_folder(&root).is_err());
    File::create_new(root.join(SHERPA.name)).unwrap();
    check_folder(&root).unwrap();
    File::create_new(root.join("extra.dylib")).unwrap();
    assert!(check_folder(&root).is_err());
}

#[test]
fn the_sealed_record_is_checked_against_both_final_files_in_order() {
    let root = crate::scratch::dir("speech-record");
    let path = root.join("record");
    let pins = SignedLibraries {
        ort: SignedFile {
            bytes: 10.try_into().unwrap(),
            sha256: std::array::from_fn(|i| u8::try_from(i).unwrap()),
        },
        sherpa: SignedFile {
            bytes: 20.try_into().unwrap(),
            sha256: [0xfa; 32],
        },
    };
    fs::write(&path, pins.encode()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    check_record(&path, pins, Mode::Dev).unwrap();
    for other in [
        SignedLibraries {
            ort: pins.sherpa,
            sherpa: pins.ort,
        },
        SignedLibraries {
            sherpa: SignedFile {
                sha256: [0xfb; 32],
                ..pins.sherpa
            },
            ..pins
        },
    ] {
        assert!(check_record(&path, other, Mode::Dev).is_err());
    }
    fs::remove_file(&path).unwrap();
    let mut longer = pins.encode().to_vec();
    longer.push(0);
    fs::write(&path, longer).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(check_record(&path, pins, Mode::Dev).is_err());
}

/// One installed beta serves every login of a Mac, so each of them must read its record and both
/// libraries, and none may write them. With a Dev bundle's modes only the installing login could.
#[test]
fn every_login_reads_the_betas_speech_files_and_only_its_builder_a_dev_bundles() {
    let root = crate::scratch::dir("speech-modes");
    let file = root.join("file");
    File::create_new(&file).unwrap();
    let (beta, dev) = (modes(Mode::Beta), modes(Mode::Dev));
    for (shared, private) in [(beta.0, dev.0), (beta.1, dev.1)] {
        assert_eq!(shared & 0o666, 0o444, "{shared:o}");
        assert_eq!(private & 0o077, 0, "{private:o}");
        fs::set_permissions(&file, fs::Permissions::from_mode(shared)).unwrap();
        sealed(&file, shared).unwrap();
        assert!(sealed(&file, private).is_err());
    }
    assert_eq!(beta.0 & 0o111, 0o111, "every login loads the libraries");
}

#[test]
fn a_local_signing_time_is_not_a_timestamp() {
    check_timestamp(b"Timestamp=28 Dec 2026\n").unwrap();
    for display in [
        "Signed Time=28 Dec 2026\n",
        "Timestamp=\n",
        "Timestamp=a\nTimestamp=b\n",
    ] {
        assert!(check_timestamp(display.as_bytes()).is_err());
    }
}

#[test]
fn speech_signatures_must_have_one_unambiguous_native_code_hash() {
    let display = format!(
        "Format=Mach-O thin (arm64)\nCodeDirectory v=20500 flags=0x10000(runtime)\nHash choices=sha256\nTeamIdentifier={TEAM}\nCDHash={HASH}\n"
    );
    assert_eq!(code_hash(display.as_bytes(), TEAM).unwrap(), HASH);
    for altered in [
        display.replace(TEAM, "OTHER12345"),
        display.replace("thin (arm64)", "universal (arm64 x86_64)"),
        display.replace("sha256", "sha1,sha256"),
        display.replace("0x10000", "0x0"),
        display.replace(HASH, &"ab".repeat(32)),
        format!("{display}CDHash={HASH}\n"),
    ] {
        assert!(code_hash(altered.as_bytes(), TEAM).is_err());
    }
}

#[test]
fn a_real_signature_must_constrain_both_codes_not_just_the_team() {
    let root = crate::scratch::dir("speech-constraint");
    let exe = root.join("probe");
    fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
    let entitlements = root.join("empty.plist");
    fs::write(&entitlements, "<plist version=\"1.0\"><dict/></plist>").unwrap();
    let path = root.join("speech.plist");
    let hashes = [HASH.to_owned(), "ff".repeat(20)];
    write_constraint(&path, TEAM, &hashes).unwrap();
    sign(&exe, &entitlements, "-", Mode::Dev, Some(&path)).unwrap();
    check_constraint(&exe, TEAM, &hashes).unwrap();
    assert!(check_constraint(&exe, "OTHER12345", &hashes).is_err());
    assert!(check_constraint(&exe, TEAM, &[HASH.to_owned(), "00".repeat(20)]).is_err());
    sign(&exe, &entitlements, "-", Mode::Dev, None).unwrap();
    assert!(check_constraint(&exe, TEAM, &hashes).is_err());
}

#[test]
fn the_brain_cannot_load_a_private_library_at_startup() {
    let image = "MH_MAGIC_64 ARM64 ALL 0x00 EXECUTE 2 128 DYLDLINK TWOLEVEL
Load command 0
    cmd LC_LOAD_DYLINKER
    name /usr/lib/dyld (offset 12)
Load command 1
    cmd LC_LOAD_DYLIB
    name /usr/lib/libSystem.B.dylib (offset 24)";
    imports::validate(image, None).unwrap();
    let lazy = format!("{image}\n    options delay-init");
    let misleading = image.replace(
        "/usr/lib/libSystem",
        "/usr/lib/a (offset 9)/../../../tmp/lib",
    );
    assert_eq!(
        [lazy, misleading].map(|text| imports::validate(&text, None).is_err()),
        [true, true]
    );
    let private = image.replace(
        "/usr/lib/libSystem.B.dylib",
        &format!("@rpath/{}", ORT.name),
    );
    assert!(imports::validate(&private, None).is_err());
    let search = image.replace("LC_LOAD_DYLIB", "LC_RPATH").replace(
        "name /usr/lib/libSystem.B.dylib (offset 24)",
        "path @loader_path (offset 12)",
    );
    assert!(imports::validate(&search, None).is_err());
}

#[test]
fn only_sherpa_can_import_the_runtime_and_only_by_the_sibling_run_path() {
    let tree = format!(
        "MH_MAGIC_64 ARM64 ALL 0x00 DYLIB 4 256 DYLDLINK TWOLEVEL
Load command 0
    cmd LC_ID_DYLIB
    name @rpath/{} (offset 24)
Load command 1
    cmd LC_RPATH
    path @loader_path (offset 12)
Load command 2
    cmd LC_LOAD_DYLIB
    name @rpath/{} (offset 24)
Load command 3
    cmd LC_LOAD_DYLIB
    name /usr/lib/libSystem.B.dylib (offset 24)",
        SHERPA.name, ORT.name
    );
    let validate = |text: &str| imports::validate(text, Some(SHERPA.name));
    validate(&tree).unwrap();
    assert!(imports::validate(&tree, Some(ORT.name)).is_err());
    let five = tree.replace("DYLIB 4 ", "DYLIB 5 ");
    let extra = |cmd| {
        format!("{five}\nLoad command 4\n    cmd {cmd}\n    name /usr/lib/libz.dylib (offset 24)")
    };
    validate(&extra("LC_LOAD_DYLIB")).unwrap();
    for cmd in [
        "LC_DYLD_ENVIRONMENT",
        "LC_LOAD_WEAK_DYLIB",
        "LC_REEXPORT_DYLIB",
        "LC_LAZY_LOAD_DYLIB",
        "LC_LOAD_UPWARD_DYLIB",
        "LC_UNKNOWN",
    ] {
        assert!(validate(&extra(cmd)).unwrap_err().to_string().contains(cmd));
    }
    for altered in [
        tree.replace("ARM64", "X86_64"),
        tree.replace("DYLIB 4 ", "DYLIB 3 "),
        tree.replace(" TWOLEVEL", ""),
        tree.replace("@loader_path", "@executable_path"),
        tree.replace(ORT.name, "other.dylib"),
        tree.replace("/usr/lib/", "/usr/lib/../../tmp/"),
        format!("{tree}\n{tree}"),
    ] {
        assert!(validate(&altered).is_err(), "{altered}");
    }
}

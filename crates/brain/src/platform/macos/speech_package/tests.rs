use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};

use kumochi_protocol::constants::ProductIdentity;
use sha2::{Digest as _, Sha256};

use super::*;

fn write(path: &Path, bytes: &[u8], mode: u32) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn signed_record() -> [u8; RECORD_BYTES] {
    let pin = |bytes: &[u8]| SignedFile {
        bytes: u64::try_from(bytes.len()).unwrap().try_into().unwrap(),
        sha256: Sha256::digest(bytes).into(),
    };
    SignedLibraries {
        ort: pin(b"abc"),
        sherpa: pin(b"def"),
    }
    .encode()
}

fn check_launch_paths(root: &Path, shell: &str, image: &Path) {
    let checked = |path: &Path| Package::checked(path, |_| Some(()));
    let contents = image.parent().unwrap().parent().unwrap();
    let libraries = contents.join("Frameworks");
    let link = root.join("linked");
    symlink(root, &link).unwrap();
    let linked = link.join(image.strip_prefix(root).unwrap());
    assert_eq!(checked(&linked).unwrap().ort.path, libraries.join(ORT.name));
    let folded = root
        .join(shell.to_lowercase())
        .join("Contents")
        .join(BRAIN_HELPER);
    if folded.exists() {
        assert_eq!(
            checked(&folded).unwrap().sherpa.path,
            libraries.join(SHERPA.name)
        );
    }
    let renamed = root.join("Another copy.app");
    fs::rename(root.join(shell), &renamed).unwrap();
    checked(&renamed.join("Contents").join(BRAIN_HELPER)).unwrap();
    fs::rename(renamed, root.join(shell)).unwrap();
    let held = checked(image).unwrap();
    let elsewhere = contents.join("moved");
    fs::rename(&libraries, &elsewhere).unwrap();
    symlink(&elsewhere, &libraries).unwrap();
    assert_eq!(held.ort.load().err(), Some(NativeError::Reparse));
    assert_eq!(checked(image).err(), Some(NativeError::Reparse));
    fs::remove_file(&libraries).unwrap();
    fs::rename(elsewhere, &libraries).unwrap();
}

#[test]
fn only_the_ordered_pair_in_the_still_named_sealed_package_passes() {
    let scratch = crate::scratch::dir("speech-bundle");
    let root = scratch.canonicalize().unwrap();
    let shell = format!("{}.app", ProductIdentity::ACTIVE.display_name);
    let image = root.join(&shell).join("Contents").join(BRAIN_HELPER);
    let contents = image.parent().unwrap().parent().unwrap();
    let libraries = contents.join("Frameworks");
    let resources = contents.join("Resources");
    let dirs = [&libraries, &resources, image.parent().unwrap()];
    for dir in dirs {
        fs::create_dir_all(dir).unwrap();
    }
    write(&image, b"helper", 0o500);
    write(&image.with_file_name("other"), b"other", 0o500);
    let ort = libraries.join(ORT.name);
    let sherpa = libraries.join(SHERPA.name);
    let record = resources.join("speech-libraries.bin");
    let bytes = signed_record();
    let files = [
        (&record, bytes.as_slice(), 0o400),
        (&ort, b"abc", 0o500),
        (&sherpa, b"def", 0o500),
    ];
    for (path, data, mode) in files {
        write(path, data, mode);
    }
    let valid = |app: &Path| {
        assert_eq!(app, contents.parent().unwrap());
        Some(())
    };
    let checked = || Package::checked(&image, valid);
    for mode in [0o755, 0o775] {
        for path in dirs {
            for dir in path.ancestors().take_while(|dir| *dir != root) {
                fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
            }
        }
        checked().unwrap();
    }
    check_launch_paths(&root, &shell, &image);
    let system = crate::platform::library::tests::system_library();
    let mut first = checked().unwrap();
    first.ort.path = system.clone();
    assert_eq!(first.load().map(drop), Err(NativeError::Conflict));
    let mut second = checked().unwrap();
    second.sherpa.path = system;
    assert_eq!(second.load().map(drop), Err(NativeError::Conflict));
    assert_eq!(
        Package::checked(&image, |_| None).err(),
        Some(NativeError::Unsafe)
    );
    assert_eq!(
        Package::checked(&image.with_file_name("other"), valid).err(),
        Some(NativeError::Unsafe)
    );
    let alias = libraries.join("alias");
    fs::hard_link(&ort, &alias).unwrap();
    assert_eq!(
        Package::checked(&image, |_| panic!("opened a multiply linked file")).err(),
        Some(NativeError::Reparse)
    );
    fs::remove_file(alias).unwrap();
    let swap = || {
        fs::rename(&ort, libraries.join("swap")).unwrap();
        fs::rename(&sherpa, &ort).unwrap();
        fs::rename(libraries.join("swap"), &sherpa).unwrap();
    };
    swap();
    assert_eq!(checked().err(), Some(NativeError::Pin));
    swap();
    for (path, data, mode) in files {
        let mut wrong = data.to_vec();
        wrong[0] ^= 1;
        fs::remove_file(path).unwrap();
        write(path, &wrong, mode);
        assert_eq!(checked().err(), Some(NativeError::Pin));
        fs::remove_file(path).unwrap();
        write(path, data, mode);
        assert_eq!(
            Package::checked(&image, |app| {
                fs::remove_file(path).unwrap();
                write(path, data, mode);
                valid(app)
            })
            .err(),
            Some(NativeError::Reparse)
        );
        checked().unwrap();
    }
    fs::remove_file(&record).unwrap();
    write(&record, &[bytes.as_slice(), &[0]].concat(), 0o400);
    assert_eq!(checked().err(), Some(NativeError::Pin));
    fs::remove_file(&record).unwrap();
    write(&record, &bytes, 0o400);
    fs::remove_file(&sherpa).unwrap();
    symlink(&ort, &sherpa).unwrap();
    assert_eq!(
        Package::checked(&image, |_| panic!("followed a link")).err(),
        Some(NativeError::Reparse)
    );
}

#[test]
fn a_placeholder_or_another_volume_refuses_before_opening_the_file() {
    let scratch = crate::scratch::dir("speech-metadata");
    let path = scratch.canonicalize().unwrap().join("library");
    fs::write(&path, b"local").unwrap();
    let mut named = lstat(&path).unwrap();
    let volume = named.st_dev;
    fs::remove_file(&path).unwrap();
    let inspected = |metadata: &Stat| open_file(&path, volume, metadata).map(drop);
    assert_eq!(inspected(&named), Err(NativeError::Missing));
    named.st_flags |= SF_DATALESS;
    assert_eq!(inspected(&named), Err(NativeError::Unsafe));
    named.st_flags &= !SF_DATALESS;
    named.st_dev = volume.wrapping_add(1);
    assert_eq!(inspected(&named), Err(NativeError::Unsafe));
}

use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _, symlink};

use sha2::{Digest as _, Sha256};

use super::*;

#[test]
fn only_the_ordered_pair_in_the_still_named_sealed_package_passes() {
    let scratch = crate::scratch::dir("speech-bundle");
    let root = scratch.canonicalize().unwrap();
    let shell = format!("{}.app", ProductIdentity::DEV.display_name);
    let image = root
        .join("out")
        .join(shell)
        .join("Contents")
        .join(BRAIN_HELPER);
    let contents = image.parent().unwrap().parent().unwrap();
    let libraries = contents.join("Frameworks");
    let resources = contents.join("Resources");
    for dir in [&libraries, &resources, image.parent().unwrap()] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .unwrap();
    }
    let write = |path: &Path, bytes: &[u8], mode| {
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let ort = libraries.join(ORT.name);
    let sherpa = libraries.join(SHERPA.name);
    let record = resources.join("speech-libraries.bin");
    let pin = |bytes: &[u8]| SignedFile {
        bytes: u64::try_from(bytes.len()).unwrap().try_into().unwrap(),
        sha256: Sha256::digest(bytes).into(),
    };
    let pins = SignedLibraries {
        ort: pin(b"abc"),
        sherpa: pin(b"def"),
    };
    let bytes = pins.encode();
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
    assert_eq!(authenticate(&image, valid), Some(()));
    assert_eq!(authenticate(&image, |_| None), None);
    assert_eq!(authenticate(&image.with_file_name("other"), valid), None);
    let swap = || {
        fs::rename(&ort, libraries.join("swap")).unwrap();
        fs::rename(&sherpa, &ort).unwrap();
        fs::rename(libraries.join("swap"), &sherpa).unwrap();
    };
    swap();
    assert_eq!(authenticate(&image, valid), None);
    swap();
    for (path, data, mode) in files {
        let mut wrong = data.to_vec();
        wrong[0] ^= 1;
        fs::remove_file(path).unwrap();
        write(path, &wrong, mode);
        assert_eq!(authenticate(&image, valid), None);
        fs::remove_file(path).unwrap();
        write(path, data, mode);
        assert_eq!(
            authenticate(&image, |app| {
                fs::remove_file(path).unwrap();
                write(path, data, mode);
                valid(app)
            }),
            None
        );
        assert_eq!(authenticate(&image, valid), Some(()));
    }
    fs::remove_file(&record).unwrap();
    write(&record, &[bytes.as_slice(), &[0]].concat(), 0o400);
    assert_eq!(authenticate(&image, valid), None);
    fs::remove_file(&record).unwrap();
    write(&record, &bytes, 0o400);
    fs::remove_file(&sherpa).unwrap();
    symlink(&ort, &sherpa).unwrap();
    assert_eq!(authenticate(&image, |_| panic!("followed a link")), None);
}

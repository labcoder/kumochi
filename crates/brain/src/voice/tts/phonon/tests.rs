use super::*;
use crate::test_support::Scratch;

#[test]
fn a_file_that_misses_its_pin_is_corrupt_before_the_pool_starts_and_is_kept() {
    let scratch = Scratch::trusted("phonon-changed-file");
    std::fs::create_dir_all(scratch.dir()).unwrap();
    // The Mac admits only private model folders and files sealed read-only.
    #[cfg(unix)]
    let seal = |path: &Path, mode| {
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    };
    #[cfg(unix)]
    seal(scratch.dir(), 0o700);
    for name in [CONFIG, WEIGHTS, TOKENIZER, VOICE] {
        std::fs::write(scratch.dir().join(name), b"fixture").unwrap();
        #[cfg(unix)]
        seal(&scratch.dir().join(name), 0o400);
    }
    let before = POOL.get().copied();
    assert_eq!(Phonon::load(scratch.dir()).err(), Some(TtsError::Corrupt));
    assert_eq!(POOL.get().copied(), before);
    for name in [CONFIG, WEIGHTS, TOKENIZER, VOICE] {
        assert_eq!(std::fs::read(scratch.dir().join(name)).unwrap(), b"fixture");
    }
}

#[cfg(windows)]
#[test]
fn model_paths_refuse_redirected_phonon_models_before_starting_the_pool() {
    let scratch = Scratch::trusted("phonon-model-links");
    let actual = scratch.dir().join("actual");
    std::fs::create_dir_all(&actual).unwrap();
    let linked = scratch.dir().join("linked");
    std::fs::create_dir(&linked).unwrap();
    crate::platform::sherpa::tests::set_junction(&linked, &actual).unwrap();
    let before = POOL.get().copied();
    assert_eq!(Phonon::load(&linked).err(), Some(TtsError::ModelPath));
    for name in [CONFIG, WEIGHTS, TOKENIZER, VOICE] {
        std::fs::write(actual.join(name), b"fixture").unwrap();
    }
    let victim = scratch.dir().join("original");
    std::fs::write(&victim, b"fixture").unwrap();
    for name in [CONFIG, WEIGHTS, TOKENIZER, VOICE] {
        let file = actual.join(name);
        std::fs::remove_file(&file).unwrap();
        crate::platform::test_symlink_file(&victim, &file).expect("own model symlink");
        assert_eq!(Phonon::load(&actual).err(), Some(TtsError::ModelPath));
        assert_eq!(std::fs::read(&victim).unwrap(), b"fixture");
        std::fs::remove_file(file).unwrap();
        std::fs::write(actual.join(name), b"fixture").unwrap();
    }
    assert_eq!(POOL.get().copied(), before);
}

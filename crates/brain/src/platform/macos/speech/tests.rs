use std::fs::{self, File};
use std::os::fd::AsFd as _;

use super::*;
use crate::speech::{NativeError, Speech};
use crate::supervise::{Kind as _, read_request, write_message};

#[test]
fn a_case_variant_of_the_same_lock_keeps_the_support_spelling_for_models() {
    let scratch = crate::scratch::dir("speech-case");
    let folder = scratch.join("Support");
    let support = scratch.join("support");
    fs::create_dir(&folder).unwrap();
    let lock = File::create_new(folder.join(helpers_name(DATA_DIR))).unwrap();
    if support.try_exists().unwrap() {
        assert_eq!(
            models(&support, lock.as_fd()).unwrap(),
            support.join(DATA_DIR).join(MODELS_DIR)
        );
    } else {
        fs::create_dir(&support).unwrap();
        File::create_new(support.join(helpers_name(DATA_DIR))).unwrap();
        assert!(models(&support, lock.as_fd()).is_err());
    }
}

#[test]
fn only_the_edition_lock_at_the_support_root_names_the_models() {
    let support = crate::scratch::dir("speech-lock");
    let name = helpers_name(DATA_DIR);
    let lock = File::create_new(support.join(&name)).unwrap();
    assert_eq!(
        models(&support, lock.as_fd()).unwrap(),
        support.join(DATA_DIR).join(MODELS_DIR)
    );
    fs::create_dir(support.join("other")).unwrap();
    for other in [
        support.join(helpers_name("other")),
        support.join("other").join(&name),
        support.join(DATA_DIR),
        support.join("speech-fixture.lock"),
    ] {
        let other = File::create_new(other).unwrap();
        assert!(models(&support, other.as_fd()).is_err());
    }
    fs::hard_link(support.join(&name), support.join("alias")).unwrap();
    assert!(models(&support, lock.as_fd()).is_err());
}

fn frame(id: u64, request: &SpeechRequest) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_message(&mut bytes, id, request, Speech::MAX_REQUEST).unwrap();
    bytes
}

fn load(kind: SpeechUse, natives: &str, models: &str) -> SpeechRequest {
    let (natives, models) = (natives.into(), models.into());
    match kind {
        SpeechUse::Input => SpeechRequest::Load { natives, models },
        SpeechUse::Voice => SpeechRequest::LoadVoice { natives, models },
    }
}

#[test]
fn a_replaced_lock_refuses_the_first_load_before_opening_the_package() {
    let support = crate::scratch::dir("speech-replaced-lock");
    let path = support.join(helpers_name(DATA_DIR));
    let held = File::create_new(&path).unwrap();
    fs::rename(&path, support.join("moved")).unwrap();
    File::create_new(&path).unwrap();
    let mut bytes = frame(1, &SpeechRequest::Unload);
    bytes.extend(frame(2, &load(SpeechUse::Input, "", "")));
    bytes.extend(frame(3, &SpeechRequest::Unload));
    let output = Mutex::new(Vec::new());
    let result = requests(
        &mut bytes.as_slice(),
        &output,
        || models(&support, held.as_fd()),
        |_, _, _, _, _| panic!("a different lock reached the package"),
    );
    assert!(
        matches!(result, Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::PermissionDenied)
    );
    let replies = output.into_inner().unwrap();
    let mut replies = replies.as_slice();
    assert_eq!(
        read_request(&mut replies, Speech::MAX_REPLY).unwrap(),
        Some((1, SpeechReply::Unloaded))
    );
    assert_eq!(replies, b"");
}

#[test]
fn neither_paths_nor_faults_can_reach_the_loader() {
    for request in [
        load(SpeechUse::Input, "other", ""),
        load(SpeechUse::Input, "", "other"),
        load(SpeechUse::Voice, "other", ""),
        load(SpeechUse::Voice, "", "other"),
        #[cfg(debug_assertions)]
        SpeechRequest::Fault(crate::speech::SpeechFault::Crash),
    ] {
        let mut bytes = frame(1, &request);
        bytes.extend(frame(2, &load(SpeechUse::Input, "", "")));
        let output = Mutex::new(Vec::new());
        let result = requests(
            &mut bytes.as_slice(),
            &output,
            || panic!("an invalid stream reached the lock"),
            |_, _, _, _, _| panic!("an invalid stream reached the loader"),
        );
        assert!(matches!(result, Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::InvalidData));
        assert_eq!(output.into_inner().unwrap(), [0_u8; 0]);
    }
}

#[test]
fn a_failed_first_load_binds_the_leaf_even_after_unload_but_permits_a_retry() {
    use SpeechUse::{Input, Voice};

    let root = Path::new("/test/models");
    for (first, other, expected) in [
        (Input, Voice, VoicePart::SpeechInput),
        (Voice, Input, VoicePart::SpokenRepliesMultilingual),
    ] {
        for unload in [false, true] {
            let mut bytes = frame(1, &SpeechRequest::Unload);
            bytes.extend(frame(2, &load(first, "", "")));
            if unload {
                bytes.extend(frame(3, &SpeechRequest::Unload));
            }
            bytes.extend(frame(4, &load(first, "", "")));
            bytes.extend(frame(5, &load(other, "", "")));
            bytes.extend(frame(6, &load(first, "", "")));
            let mut attempts = Vec::new();
            let output = Mutex::new(Vec::new());
            let failure = SpeechReply::Failed(NativeError::Missing);
            let result = requests(
                &mut bytes.as_slice(),
                &output,
                || Ok(root.to_owned()),
                |input, out, id, purpose, path| {
                    assert_eq!(path, root.join(expected.dir()));
                    attempts.push((id, purpose));
                    worker::send(out, id, &failure)?;
                    worker::read(input)
                },
            );
            assert!(
                matches!(result, Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::InvalidData)
            );
            assert_eq!(attempts, [(2, first), (4, first)]);
            let replies = output.into_inner().unwrap();
            let mut replies = replies.as_slice();
            let mut next = || read_request(&mut replies, Speech::MAX_REPLY).unwrap();
            assert_eq!(next(), Some((1, SpeechReply::Unloaded)));
            assert_eq!(next(), Some((2, SpeechReply::Failed(NativeError::Missing))));
            if unload {
                assert_eq!(next(), Some((3, SpeechReply::Unloaded)));
            }
            assert_eq!(next(), Some((4, failure)));
            assert_eq!(next(), None);
        }
    }
}

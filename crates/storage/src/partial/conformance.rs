//! The model-partial contract both adapters meet, run by each platform's tests with its own model
//! folder: one owner at a time, opening never truncates, resume keeps the owner, discard deletes
//! the held partial and publish never replaces an arrival.

use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

use crate::{
    PartialFile, Untrusted, create_model_dir, create_model_write, discard_model_partial,
    open_model_write, publish_model, resume_model_write,
};

fn absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// Writing, length, seeking, reading and truncation all go through the one owner.
pub(crate) fn operations_go_through_the_owner(mut file: PartialFile) {
    file.write_all(b"partial bytes")
        .expect("write through the owner");
    assert_eq!(file.len().expect("the length"), 13, "the bytes written");
    file.seek(SeekFrom::Start(0)).expect("seek to the start");
    let mut read = Vec::new();
    file.read_to_end(&mut read).expect("read through the owner");
    assert_eq!(read, b"partial bytes", "the same bytes read back");
    file.set_len(7).expect("truncate");
    assert_eq!(file.len().expect("the length"), 7, "the truncated length");
    file.sync_all().expect("flush");
}

/// Create is exclusive and its loser deletes nothing; open is refused while an owner holds the
/// partial, and once the owner drops it opens with the bytes unchanged. Discard deletes the held
/// partial, after which nothing opens.
pub(crate) fn one_owner_at_a_time(part: &Path) {
    let held = create_model_dir(part).expect("the model folder");
    let parent = held.last().expect("the part folder");
    let path = part.join("model.bin.part");
    let mut owner = create_model_write(&path).expect("an exclusive partial");
    owner.write_all(b"bytes").expect("partial bytes");
    owner.sync_all().expect("partial flush");
    assert_eq!(
        create_model_write(&path).err(),
        Some(Untrusted::Io),
        "a second creator"
    );
    assert_eq!(
        open_model_write(&path).err(),
        Some(Untrusted::Io),
        "a second owner"
    );
    drop(owner);
    let reopened = open_model_write(&path).expect("the partial is free once its owner drops");
    assert_eq!(
        reopened.len().expect("the length"),
        5,
        "opening never truncates"
    );
    assert_eq!(discard_model_partial(reopened, parent, &path), Ok(()));
    assert!(absent(&path), "the held partial is gone");
    assert_eq!(
        open_model_write(&path).err(),
        Some(Untrusted::Missing),
        "nothing is left to open"
    );
}

/// Resume returns the same owner, writable, with the bytes it had; it stays the only owner.
pub(crate) fn resume_keeps_the_one_owner(part: &Path) {
    let held = create_model_dir(part).expect("the model folder");
    let parent = held.last().expect("the part folder");
    let path = part.join("model.bin.part");
    let mut first = create_model_write(&path).expect("an exclusive partial");
    first.write_all(b"bytes").expect("partial bytes");
    first.sync_all().expect("partial flush");
    drop(first);
    let opened = open_model_write(&path).expect("the stopped partial");
    let mut resumed = resume_model_write(opened, &path).expect("resumed");
    resumed.seek(SeekFrom::End(0)).expect("seek to the end");
    resumed.write_all(b"+").expect("writable once resumed");
    assert_eq!(
        resumed.len().expect("the length"),
        6,
        "the earlier bytes and one more"
    );
    assert_eq!(
        open_model_write(&path).err(),
        Some(Untrusted::Io),
        "the resumed owner still holds the lock"
    );
    assert_eq!(discard_model_partial(resumed, parent, &path), Ok(()));
}

/// A publish refused by an arrival at the final name leaves the arrival's bytes.
pub(crate) fn publish_keeps_an_arrival(part: &Path) {
    let held = create_model_dir(part).expect("the model folder");
    let parent = held.last().expect("the part folder");
    let path = part.join("model.bin.part");
    let target = part.join("model.bin");
    let mut file = create_model_write(&path).expect("an exclusive partial");
    file.write_all(b"verified").expect("partial bytes");
    file.sync_all().expect("partial flush");
    fs::write(&target, b"arrival").expect("an arrival");
    assert_eq!(publish_model(file, parent, &target), Err(Untrusted::Io));
    assert_eq!(fs::read(&target).expect("the arrival"), b"arrival");
}

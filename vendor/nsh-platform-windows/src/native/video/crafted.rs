// Added for Kumochi: playing one open file (docs/development/shell-nsh.md).
//! MP4s that point elsewhere, for this backend's tests and the Mac's.
use std::{
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

/// A second of ffmpeg's test pattern, 64 by 64, H.264, its `moov` after its `mdat`.
pub(super) const CLIP: &[u8] = include_bytes!("clip.mp4");

/// A server on this machine that counts who connects and answers nobody.
pub(super) fn server() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/clip.mp4", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    std::thread::spawn(move || {
        for _ in listener.incoming() {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    (address, calls)
}

pub(super) fn boxed(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let len = u32::try_from(body.len() + 8).unwrap();
    [&len.to_be_bytes()[..], kind, &body].concat()
}

/// Where the last box of `kind` starts: `ftyp` names `avc1` too, and `moov` comes last.
pub(super) fn find(clip: &[u8], kind: &[u8; 4]) -> usize {
    let at = clip.windows(4).rposition(|name| name == kind);
    at.expect("the box") - 4
}

pub(super) fn size(clip: &[u8], at: usize) -> usize {
    u32::from_be_bytes(clip[at..at + 4].try_into().unwrap()) as usize
}

/// `clip` with its box `kind` replaced by `new`, and the boxes around it, `parents`, resized.
pub(super) fn replace(
    mut clip: Vec<u8>,
    parents: &[&[u8; 4]],
    kind: &[u8; 4],
    new: &[u8],
) -> Vec<u8> {
    let at = find(&clip, kind);
    let old = size(&clip, at);
    for parent in parents {
        let start = find(&clip, parent);
        let len = u32::try_from(size(&clip, start) + new.len() - old).unwrap();
        clip[start..start + 4].copy_from_slice(&len.to_be_bytes());
    }
    clip.splice(at..at + old, new.iter().copied());
    clip
}

/// The clip with no picture data of its own, saying it is at `location`, at the same offsets.
pub(super) fn elsewhere(location: &str) -> Vec<u8> {
    let mut clip = CLIP.to_vec();
    let data = find(&clip, b"mdat");
    let end = data + size(&clip, data);
    clip[data + 8..end].fill(0);
    located(clip, 0, location)
}

/// `clip` with `location` as where its pictures are, or, with the flag 1, in this file after all.
pub(super) fn located(clip: Vec<u8>, flag: u8, location: &str) -> Vec<u8> {
    let entry = boxed(b"url ", &[&[0, 0, 0, flag], location.as_bytes(), &[0]]);
    let table = boxed(b"dref", &[&[0, 0, 0, 0, 0, 0, 0, 1], &entry]);
    let parents = [b"moov", b"trak", b"mdia", b"minf", b"dinf"];
    replace(clip, &parents, b"dref", &table)
}

/// A QuickTime reference movie: the address of another movie, and no tracks unless `tracks_too`.
pub(super) fn reference_movie(location: &str, tracks_too: bool) -> Vec<u8> {
    let len = u32::try_from(location.len() + 1).unwrap().to_be_bytes();
    let reference = boxed(
        b"rdrf",
        &[&[0; 4], b"url ", &len, location.as_bytes(), &[0]],
    );
    let references = boxed(b"rmra", &[&boxed(b"rmda", &[&reference])]);
    let at = find(CLIP, b"moov");
    let tracks = &CLIP[at + 8..at + size(CLIP, at)];
    let movie = boxed(
        b"moov",
        &[if tracks_too { tracks } else { &[] }, &references],
    );
    replace(CLIP.to_vec(), &[], b"moov", &movie)
}

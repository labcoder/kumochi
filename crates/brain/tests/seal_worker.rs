//! `kumochid --seal-worker` as the shell starts it: in its container profile and a job that caps
//! its memory, through the shell's client. It seals, a picked file too, refuses, is ended at its
//! deadline, fails when it commits past its cap, and serves nothing outside its container.
#![cfg(windows)]

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _};
use kumochi_attach_seal::worker::{read_reply, write_request};
use kumochi_brain::platform::{Container, Job};
use kumochi_protocol::constants::{SEAL_CONTAINER, SEAL_WORKER_ARG};
use kumochi_shell_core::attach::{Fit, Refusal, SealError, seal_file, seal_in_worker};

const WORKER: &str = env!("CARGO_BIN_EXE_kumochid");

/// An opaque grey RGB PNG of `width` by `height`.
fn png(width: u32, height: u32) -> Vec<u8> {
    let len = usize::try_from(width * height * 3).expect("a test image fits memory");
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(&vec![90; len], width, height, ExtendedColorType::Rgb8)
        .expect("the image encodes");
    out
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

#[test]
fn the_worker_seals_an_image_to_each_fit() {
    let image = png(3000, 1500);
    for (fit, size) in [(Fit::Default, [1568, 784]), (Fit::ClaudeCode, [1280, 640])] {
        let sealed = seal_in_worker(Path::new(WORKER), fit, &image, soon()).expect("it seals");
        assert_eq!(sealed.size(), size, "{fit:?}");
        let jpeg = sealed.jpeg();
        assert_eq!(
            (&jpeg[..3], &jpeg[jpeg.len() - 2..]),
            (&[0xFF, 0xD8, 0xFF][..], &[0xFF, 0xD9][..])
        );
    }
}

#[test]
fn a_picked_file_is_read_and_sealed() {
    let path = std::env::temp_dir().join(format!("seal-file-{}.png", std::process::id()));
    std::fs::write(&path, png(3000, 1500)).expect("written");
    let sealed = seal_file(Path::new(WORKER), &path, Fit::Default, soon());
    std::fs::remove_file(&path).expect("removed");
    assert_eq!(sealed.expect("it seals").size(), [1568, 784]);
}

#[test]
fn the_worker_refuses_what_isnt_an_image() {
    let sealed = seal_in_worker(Path::new(WORKER), Fit::Default, b"not an image", soon());
    assert_eq!(
        sealed.map(drop),
        Err(SealError::Refused(Refusal::UnsupportedFormat))
    );
}

#[test]
fn a_worker_past_its_deadline_is_ended() {
    let started = Instant::now();
    let sealed = seal_in_worker(Path::new(WORKER), Fit::Default, &png(64, 64), started);
    assert_eq!(sealed.map(drop), Err(SealError::TimedOut));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_worker_that_commits_past_its_cap_seals_nothing() {
    let container = Container::open(SEAL_CONTAINER).expect("the profile opens");
    container
        .grant_file(Path::new(WORKER))
        .expect("the worker is granted");
    let image = png(3900, 3900);
    let seal_in = |job: Job| {
        let (process, pipes) =
            Job::spawn_contained(Path::new(WORKER), SEAL_WORKER_ARG, &[&job], &container)
                .expect("the worker starts");
        let mut stdin = pipes.stdin;
        write_request(&mut stdin, Fit::Default, &image).expect("the request is sent");
        drop(stdin);
        let mut stdout = pipes.stdout;
        let reply = read_reply(&mut stdout).map(|reply| reply.map(|sealed| sealed.size()));
        assert!(
            process.exits_within(Duration::from_secs(10)).expect("wait"),
            "the worker exited"
        );
        reply
    };
    // The decoded image alone is 43.5 MiB; its 15.2 million pixels are inside the area limit.
    let capped = seal_in(Job::capped(1, 32 * 1024 * 1024).expect("a capped job"));
    assert!(!matches!(capped, Ok(Ok(_))), "{capped:?}");
    let uncapped = seal_in(Job::limited(1).expect("a job"));
    assert_eq!(uncapped.expect("a whole reply"), Ok([1568, 1568]));
}

#[test]
fn the_worker_serves_nothing_outside_its_container() {
    let spawning = kumochi_brain::platform::spawn_lock();
    #[expect(clippy::disallowed_methods, reason = "the spawn lock is held")]
    let mut worker = Command::new(WORKER)
        .arg(SEAL_WORKER_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the worker starts");
    drop(spawning);
    let mut stdin = worker.stdin.take().expect("piped");
    write_request(&mut stdin, Fit::Default, &png(8, 8)).expect("the request fits the pipe");
    drop(stdin);
    let output = worker.wait_with_output().expect("the worker ends");
    assert_eq!((output.status.code(), output.stdout.len()), (Some(1), 0));
}

//! `kumochid --seal-worker` as the shell starts it: in its container profile and a job that caps
//! its memory, through the shell's client. It seals, a picked file too, refuses, is ended at its
//! deadline or a cancel, fails when it commits past its cap, and serves nothing outside its
//! container. Each test runs it in a profile of its own, never the product's.
#![cfg(windows)]

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _};
use kumochi_attach_seal::worker::{read_reply, write_request};
use kumochi_brain::platform::{Container, Job};
use kumochi_protocol::constants::SEAL_WORKER_ARG;
use kumochi_shell_core::attach::{
    Attachment, Fit, Refusal, SealCancel, SealError, SealWorker, seal_file, seal_in_worker,
    seal_unsent,
};

const WORKER: &str = env!("CARGO_BIN_EXE_kumochid");
/// `HRESULT_FROM_WIN32(ERROR_SHARING_VIOLATION)`: an ended worker's file is still open.
const SHARED_HRESULT: i32 = 0x8007_0020_u32.cast_signed();

/// A container profile of this test's own, deleted when it drops.
struct Profile(String);

impl Profile {
    fn new(test: &str) -> Self {
        Self(format!("KumochiTest.{}.seal.{test}", std::process::id()))
    }

    /// The worker, in this profile.
    fn worker(&self) -> SealWorker<'_> {
        SealWorker::in_profile(Path::new(WORKER), &self.0)
    }

    /// Seals `input` to `fit` in this profile, by `deadline`.
    fn seal(&self, fit: Fit, input: &[u8], deadline: Instant) -> Result<Attachment, SealError> {
        seal_in_worker(self.worker(), fit, input, deadline, &SealCancel::new())
    }
}

impl Drop for Profile {
    /// Gives an ended worker's last handles in the profile's folder up to 5 s to close.
    fn drop(&mut self) {
        let until = Instant::now() + Duration::from_secs(5);
        let deleted = loop {
            match Container::delete(&self.0) {
                Err(error)
                    if (error.raw_os_error() == Some(SHARED_HRESULT)
                        || error.kind() == std::io::ErrorKind::Other)
                        && Instant::now() < until =>
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                deleted => break deleted,
            }
        };
        assert!(
            deleted.is_ok() || std::thread::panicking(),
            "profile {} wasn't deleted",
            self.0
        );
    }
}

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
    let profile = Profile::new("fits");
    let image = png(3000, 1500);
    for (fit, size) in [(Fit::Default, [1568, 784]), (Fit::ClaudeCode, [1280, 640])] {
        let sealed = profile.seal(fit, &image, soon()).expect("it seals");
        assert_eq!(sealed.size(), size, "{fit:?}");
        let jpeg = sealed.jpeg();
        assert_eq!(
            (&jpeg[..3], &jpeg[jpeg.len() - 2..]),
            (&[0xFF, 0xD8, 0xFF][..], &[0xFF, 0xD9][..])
        );
    }
}

/// The shell can itself run in a job, such as a terminal's, and the worker still starts there.
#[test]
fn the_worker_seals_inside_another_job() {
    let outer = Job::new().expect("the outer job");
    let exe = std::env::current_exe().expect("test executable");
    let arg = "--exact the_worker_seals_an_image_to_each_fit";
    let (_test, mut pipes) = Job::spawn_piped(&exe, arg, &[&outer]).expect("the test starts");
    let mut said = String::new();
    pipes.stdout.read_to_string(&mut said).expect("its output");
    assert!(said.contains("1 passed"), "{said}");
}

#[test]
fn a_picked_file_is_read_and_sealed() {
    let path = std::env::temp_dir().join(format!("seal-file-{}.png", std::process::id()));
    std::fs::write(&path, png(3000, 1500)).expect("written");
    let profile = Profile::new("file");
    let sealed = seal_file(
        profile.worker(),
        &path,
        Fit::Default,
        soon(),
        &SealCancel::new(),
    );
    std::fs::remove_file(&path).expect("removed");
    assert_eq!(sealed.expect("it seals").size(), [1568, 784]);
}

#[test]
fn the_worker_refuses_what_isnt_an_image() {
    let profile = Profile::new("refuses");
    let sealed = profile.seal(Fit::Default, b"not an image", soon());
    assert_eq!(
        sealed.map(drop),
        Err(SealError::Refused(Refusal::UnsupportedFormat))
    );
}

/// Runs `seal_unsent` on its own thread for `worker` in the profile `name`, failing if it hasn't
/// returned in 30 s.
fn unsent_within_30_s(
    name: &str,
    deadline: Instant,
    cancel: SealCancel,
) -> (Result<(), SealError>, bool) {
    let name = name.to_owned();
    let (sent, got) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let worker = SealWorker::in_profile(Path::new(WORKER), &name);
        let (sealed, running) = seal_unsent(worker, deadline, &cancel);
        sent.send((sealed.map(drop), running))
            .expect("the test waits");
    });
    got.recv_timeout(Duration::from_secs(30))
        .expect("the worker was ended")
}

/// A real worker sent nothing waits on its first read forever, so only its end at the deadline or
/// at a cancel can return the call, at any machine speed, and it was still running when it was
/// ended. Mutation: the end does nothing.
#[test]
fn a_worker_is_ended_at_its_deadline_or_a_cancel() {
    let profile = Profile::new("ended");
    let deadline = Instant::now() + Duration::from_millis(200);
    let late = unsent_within_30_s(&profile.0, deadline, SealCancel::new());
    assert_eq!(late, (Err(SealError::TimedOut), true));
    let cancel = SealCancel::new();
    cancel.cancel();
    let cancelled = unsent_within_30_s(&profile.0, soon(), cancel);
    assert_eq!(cancelled, (Err(SealError::Cancelled), true));
}

#[test]
fn a_worker_that_commits_past_its_cap_seals_nothing() {
    let profile = Profile::new("cap");
    // One refused seal through the client grants the worker to the profile under its lock, which
    // a direct grant here could race with the other tests' grants.
    assert_eq!(
        profile
            .seal(Fit::Default, b"not an image", soon())
            .map(drop),
        Err(SealError::Refused(Refusal::UnsupportedFormat))
    );
    let container = Container::open(&profile.0).expect("the profile opens");
    let image = png(3900, 3900);
    let seal_in = |job: Job| {
        let (process, pipes) =
            Job::spawn_contained(Path::new(WORKER), SEAL_WORKER_ARG, &[&job], &container)
                .expect("the worker starts");
        let mut stdin = pipes.stdin;
        write_request(&mut stdin, Fit::Default, &image).expect("the request is sent");
        drop(stdin);
        let mut stdout = pipes.stdout;
        let reply =
            read_reply(&mut stdout, Fit::Default).map(|reply| reply.map(|sealed| sealed.size()));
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

/// A smooth 16-bit RGBA PNG of `width` by `height`: the decoder's widest pixels, compressed
/// well under the input cap.
fn wide_png(width: u32, height: u32) -> Vec<u8> {
    let pixels = image::ImageBuffer::<image::Rgba<u16>, _>::from_fn(width, height, |x, y| {
        let level = u16::try_from(x / 16 + y / 16).expect("below 65536");
        image::Rgba([level, level / 2, 9_000, u16::MAX])
    });
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(
            &sample_bytes(pixels.as_raw()),
            width,
            height,
            ExtendedColorType::Rgba16,
        )
        .expect("the image encodes");
    out
}

/// `words` as native-endian bytes, as the PNG encoder takes 16-bit samples.
fn sample_bytes(words: &[u16]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_ne_bytes()).collect()
}

/// An RGBA PNG of `width` by `height` of noise, which doesn't compress: the most input bytes.
fn noise_png(width: u32, height: u32) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let len = usize::try_from(width * height * 4).expect("a test image fits memory");
    let noise: Vec<u8> = (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect();
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(&noise, width, height, ExtendedColorType::Rgba8)
        .expect("the image encodes");
    out
}

/// A smooth RGB or RGBA image of `width` by `height`, as `channels` bytes a pixel.
fn smooth(width: u32, height: u32, channels: u32) -> Vec<u8> {
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let level = u8::try_from((x / 16 + y / 16) % 256).expect("below 256");
            pixels.extend_from_slice(
                &[level, level / 2, 90, 255][..usize::try_from(channels).expect("at most 4")],
            );
        }
    }
    pixels
}

/// A baseline JPEG of `width` by `height`: what our encoder writes, never progressive.
fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
        .write_image(
            &smooth(width, height, 3),
            width,
            height,
            ExtendedColorType::Rgb8,
        )
        .expect("the image encodes");
    out
}

/// A GIF of `width` by `height` in at most 256 colors, so its palette is exact.
fn gif(width: u32, height: u32) -> Vec<u8> {
    let pixels = image::RgbaImage::from_raw(width, height, smooth(width, height, 4))
        .expect("the pixels fill the image");
    let mut out = Vec::new();
    image::codecs::gif::GifEncoder::new(&mut out)
        .encode_frame(image::Frame::new(pixels))
        .expect("the image encodes");
    out
}

/// A lossless RGBA WebP of `width` by `height`: the only WebP our encoder writes.
fn webp(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .write_image(
            &smooth(width, height, 4),
            width,
            height,
            ExtendedColorType::Rgba8,
        )
        .expect("the image encodes");
    out
}

/// Makes one test image.
type Make = fn() -> Vec<u8>;

/// Measures the worker's peak commit, in a job capped at the shell's 512 MiB, for valid images of
/// every format the seal admits at its largest: 16 million pixels, the 8192-pixel side, and
/// nearly the 25 MiB of input. It prints each peak; set the cap from these on the reference
/// machine. Not covered, since none of our encoders writes them: progressive JPEG and lossy
/// WebP. A crafted lossless WebP can allocate past any cap, which is the cap's job to stop.
#[test]
#[ignore = "a measurement for the reference machine: cargo test --release --config profile.release.debug-assertions=true -p kumochi-brain --test seal_worker -- --ignored --nocapture --test-threads=1 the_largest_admitted_images"]
fn the_largest_admitted_images_peak_under_the_worker_cap() {
    let profile = Profile::new("peak");
    assert_eq!(
        profile
            .seal(Fit::Default, b"not an image", soon())
            .map(drop),
        Err(SealError::Refused(Refusal::UnsupportedFormat))
    );
    let container = Container::open(&profile.0).expect("the profile opens");
    let cases: [(&str, Make); 7] = [
        ("16-bit RGBA PNG, 4000x4000", || wide_png(4000, 4000)),
        ("16-bit RGBA PNG, 8192x1953", || wide_png(8192, 1953)),
        ("RGBA PNG of noise, 2500x2500", || noise_png(2500, 2500)),
        ("baseline JPEG, 4000x4000", || jpeg(4000, 4000)),
        ("baseline JPEG, 8192x1953", || jpeg(8192, 1953)),
        ("GIF, 4000x4000", || gif(4000, 4000)),
        ("lossless RGBA WebP, 4000x4000", || webp(4000, 4000)),
    ];
    for (what, make) in cases {
        let image = make();
        assert!(image.len() <= kumochi_attach_seal::INPUT_CAP, "{what}");
        let job = Job::capped(1, 512 * 1024 * 1024).expect("a capped job");
        let (process, pipes) =
            Job::spawn_contained(Path::new(WORKER), SEAL_WORKER_ARG, &[&job], &container)
                .expect("the worker starts");
        let mut stdin = pipes.stdin;
        write_request(&mut stdin, Fit::Default, &image).expect("the request is sent");
        drop(stdin);
        let mut stdout = pipes.stdout;
        let reply =
            read_reply(&mut stdout, Fit::Default).map(|reply| reply.map(|sealed| sealed.size()));
        assert!(
            process.exits_within(Duration::from_secs(60)).expect("wait"),
            "the worker exited"
        );
        let peak = job.peak_memory().expect("the job's peak") / 1024;
        println!(
            "{what}: {} bytes in, peak {peak} KiB, {reply:?}",
            image.len()
        );
        assert!(peak > 0, "{what}");
        assert!(
            matches!(reply, Ok(Ok(size)) if size.into_iter().max() == Some(1568)),
            "{what}: {reply:?}"
        );
    }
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
    // It may exit before it reads anything, which breaks this write.
    write_request(&mut stdin, Fit::Default, &png(8, 8)).ok();
    drop(stdin);
    let output = worker.wait_with_output().expect("the worker ends");
    assert_eq!((output.status.code(), output.stdout.len()), (Some(1), 0));
}

//! `kumochid --svg-worker` as the shell starts it: in its container profile and its capped job,
//! through the shell's client. It draws, sets text in the listed fonts and no other, refuses what
//! it can't draw whole, is ended at its deadline, and serves nothing outside its container. Each
//! test runs it in a profile and slot of its own, never the product's.
#![cfg(windows)]

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kumochi_brain::platform::{Container, Job};
use kumochi_protocol::constants::SVG_WORKER_ARG;
use kumochi_shell_core::svg_check::check;
use kumochi_shell_core::svg_draw::{
    Cancel, DrawError, Fit, Picture, Refusal, Slot, SvgWorker, TIME, draw_in_worker, draw_unsent,
};
use kumochi_svg_draw::exchange::write_request;
use kumochi_svg_draw::{Fonts, draw};

const WORKER: &str = env!("CARGO_BIN_EXE_kumochid");
/// `HRESULT_FROM_WIN32(ERROR_SHARING_VIOLATION)`: an ended worker's file is still open.
const SHARED_HRESULT: i32 = 0x8007_0020_u32.cast_signed();
/// Longer than a slow test machine needs, where the time isn't what a test is about.
const LONG: Duration = Duration::from_secs(30);

/// A container profile and slot of this test's own; the profile is deleted when it drops.
struct Profile(String, &'static Slot);

impl Profile {
    fn new(test: &str) -> Self {
        let slot = Box::leak(Box::new(Slot::new()));
        Self(
            format!("KumochiTest.{}.svg.{test}", std::process::id()),
            slot,
        )
    }

    fn draw(&self, svg: &str, time: Duration) -> Result<Picture, DrawError> {
        let worker = SvgWorker::in_profile(Path::new(WORKER), &self.0, self.1, time);
        let svg = check(svg).expect("the check passes it");
        draw_in_worker(worker, svg, fit(), &Cancel::new())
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

fn fit() -> Fit {
    Fit::new([1440, 1080], 1.0).expect("a box")
}

fn svg(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="60">{body}</svg>"#)
}

fn line(family: &str, text: &str) -> String {
    svg(&format!(
        r#"<text x="4" y="40" font-size="24" font-family="{family}">{text}</text>"#
    ))
}

/// Draws `svg` in this process with only the Windows font `file`, whose family is `family`.
fn drawn_with(file: &str, family: &str, svg: &str) -> Result<Picture, Refusal> {
    let root = std::env::var_os("SystemRoot").expect("Windows has a folder");
    let path = PathBuf::from(root).join("Fonts").join(file);
    let bytes = std::fs::read(path).expect("Windows has the font");
    let fonts = Fonts::new([bytes], family, family).expect("the file holds its family");
    draw(svg, fit(), &fonts)
}

/// Whether two pictures are the same, without printing their pixels.
fn same(left: &Picture, right: &Picture) -> bool {
    left == right
}

#[test]
fn the_contained_worker_draws_a_line_of_segoe_ui() {
    let profile = Profile::new("segoe");
    let line = line("Segoe UI", "Start the worker");
    let picture = profile.draw(&line, LONG).expect("it draws");
    assert_eq!(picture.size(), [400, 60]);
    let expected = drawn_with("segoeui.ttf", "Segoe UI", &line).expect("it draws here");
    assert!(same(&picture, &expected), "not set in Segoe UI");
}

/// The shell can itself run in a job, such as a terminal's, and the worker still starts there.
#[test]
fn the_worker_draws_inside_another_job() {
    let outer = Job::new().expect("the outer job");
    let exe = std::env::current_exe().expect("test executable");
    let arg = "--exact the_contained_worker_draws_a_line_of_segoe_ui";
    let (_test, mut pipes) = Job::spawn_piped(&exe, arg, &[&outer]).expect("the test starts");
    let mut said = String::new();
    pipes.stdout.read_to_string(&mut said).expect("its output");
    assert!(said.contains("1 passed"), "{said}");
}

/// MS Gothic is part of Windows, readable from the container and has the character, so only the
/// list keeps it out.
#[test]
fn a_font_file_outside_the_list_is_never_used() {
    let profile = Profile::new("fonts");
    let gothic = |svg: &str| drawn_with("msgothic.ttc", "MS Gothic", svg);
    let latin = line("MS Gothic", "Start the worker");
    let listed = profile.draw(&latin, LONG).expect("it draws");
    let segoe = drawn_with("segoeui.ttf", "Segoe UI", &latin).expect("it draws here");
    assert!(same(&listed, &segoe), "not the listed face");
    assert!(!same(&listed, &gothic(&latin).expect("it draws here")));
    let kana = line("MS Gothic", "かな");
    assert_eq!(gothic(&kana).map(|picture| picture.size()), Ok([400, 60]));
    assert_eq!(
        profile.draw(&kana, LONG).map(drop),
        Err(DrawError::Refused(Refusal::Incomplete))
    );
}

/// A real worker sent nothing waits on its first read forever, so only its end at the product's
/// deadline can return the call, at any machine speed, and then its slot takes the next drawing.
/// Mutation: the end does nothing.
#[test]
fn a_stalled_worker_is_ended_at_the_deadline_and_the_next_one_draws() {
    let profile = Profile::new("stalled");
    let (name, slot) = (profile.0.clone(), profile.1);
    let (sent, got) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let worker = SvgWorker::in_profile(Path::new(WORKER), &name, slot, TIME);
        let started = Instant::now();
        let stalled = draw_unsent(worker, fit()).map(drop);
        sent.send((stalled, started.elapsed()))
            .expect("the test waits");
    });
    let (stalled, took) = got.recv_timeout(LONG).expect("the worker was ended");
    assert_eq!(stalled, Err(DrawError::TimedOut));
    assert!(took >= TIME, "{took:?}");
    let next = Instant::now() + Duration::from_secs(10);
    let small = svg(r#"<rect width="9" height="9"/>"#);
    let drawn = loop {
        match profile.draw(&small, LONG) {
            Err(DrawError::Busy) if Instant::now() < next => {
                std::thread::sleep(Duration::from_millis(20));
            }
            drawn => break drawn,
        }
    };
    assert_eq!(drawn.map(|picture| picture.size()), Ok([400, 60]));
}

#[test]
fn the_worker_serves_nothing_outside_its_container() {
    let spawning = kumochi_brain::platform::spawn_lock();
    #[expect(clippy::disallowed_methods, reason = "the spawn lock is held")]
    let mut worker = Command::new(WORKER)
        .arg(SVG_WORKER_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the worker starts");
    drop(spawning);
    let mut stdin = worker.stdin.take().expect("piped");
    // It may exit before it reads anything, which breaks this write.
    write_request(&mut stdin, &svg("<rect/>"), fit()).ok();
    drop(stdin);
    let output = worker.wait_with_output().expect("the worker ends");
    assert_eq!((output.status.code(), output.stdout.len()), (Some(1), 0));
}

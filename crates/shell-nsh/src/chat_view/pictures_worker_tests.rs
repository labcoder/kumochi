//! Chat's pictures through the real drawing worker, `kumochid --svg-worker`, started as the product
//! starts it. Both tests need the brain built, so they are ignored:
//! `cargo build -p kumochi-brain --bin kumochid`, then
//! `cargo test -p kumochi-shell-nsh -- --ignored the_real_worker`.

use std::io::Read as _;

use kumochi_process::{Container, Job};
use kumochi_protocol::constants::{BRAIN_EXE, SVG_CONTAINER, SVG_WORKER_ARG};

use super::*;

const CHILD: &str = "platform::chat_view::pictures::tests::worker::shows_code_without_a_worker";
/// Marks a run of [`CHILD`] that another test started.
const MARK: &str = "without-a-worker";
/// Windows' `ERROR_NOT_SUPPORTED`.
const NOT_SUPPORTED: i32 = 50;
const TITLED: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 40 20\">\
    <title>How it travels</title><rect width=\"40\" height=\"20\"/></svg>";

/// The brain, which cargo puts in a folder somewhere above its tests'.
fn brain() -> PathBuf {
    let exe = std::env::current_exe().expect("test executable");
    let mut above = exe.ancestors().map(|folder| folder.join(BRAIN_EXE));
    above
        .find(|brain| brain.exists())
        .expect("build kumochid first")
}

/// An answer with an SVG and a chart, once chat has a picture or a refusal for each, and how long
/// that took.
fn answered() -> (Mounted, Duration) {
    let answer = format!("{}\n\n{}", fenced(TITLED), charted(CHART));
    let mut m = Mounted::drawing(&[&answer], |_| Some(drawing(brain())));
    let started = Instant::now();
    loop {
        m.look();
        let settled = |store: &mut Store| store.kept.len() + store.refused.len();
        if m.ask(move |conversation| conversation.pictures.0.with(settled)) == 2 {
            return (m, started.elapsed());
        }
        assert!(started.elapsed() < Duration::from_secs(30), "both settle");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "needs kumochid built; see the top of this file"]
fn the_real_worker_turns_an_svg_and_a_chart_into_pictures() {
    let (m, took) = answered();
    println!("settled in {took:?}: {:?}", m.images.values());
    assert_eq!(m.images.len(), 2);
    let named = |name| {
        let image = m.named(AccessibilityRole::Image, name);
        m.images[&image.unwrap_or_else(|| panic!("no picture named {name}"))]
    };
    assert_eq!(named("How it travels"), [40, 20]);
    let [width, height] = named("Diagram");
    assert!(width > height, "a chart of two boxes in a row");
    assert!(!m.says("<rect") && !m.says("flowchart"));
}

/// Windows' answer to the worker's start in `job`, in the profile chat's worker runs in.
fn start_in(job: std::io::Result<Job>) -> Result<(), Option<i32>> {
    let container = Container::open(SVG_CONTAINER).expect("the drawing profile");
    container.grant_file(&brain()).expect("the brain granted");
    let job = job.expect("the worker's job");
    Job::spawn_contained(&brain(), SVG_WORKER_ARG, &[&job], &container)
        .map(drop)
        .map_err(|error| error.raw_os_error())
}

/// Windows refuses the worker's start inside a job that restricts the desktop itself, and nothing
/// draws in its place. It refuses only because the worker's own job restricts the desktop too, so
/// this also shows that chat's worker runs in such a job.
/// Mutation: the worker's job is `Job::limited`, and both are drawn.
#[test]
#[ignore = "needs kumochid built; see the top of this file"]
fn the_real_worker_refused_its_start_leaves_the_code() {
    let outer = Job::capped(8, 2 * 1024 * 1024 * 1024).expect("the outer job");
    let exe = std::env::current_exe().expect("test executable");
    let arg = format!("--exact {CHILD} --ignored --show-output {MARK}");
    let (_child, mut pipes) = Job::spawn_piped(&exe, &arg, &[&outer]).expect("the test starts");
    let mut said = String::new();
    pipes.stdout.read_to_string(&mut said).expect("its output");
    assert!(said.contains("both stay code"), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}

#[test]
#[ignore = "only runs as the test above's child"]
fn shows_code_without_a_worker() {
    if !std::env::args().any(|arg| arg == MARK) {
        return;
    }
    let restricted = Job::capped(1, 256 * 1024 * 1024);
    assert_eq!(start_in(restricted), Err(Some(NOT_SUPPORTED)));
    assert_eq!(start_in(Job::limited(1)), Ok(()), "only that job stops it");
    let svg = check(TITLED).expect("the check passes it");
    let fit = Fit::new([40, 20], 1.0).expect("a box");
    let drawn = draw_in_worker(SvgWorker::new(&brain()), svg, fit, &Cancel::new());
    assert_eq!(
        drawn.map(drop),
        Err(DrawError::Unavailable),
        "never started"
    );
    let (m, took) = answered();
    assert!(took < TIME, "refused at once, not timed out: {took:?}");
    assert!(m.images.is_empty());
    assert!(m.says("<rect") && m.says("flowchart LR"));
    assert_eq!(m.button("Show code"), None);
    println!("both stay code, settled in {took:?}");
}

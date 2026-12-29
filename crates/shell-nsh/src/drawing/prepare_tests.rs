use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use kumochi_scene::display::{MeasureError, TextMetricsV1, TextStyle};

use super::*;

const WAIT: Duration = Duration::from_secs(10);
const MISSING: &str = "Kumochi No Such Family 7f3a";
const REGULAR: TextStyle = TextStyle {
    size: 15.0,
    bold: false,
};

/// A profile no shaper made, valid in every field.
const PROFILE: TextMetricsV1 = TextMetricsV1 {
    advances: [600; 95],
    line_height: 1200,
    range_maxima: [1024, 1536, 2048],
};

fn settled(mut sample: TextSample) -> DrawingText {
    if let Some((answer, _)) = sample.pending {
        let (done, result) = mpsc::channel();
        thread::spawn(move || done.send(answer.recv_blocking().ok()).ok());
        sample.snapshot.profile = result.recv_timeout(WAIT).expect("probe ended");
    }
    sample.snapshot
}

/// Polls `flag` until it is set, for at most `WAIT`; whether it was.
fn until(flag: &AtomicBool) -> bool {
    let end = Instant::now() + WAIT;
    while !flag.load(Ordering::SeqCst) {
        if Instant::now() >= end {
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
    true
}

#[test]
fn a_job_runs_off_the_calling_thread_and_answers_once() {
    let (answered, answers) = mpsc::channel();
    let mut spawn = pool(MISSING, move |id: ThreadId| {
        answered.send(id).expect("the test listens");
    })
    .expect("the threads start");
    spawn(Box::new(|_| thread::current().id()));
    let ran_on = answers.recv_timeout(WAIT).expect("the job answers");
    drop(spawn);
    assert_ne!(ran_on, thread::current().id());
    assert_eq!(
        answers.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected),
        "one answer, then the threads end"
    );
}

#[test]
fn one_job_per_visible_picture_runs_at_once() {
    let (answered, answers) = mpsc::channel();
    let mut spawn = pool(MISSING, move |held: bool| {
        answered.send(held).expect("the test listens");
    })
    .expect("the threads start");
    let started = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    for _ in 0..MAX_VISIBLE_SCENES {
        let (started, release) = (Arc::clone(&started), Arc::clone(&release));
        spawn(Box::new(move |_| {
            started.fetch_add(1, Ordering::SeqCst);
            until(&release)
        }));
    }
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end && started.load(Ordering::SeqCst) < MAX_VISIBLE_SCENES {
        thread::sleep(Duration::from_millis(1));
    }
    let all = started.load(Ordering::SeqCst) == MAX_VISIBLE_SCENES;
    release.store(true, Ordering::SeqCst);
    let held: Vec<bool> = (0..MAX_VISIBLE_SCENES)
        .map(|_| answers.recv_timeout(WAIT).expect("each job answers"))
        .collect();
    assert_eq!((all, held), (true, vec![true; MAX_VISIBLE_SCENES]));
}

#[test]
fn the_threads_end_once_the_spawn_drops() {
    let (answered, answers) = mpsc::channel::<()>();
    let spawn = pool(MISSING, move |()| {
        answered.send(()).expect("the test listens");
    })
    .expect("the threads start");
    drop(spawn);
    assert_eq!(
        answers.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected),
        "every thread dropped its copy of the answer route"
    );
}

#[test]
fn without_the_family_a_label_fails_at_once_and_a_step_without_one_still_runs() {
    let (answered, answers) = mpsc::channel();
    let mut spawn = pool(MISSING, move |measured: Result<[f32; 2], MeasureError>| {
        answered.send(measured).expect("the test listens");
    })
    .expect("the threads start");
    spawn(Box::new(|measure| measure.measure("a", REGULAR, None)));
    spawn(Box::new(|_| Ok([1.0, 2.0])));
    let mut got = [
        answers.recv_timeout(WAIT).expect("the label answers"),
        answers.recv_timeout(WAIT).expect("the step answers"),
    ];
    got.sort_by_key(Result::is_ok);
    assert_eq!(got, [Err(MeasureError), Ok([1.0, 2.0])]);
}

/// Segoe UI's ascent and descent over its 2,048 units per em, at 15 logical pixels.
#[cfg(windows)]
const SEGOE_LINE: f32 = 2210.0 / 2048.0 * 15.0 + 514.0 / 2048.0 * 15.0;

#[cfg(windows)]
#[test]
fn a_job_measures_in_segoe_ui_on_directwrite() {
    let (answered, answers) = mpsc::channel();
    let mut spawn = pool(FAMILY, move |measured: Result<[f32; 2], MeasureError>| {
        answered.send(measured).expect("the test listens");
    })
    .expect("the threads start");
    spawn(Box::new(|measure| measure.measure("a", REGULAR, None)));
    let [width, height] = answers
        .recv_timeout(WAIT)
        .expect("the job answers")
        .expect("Windows ships Segoe UI");
    assert!(width > 0.0, "{width}");
    assert!(
        (height - SEGOE_LINE).abs() < 0.01,
        "{height} against {SEGOE_LINE}"
    );
}

#[cfg(windows)]
#[test]
fn the_profile_is_sampled_in_segoe_ui() {
    let profile = probe(FAMILY, Instant::now() + Duration::from_secs(30)).expect("a profile");
    // Segoe UI's line, padded up by a tenth in 1/1024 em, as render's own profile test has it.
    let line = (f64::from(2210 + 514) / 2048.0 * 1024.0 * 1.1).ceil();
    assert_eq!(
        (profile.valid(), f64::from(profile.line_height)),
        (true, line)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn the_profile_is_sampled_in_the_mac_ui_font() {
    let profile = probe(FAMILY, Instant::now() + Duration::from_secs(30)).expect("a profile");
    // San Francisco's `hhea` ascent and descent, 1,980 and 432 over 2,048 units per em, padded up
    // by a tenth in 1/1024 em. Measured on macOS 26: a failure after a system upgrade is first a
    // sign the system's fonts changed.
    let line = (f64::from(1980 + 432) / 2048.0 * 1024.0 * 1.1).ceil();
    assert_eq!(
        (profile.valid(), f64::from(profile.line_height)),
        (true, line)
    );
}

#[test]
fn a_held_probe_leaves_the_attempt_with_the_family_and_answers_a_later_one() {
    let (release, probes) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let given = Arc::new(std::sync::Mutex::new(None));
    let (held, count, deadline) = (
        Arc::clone(&release),
        Arc::clone(&probes),
        Arc::clone(&given),
    );
    let mut text = profiles("Test Family", move |_, by| {
        count.fetch_add(1, Ordering::SeqCst);
        *deadline.lock().expect("the test never panics holding it") = Some(by);
        until(&held).then_some(PROFILE)
    });
    let asked = Instant::now();
    let first = text(asked + Duration::from_millis(50));
    let waited = asked.elapsed();
    let next = text(Instant::now() + Duration::from_millis(50));
    let while_held = next.snapshot.profile;
    release.store(true, Ordering::SeqCst);
    assert_eq!(settled(next).profile, Some(PROFILE));
    let later = text(Instant::now()).snapshot.profile;
    let given = *given.lock().expect("the probe never panics holding it");
    assert!(
        given.is_some_and(|by| by <= asked + Duration::from_millis(50)),
        "the probe got the attempt's deadline, not the budget's: {given:?}"
    );
    assert_eq!(
        (
            first.snapshot.profile,
            first.snapshot.font_family.as_deref(),
            first.pending.is_some(),
            waited < Duration::from_secs(1),
            while_held,
            later,
            probes.load(Ordering::SeqCst),
        ),
        (
            None,
            Some("Test Family"),
            true,
            true,
            None,
            Some(PROFILE),
            1
        )
    );
}

#[test]
fn a_held_probe_is_reported_out_until_the_attempts_deadline_and_not_after() {
    // Timing is under test: the probe is out until the 50 ms deadline and not after it.
    let release = Arc::new(AtomicBool::new(false));
    let held = Arc::clone(&release);
    let mut text = profiles("Test Family", move |_, _| until(&held).then_some(PROFILE));
    let attempt = Instant::now() + Duration::from_millis(50);
    let at_first = text(attempt).pending.map(|(_, by)| by);
    thread::sleep(attempt.saturating_duration_since(Instant::now()));
    let after = text(attempt);
    release.store(true, Ordering::SeqCst);
    assert_eq!(
        (at_first, after.pending.is_some(), after.snapshot.profile),
        (Some(attempt), false, None)
    );
}

#[test]
fn a_held_probe_is_reported_out_for_the_budget_at_most_on_a_long_attempt() {
    // Timing is under test: a 10 s attempt still stops waiting at the 250 ms budget.
    let release = Arc::new(AtomicBool::new(false));
    let held = Arc::clone(&release);
    let mut text = profiles("Test Family", move |_, _| until(&held).then_some(PROFILE));
    let attempt = Instant::now() + WAIT;
    let (_, by) = text(attempt).pending.expect("the probe is running");
    assert!(by <= Instant::now() + PROBE_BUDGET);
    thread::sleep(PROBE_BUDGET + Duration::from_millis(20));
    let after = text(attempt);
    release.store(true, Ordering::SeqCst);
    assert_eq!(
        (after.pending.is_some(), after.snapshot.profile),
        (false, None)
    );
}

#[test]
fn a_missing_profile_is_probed_again_on_the_next_attempt_only_and_a_kept_one_needs_no_probe() {
    let probes = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&probes);
    let mut text = profiles("Test Family", move |_, _| {
        (count.fetch_add(1, Ordering::SeqCst) > 0).then_some(PROFILE)
    });
    let attempt = Instant::now() + WAIT;
    let missing = settled(text(attempt)).profile;
    let same_attempt = text(attempt);
    let found = settled(text(Instant::now() + WAIT)).profile;
    let kept = text(Instant::now()).snapshot.profile;
    assert_eq!(
        (
            missing,
            same_attempt.snapshot.profile,
            same_attempt.pending.is_some(),
            found,
            kept,
            probes.load(Ordering::SeqCst)
        ),
        (None, None, false, Some(PROFILE), Some(PROFILE), 2)
    );
}

#[test]
fn a_spent_deadline_starts_no_probe_and_still_names_the_family() {
    let probes = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&probes);
    let mut text = profiles("Test Family", move |_, _| {
        count.fetch_add(1, Ordering::SeqCst);
        Some(PROFILE)
    });
    let spent = text(Instant::now());
    // Room for a probe that wrongly started to count itself.
    thread::sleep(Duration::from_millis(200));
    assert_eq!(
        (
            spent.snapshot.profile,
            spent.snapshot.font_family.as_deref(),
            spent.pending.is_some(),
            probes.load(Ordering::SeqCst)
        ),
        (None, Some("Test Family"), false, 0)
    );
}

/// The system's UI family, the one each system's drawings measure and paint in.
// Holds under an English Windows UI, where the message font is Segoe UI; OSC-1549 tracks others.
#[cfg(windows)]
const SYSTEM_UI: &str = "Segoe UI";

/// The system's UI family, the one each system's drawings measure and paint in.
#[cfg(target_os = "macos")]
const SYSTEM_UI: &str = ".AppleSystemUIFont";

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn the_links_snapshot_names_the_systems_drawing_font_with_or_without_a_profile() {
    let spent = text_profiles()(Instant::now()).snapshot;
    assert_eq!(
        (spent.profile, spent.font_family.as_deref()),
        (None, Some(SYSTEM_UI))
    );
}

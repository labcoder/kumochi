//! The helpers lock and its gate through the real spawn: a leaf holds the lock on 4 whatever its
//! brain does, and the gate opens only on a free lock.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use kumochi_protocol::message::SpokenLanguage::Spanish;
use tokio::sync::mpsc::UnboundedReceiver;

use super::super::mac_group::Group;
use super::tests::{exists, exited_within, gone_within};
use super::{
    Child, Custody, HelpersLock, Job, KillRefused, LeafLaunch, admit_helpers, faults, lock,
};
use crate::runtime::Stage;
use crate::screen::HoldClient;
use crate::speech::SpeechError;
use crate::startup::parent_bound::gate::admitting;
use crate::startup::parent_bound::{HelpersGate, joined};
use crate::test_support::Scratch;
use crate::voice::supertonic::Supertonic;
use crate::voice::{LoadEvent, LoadReport, Reports};

const BOUND: Duration = Duration::from_secs(10);
const SPEECH: &str = crate::SPEECH_WORKER;
const SCREEN: &str = crate::SCREEN_WORKER;
const BRAIN: &str = "KUMOCHI_HELPERS_TEST_BRAIN";
const HERE: &str = "platform::unix::process::helpers_tests::";
const LEAF_PID: &str = "leaf.pid";
const RETRY: Duration = Duration::from_millis(20);
pub(in crate::platform::unix) const ADMIT: &str = concat!(
    "printf '\\0010123456789abcdef' >&3\n",
    "/bin/dd bs=1 count=122 <&3 >/dev/null 2>/dev/null || exit 1\n",
    "printf '\\003' >&3\n",
);

/// The lock file and an executable leaf image in a fresh scratch folder. The image has already run
/// once: macOS checks a new executable the first time it runs, one at a time across the whole Mac,
/// and on a busy one that can outlast a test's deadline. A shipped leaf runs its brain's own image,
/// which has passed.
pub(in crate::platform::unix) fn fixture(label: &str, leaf: &str) -> (Scratch, PathBuf, PathBuf) {
    let scratch = Scratch::new(label);
    std::fs::create_dir_all(scratch.dir()).expect("scratch");
    let lock = scratch.dir().join("edition.helpers.lock");
    let image = scratch.dir().join("leaf");
    let script = format!("#!/bin/sh\n[ $# -gt 0 ] || exit 0\n{leaf}");
    std::fs::write(&image, script).expect("the leaf image");
    std::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o700)).expect("executable");
    let spawning = crate::platform::spawn_lock();
    #[expect(
        clippy::disallowed_methods,
        reason = "one child, started under the spawn lock and reaped here"
    )]
    let mut first = Command::new(&image).spawn().expect("the first run");
    drop(spawning);
    assert!(first.wait().expect("its end").success());
    (scratch, lock, image)
}

fn open(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .expect("the lock file")
}

fn held(path: &Path) -> HelpersLock {
    HelpersLock::try_hold(open(path))
        .ok()
        .and_then(Result::ok)
        .expect("a free lock")
}

/// Whether a fresh open of `path` still finds its lock taken.
fn busy(path: &Path) -> bool {
    matches!(
        open(path).try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    )
}

fn frees_within(path: &Path, bound: Duration) -> bool {
    let by = Instant::now() + bound;
    while busy(path) {
        if Instant::now() >= by {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// A production job starts only the image it recorded, with one argument naming a leaf role; the
/// leaf gets the admission socket on 3, the lock on 4 and nothing on 5.
#[test]
fn an_admitted_job_starts_only_its_own_image_in_a_leaf_role() {
    let leaf =
        "[ -e /dev/fd/4 ] && [ ! -e /dev/fd/5 ] && printf '%s' \"$1\" >&3 && printf '%s' \"$1\"\n";
    let (_scratch, path, image) = fixture("helpers-launch", leaf);
    let job = Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).expect("the job");
    let foreign = Path::new("/bin/sh");
    for (exe, arg) in [
        (foreign, SPEECH),
        (image.as_path(), crate::VOICE_WORKER),
        (image.as_path(), ""),
    ] {
        assert_eq!(
            Job::spawn_piped(exe, arg, &[&job])
                .map(drop)
                .map_err(|error| error.kind()),
            Err(ErrorKind::Unsupported),
            "{exe:?} {arg:?}"
        );
    }
    for role in [SPEECH, SCREEN] {
        let (helper, mut pipes) = Job::spawn_piped(&image, role, &[&job]).expect("a leaf");
        assert!(helper.exits_within(BOUND).expect("the wait"));
        let mut out = String::new();
        pipes.stdout.read_to_string(&mut out).expect("its output");
        assert_eq!(
            (helper.exit_code().expect("its code"), out.as_str()),
            (0, role)
        );
    }
}

/// The screen worker starts through the gate in its own leaf role, is granted under that role's
/// tag (2; speech is 1), hands its client to the brain's seat, and is reaped once the gate stops.
/// One that isn't admitted seats nothing. Mutations: give the screen role the speech role's tag;
/// keep a worker that wasn't admitted.
#[test]
fn the_screen_worker_starts_when_the_gate_opens_and_is_reaped_with_it() {
    // As `ADMIT`, but it keeps the grant's role byte, which follows the tag and the nonce.
    let admitted = concat!(
        "printf '\\0010123456789abcdef' >&3\n",
        "/bin/dd bs=1 count=122 <&3 2>/dev/null | /usr/bin/od -An -tu1 -j17 -N1 >\"$0.role\" ",
        "|| exit 1\n",
        "printf '\\003' >&3\n",
        "exec /bin/sleep 30\n",
    );
    for (leaf, seated) in [(admitted, true), ("exit 1\n", false)] {
        let (_scratch, path, image) = fixture("helpers-screen", leaf);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let (lock, exe) = (path.clone(), image.clone());
        let (client, stage) = runtime.block_on(async move {
            let admit = admitting(open(&lock), exe.clone(), LeafLaunch::fixture());
            let gate = HelpersGate::open(admit, RETRY).expect("the gate");
            let (seat, mut seats) = tokio::sync::mpsc::channel(1);
            HoldClient::start_when_open(&gate, seat);
            let client = tokio::time::timeout(BOUND, seats.recv())
                .await
                .expect("the start ran");
            let job = gate.stop().expect("the gate made its job");
            let retire = Arc::clone(&job);
            let retiring =
                tokio::task::spawn_blocking(move || retire.retire_by(Instant::now() + BOUND));
            (client, joined(job, retiring).await)
        });
        assert_eq!(client.is_some(), seated, "{leaf}");
        assert_eq!(stage, Stage::Confirmed, "{leaf}");
        if seated {
            let role = std::fs::read_to_string(image.with_extension("role")).expect("the role");
            assert_eq!(role.trim(), "2");
        }
        // The client's supervisor holds the job, and the job the lock.
        drop((client, runtime));
        assert!(frees_within(&path, BOUND), "{leaf}");
    }
}

#[test]
fn a_leaf_can_acknowledge_and_then_observe_framing_eof() {
    let (_scratch, path, image) = fixture(
        "helpers-admission",
        &format!("{ADMIT}if ! read line; then printf 'eof'; fi\n"),
    );
    let job = Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap();
    let (mut helper, super::ChildPipes { stdin, mut stdout }) =
        Job::spawn_piped(&image, SPEECH, &[&job]).unwrap();
    assert_eq!(helper.admit().map_err(|error| error.kind()), Ok(()));
    assert_eq!(
        helper.admit().map_err(|error| error.kind()),
        Err(ErrorKind::InvalidInput)
    );
    assert!(!helper.exits_within(Duration::ZERO).unwrap());
    drop(stdin);
    assert!(helper.exits_within(BOUND).unwrap());
    let mut sent = String::new();
    stdout.read_to_string(&mut sent).unwrap();
    assert_eq!((helper.exit_code().unwrap(), sent.as_str()), (0, "eof"));
}

#[tokio::test]
async fn the_gate_starts_input_and_reaping_a_voice_leaves_input_alive() {
    use crate::platform::{SpeechMode, native_workers::late_speech, speech_wire::SpeechUse};
    use crate::speech::{DEADLINES, SpeechError, SpeechSupervisor};

    let idle = format!("[ \"$1\" = '{SPEECH}' ] || exit 1\n{ADMIT}exec /bin/sleep 30\n");
    for (leaf, admitted) in [(idle.as_str(), true), ("exit 1\n", false)] {
        let (_scratch, path, image) = fixture("helpers-input", leaf);
        let gate = HelpersGate::open(
            admitting(open(&path), image.clone(), LeafLaunch::fixture()),
            RETRY,
        )
        .unwrap();
        let (send, started) = tokio::sync::oneshot::channel();
        gate.when_open(Box::new(move |job| {
            let speech = late_speech(SpeechMode::Leaf, Arc::clone(&job));
            drop(send.send((job, speech)));
        }));
        let (job, ((input, mut reports), _voice)) =
            tokio::time::timeout(BOUND, started).await.unwrap().unwrap();
        assert_eq!(input.is_some(), admitted);
        if admitted {
            assert!(matches!(
                reports.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
            ));
            let voice =
                SpeechSupervisor::start_for(image, Arc::clone(&job), DEADLINES, SpeechUse::Voice)
                    .unwrap();
            let wrong = tokio::time::timeout(BOUND, voice.load(PathBuf::new(), PathBuf::new()))
                .await
                .unwrap();
            assert_eq!(wrong, Err(SpeechError::Input));
            let ending = voice.ending();
            drop(voice);
            assert!(
                tokio::time::timeout(BOUND, ending.confirmed())
                    .await
                    .unwrap()
            );
            assert_eq!(job.all_reaped().unwrap_err().kind(), ErrorKind::TimedOut);
        } else {
            job.all_reaped().unwrap();
        }
        let retire = gate.stop().unwrap();
        let retiring =
            tokio::task::spawn_blocking(move || retire.retire_by(Instant::now() + BOUND));
        assert_eq!(joined(job, retiring).await, Stage::Confirmed);
        drop(input);
    }
}

#[tokio::test]
async fn refusal_on_each_load_spends_one_retry_then_shows_the_load_failure() {
    use kumochi_protocol::message::{ErrorKey, PartState};
    use kumochi_protocol::voice::VoicePart::SpeechInput;

    use crate::platform::{SpeechMode, native_workers::late_speech};
    use crate::voice::LoadEvent;
    use crate::voice::installer::Durable::{Absent, Installed};
    use crate::voice::installer::{Effect, Installer};

    let (_scratch, path, image) = fixture(
        "speech-refusal",
        &format!("{ADMIT}/bin/dd bs=1 count=1 >/dev/null 2>/dev/null\nexit 70\n"),
    );
    let job = Arc::new(Job::admitted(held(&path), image, LeafLaunch::fixture()).unwrap());
    let ((input, mut reports), _voice) = late_speech(SpeechMode::Leaf, Arc::clone(&job));
    let input = input.unwrap();
    let (mut installer, mut effects) = Installer::start(
        [Installed, Absent, Absent, Absent],
        [Ok(true); 4],
        [true, false, false, false],
        &[],
        true,
    );
    for _ in 0..2 {
        let [Effect::Load { part, ask }] = effects[..] else {
            panic!("expected one input load");
        };
        assert_eq!(part, SpeechInput);
        input.load(PathBuf::new(), ask);
        let report = tokio::time::timeout(BOUND, reports.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((report.ask, report.event), (ask, LoadEvent::Lost));
        effects = installer.reported(SpeechInput, report);
    }
    assert_eq!(effects, []);
    assert_eq!(
        installer.view().speech_input,
        PartState::Failed {
            key: ErrorKey::VoiceLoad,
            installed: true
        }
    );
    drop(input);
    tokio::task::spawn_blocking(move || job.terminate())
        .await
        .unwrap()
        .unwrap();
}

const WORDS: &str = "Hola.";

/// A leaf that takes a voice's load and then runs `rest`, with the lengths of the requests the brain
/// sends it and the replies it can `cat`. It records its pid in `pids` before it's admitted, so the
/// pids are in the order the workers started.
fn voice_leaf(label: &str, rest: &str) -> (Scratch, PathBuf, PathBuf) {
    use crate::platform::speech_wire::{SpeechReply, SpeechRequest};
    use crate::speech::Speech;
    use crate::supervise::{Kind as _, write_message};

    let mut load = Vec::new();
    let request = SpeechRequest::LoadVoice {
        natives: PathBuf::new(),
        models: PathBuf::new(),
    };
    write_message(&mut load, 1, &request, Speech::MAX_REQUEST).unwrap();
    let mut speak = Vec::new();
    let request = SpeechRequest::Speak {
        text: WORDS.to_owned(),
        language: Spanish,
    };
    write_message(&mut speak, 2, &request, Speech::MAX_REQUEST).unwrap();
    let take = |bytes: usize| format!("/bin/dd bs=1 count={bytes} >/dev/null 2>/dev/null\n");
    let leaf = fixture(
        label,
        &format!(
            "cd \"${{0%/*}}\"\necho $$ >>pids\n{ADMIT}{}{}",
            take(load.len()),
            rest.replace("TAKE_SPEAK\n", &take(speak.len())),
        ),
    );
    for (name, id, reply) in [
        ("loaded", 1, SpeechReply::Loaded),
        (
            "spoken",
            2,
            crate::voice::supertonic::tests::spoken(44_100, 3),
        ),
    ] {
        let mut bytes = Vec::new();
        write_message(&mut bytes, id, &reply, Speech::MAX_REPLY).unwrap();
        std::fs::write(leaf.2.with_file_name(name), bytes).unwrap();
    }
    leaf
}

const SPEAKS_ONCE: &str = "/bin/cat loaded\nTAKE_SPEAK\n/bin/cat spoken\nexec /bin/sleep 30\n";

/// The helpers' job, whose workers each take a voice's load and speak once, and their image, laid out
/// as in an app that carries the speech libraries, so the voice is offered.
pub(crate) fn speaking_workers(label: &str) -> (Scratch, Arc<Job>, PathBuf) {
    use kumochi_protocol::voice::mac_arm64::{ORT, SHERPA};

    let (scratch, path, leaf) = voice_leaf(label, SPEAKS_ONCE);
    let [bin, frameworks] = ["MacOS", "Frameworks"].map(|name| scratch.dir().join(name));
    for folder in [&bin, &frameworks] {
        std::fs::create_dir(folder).unwrap();
    }
    for name in ["leaf", "loaded", "spoken"] {
        std::fs::rename(leaf.with_file_name(name), bin.join(name)).unwrap();
    }
    for file in [ORT, SHERPA] {
        std::fs::write(frameworks.join(file.name), "").unwrap();
    }
    let image = bin.join("leaf");
    let job = Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap();
    (scratch, Arc::new(job), image)
}

/// The pid of each worker `image` started, in order.
pub(crate) fn pids(image: &Path) -> Vec<u32> {
    let pids = std::fs::read_to_string(image.with_file_name("pids")).unwrap_or_default();
    pids.lines().map(|pid| pid.parse().unwrap()).collect()
}

/// The one worker `job` holds. Its own [`Child::kill`] signals it only while it isn't reaped.
fn only_worker(job: &Job) -> Arc<Child> {
    let state = lock(&job.shared.state);
    let [child] = &state.children[..] else {
        panic!("one worker");
    };
    Arc::clone(child)
}

/// Whether the job has already seen every worker reaped. It only reads what the job recorded:
/// [`Job::all_reaped`] looks again, and could reap one itself.
fn seen_reaped(job: &Job) -> bool {
    let state = lock(&job.shared.state);
    let reaped = |child: &Arc<Child>| matches!(*lock(&child.status), Custody::Reaped(_));
    state.launching == 0 && state.children.iter().all(reaped)
}

async fn report(heard: &mut UnboundedReceiver<LoadReport>) -> (u64, LoadEvent) {
    let report = tokio::time::timeout(BOUND, heard.recv()).await;
    let report = report.expect("an answer in time").expect("the owner runs");
    (report.ask, report.event)
}

/// The voice is ended while it makes a sentence and a reply still holds it. Mutations: the voice
/// joins only the helpers' job; ending it shuts that job down.
#[tokio::test]
async fn a_voice_and_speech_input_each_end_without_the_other() {
    use crate::platform::{SpeechMode, native_workers::late_speech};

    let (_scratch, job, image) = speaking_workers("helpers-voice");
    let ((input, _reports), (owner, mut heard)) = late_speech(SpeechMode::Leaf, Arc::clone(&job));
    let (input, owner) = (input.unwrap(), owner.unwrap());
    let load = async |ask, heard: &mut UnboundedReceiver<LoadReport>| {
        owner.load(PathBuf::new(), ask);
        assert_eq!(report(heard).await, (ask, LoadEvent::Loaded));
        let voice = owner.voice().ready().expect("a loaded voice");
        let sound = voice.speak(WORDS.to_owned(), Spanish).await;
        assert_eq!(sound, Ok(vec![2_048; 3]));
        voice
    };

    let voice = load(7, &mut heard).await;
    let mut sentence = std::pin::pin!(voice.speak("Adiós.".to_owned(), Spanish));
    tokio::select! {
        biased;
        ended = &mut sentence => panic!("nothing answers it: {ended:?}"),
        () = tokio::task::yield_now() => {}
    }
    owner.unload(7);
    assert_eq!(report(&mut heard).await, (7, LoadEvent::Unloaded));
    let [hearing, speaking] = pids(&image)[..] else {
        panic!("one worker each");
    };
    assert!(!exists(speaking), "gone only once it was reaped");
    assert!(exists(hearing) && !job.is_shut_down());
    assert_eq!(sentence.await, Err(SpeechError::WorkerLost));

    let voice = load(8, &mut heard).await;
    drop(input);
    let gone = tokio::task::spawn_blocking(move || gone_within(hearing, BOUND));
    assert!(gone.await.unwrap());
    assert!(voice.usable() && exists(pids(&image)[2]));
}

/// The second voice closes its output when it's asked to speak, and then can't be ended, so it's never
/// reported lost. Mutation: report the loss before the worker is known to be gone.
#[tokio::test]
async fn a_killed_voice_is_lost_once_nothing_of_it_runs_and_loads_again() {
    let leaf = "/bin/cat loaded\nTAKE_SPEAK\nexec /bin/sleep 30 >&-\n";
    let (_scratch, path, image) = voice_leaf("helpers-voice-killed", leaf);
    let job = Arc::new(Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap());
    let (reports, mut heard) = Reports::new();
    let owner = Supertonic::start(image.clone(), Arc::clone(&job), reports, None);
    owner.load(PathBuf::new(), 7);
    assert_eq!(report(&mut heard).await, (7, LoadEvent::Loaded));
    only_worker(&job).kill().expect("a signal");
    assert_eq!(report(&mut heard).await, (7, LoadEvent::Lost));
    assert!(seen_reaped(&job), "nothing of it runs");
    assert!(owner.voice().ready().is_none());

    owner.load(PathBuf::new(), 8);
    assert_eq!(report(&mut heard).await, (8, LoadEvent::Loaded));
    assert_eq!(job.all_reaped().unwrap_err().kind(), ErrorKind::TimedOut);

    let stuck = only_worker(&job);
    let _refused = KillRefused::new(u32::try_from(stuck.pid).unwrap());
    let voice = owner.voice().ready().expect("a loaded voice");
    let sound = voice.speak(WORDS.to_owned(), Spanish).await;
    assert_eq!(sound, Err(SpeechError::WorkerLost));
    assert_eq!(report(&mut heard).await, (8, LoadEvent::Unavailable));
    owner.load(PathBuf::new(), 9);
    assert_eq!(report(&mut heard).await, (9, LoadEvent::Unavailable));
    assert!(
        Arc::ptr_eq(&stuck, &only_worker(&job)),
        "nothing replaced it"
    );
}

/// Mutation: the helpers' job doesn't hold the voice's worker.
#[tokio::test]
async fn quitting_while_a_voice_loads_leaves_nothing_running() {
    let (_scratch, path, image) =
        voice_leaf("helpers-voice-quit", ": >asked\nexec /bin/sleep 30\n");
    let job = Arc::new(Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap());
    let (reports, mut heard) = Reports::new();
    let owner = Supertonic::start(image.clone(), Arc::clone(&job), reports, None);
    owner.load(PathBuf::new(), 7);
    let asked = image.with_file_name("asked");
    let loading = async {
        while !asked.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(BOUND, loading).await.expect("a load");

    job.refuse();
    let retire = Arc::clone(&job);
    let retiring = tokio::task::spawn_blocking(move || retire.retire_by(Instant::now() + BOUND));
    assert_eq!(joined(Arc::clone(&job), retiring).await, Stage::Confirmed);
    assert_eq!(report(&mut heard).await, (7, LoadEvent::Failed));
    assert_eq!(pids(&image).len(), 1, "nothing replaced it");
    drop((owner, job));
    let freed = tokio::task::spawn_blocking(move || frees_within(&path, BOUND));
    assert!(freed.await.unwrap());
}

/// Ending a worker's own job waits for a start under way, which then leaves nothing, while the
/// helpers' job goes on. Mutation: `shut_down` doesn't wait for the start.
#[test]
fn a_workers_own_job_ends_a_start_under_way() {
    let (_scratch, path, image) = fixture("helpers-own-job", "exec /bin/sleep 30\n");
    let job = Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap();
    let own = Job::own().unwrap();
    let (entered_tx, entered) = mpsc::channel();
    let (sent, ended) = mpsc::channel();
    let (started, early, late) = std::thread::scope(|scope| {
        // Dropped if this fails, before the scope waits for the paused start.
        let (release, released) = mpsc::channel();
        let start = scope.spawn(|| {
            faults::SPAWN_PAUSE.set(Some((entered_tx, released)));
            let started = Job::spawn_piped(&image, SPEECH, &[&job, &own]);
            started.map(drop).map_err(|error| error.to_string())
        });
        entered.recv_timeout(BOUND).expect("a start under way");
        scope.spawn(|| sent.send(own.shut_down().and_then(|()| job.all_reaped())));
        let by = Instant::now() + BOUND;
        while !own.is_shut_down() {
            assert!(Instant::now() < by, "the shutdown never began");
            std::thread::sleep(super::POLL);
        }
        let early = ended.recv_timeout(Duration::from_millis(200)).is_ok();
        release.send(()).expect("the start waits");
        let late = ended.recv_timeout(BOUND).expect("an answer");
        (start.join().expect("the start"), early, late)
    });
    assert!(!early, "it waited for the start");
    assert_eq!(started, Err("the job was shut down".to_owned()));
    late.expect("the worker was reaped");
    let (_helper, _pipes) = Job::spawn_piped(&image, SPEECH, &[&job]).expect("another worker");
}

#[test]
fn only_the_helpers_job_starts_a_worker_with_a_job_of_its_own() {
    let (_scratch, path, image) = fixture("helpers-own-job-set", "exit 0\n");
    let job = Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap();
    let own = Job::own().unwrap();
    for jobs in [
        &[&own, &job][..],
        &[&own, &own],
        &[&job, &job],
        &[&job, &own, &own],
    ] {
        let refused = Job::spawn_piped(&image, SPEECH, jobs).map(drop);
        assert_eq!(refused.unwrap_err().kind(), ErrorKind::InvalidInput);
    }
}

#[cfg(speech_leaf_fixture)]
#[tokio::test]
async fn speech_fixture_confirms_loss_without_launching_a_replacement() {
    use crate::speech::{Generation, SpeechError, SpeechSupervisor};

    let (_scratch, path, image) = fixture(
        "single-speech-leaf",
        &format!(
            "printf 'start\\n' >> \"${{0%/*}}/starts\"\n{ADMIT}/bin/dd bs=1 count=1 >/dev/null 2>/dev/null\nexit 1\n"
        ),
    );
    let job = Arc::new(Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap());
    let speech = SpeechSupervisor::start_once(image.clone(), Arc::clone(&job)).unwrap();
    let mut exits = speech.exits();
    let second = || Job::spawn_piped(&image, SPEECH, &[&job]).map(drop);
    assert_eq!(second().unwrap_err().kind(), ErrorKind::Other);
    assert!(matches!(
        speech.unload_owned(Generation(0)).await,
        Err(SpeechError::WorkerLost)
    ));
    let exit = tokio::time::timeout(BOUND, exits.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((exit.generation, exit.confirmed), (Generation(0), true));
    assert_eq!(second().unwrap_err().kind(), ErrorKind::Other);
    assert_eq!(
        std::fs::read_to_string(image.with_file_name("starts")).unwrap(),
        "start\n"
    );
    job.all_reaped().unwrap();
}

#[tokio::test]
async fn speech_fixture_restarts_after_the_previous_leaf_has_been_reaped() {
    use crate::speech::{Generation, SpeechError, SpeechSupervisor};
    use crate::supervise::Dispatch;

    let (_scratch, path, image) = fixture(
        "restart-speech-leaf",
        &format!(
            "{ADMIT}marker=\"${{0%/*}}/started\"\nif [ -f \"$marker\" ]; then while read -r line; do :; done; exit 0; fi\n\
             : > \"$marker\"\n/bin/dd bs=1 count=1 >/dev/null 2>/dev/null\nexit 1\n"
        ),
    );
    let job = Arc::new(Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap());
    let speech = SpeechSupervisor::start(image, Arc::clone(&job)).unwrap();
    let mut exits = speech.exits();
    assert_eq!(
        speech.unload_owned(Generation(0)).await,
        Err(SpeechError::WorkerLost)
    );
    let exit = tokio::time::timeout(BOUND, exits.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!((exit.generation, exit.confirmed), (Generation(0), true));
    let (send, mut dispatch) = tokio::sync::watch::channel(Dispatch::Pending);
    tokio::select! {
        result = dispatch.changed() => result.unwrap(),
        _ = speech.load_tracked(PathBuf::new(), PathBuf::new(), send) => panic!("replacement never held the request"),
    }
    assert_eq!(*dispatch.borrow(), Dispatch::Dispatched(Generation(1)));
    let ending = speech.ending();
    job.refuse();
    drop(speech);
    assert!(ending.confirmed().await);
    job.all_reaped().unwrap();
}

#[tokio::test]
async fn the_supervisor_abandons_and_reaps_a_leaf_that_refuses_admission() {
    let (_scratch, path, image) = fixture(
        "helpers-supervisor-refusal",
        "printf '\\3770123456789abcdef' >&3\nread line\n",
    );
    let job = Arc::new(Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap());
    let refused = crate::speech::SpeechSupervisor::start(image, Arc::clone(&job));
    assert_eq!(
        refused.map(drop).map_err(|error| error.kind()),
        Err(ErrorKind::InvalidData)
    );
    assert_eq!(job.all_reaped().map_err(|error| error.kind()), Ok(()));
}

#[test]
fn retirement_ends_a_registered_leaf_during_its_exchange() {
    let (_scratch, path, image) = fixture("helpers-retire-admission", "exec /bin/sleep 30\n");
    let job = Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).unwrap();
    let (mut helper, _pipes) = Job::spawn_piped(&image, SPEECH, &[&job]).unwrap();
    let retiring = std::thread::scope(|scope| {
        let exchange = scope.spawn(|| helper.admit().map_err(|error| error.kind()));
        job.refuse();
        assert_eq!(
            job.retire_by(Instant::now() + BOUND)
                .map_err(|error| error.kind()),
            Ok(())
        );
        exchange.join().unwrap()
    });
    assert_eq!(retiring, Err(ErrorKind::UnexpectedEof));
    assert_eq!(
        helper.admit().map_err(|error| error.kind()),
        Err(ErrorKind::InvalidInput)
    );
    assert_eq!(job.all_reaped().map_err(|error| error.kind()), Ok(()));
}

/// Stands in for a brain when the parent test runs it: holds the lock, starts one leaf, records its
/// pid and exits without its job's cleanup, as a crashed brain would.
fn brain_child(scratch: &Path) {
    let path = scratch.join("edition.helpers.lock");
    let job =
        Job::admitted(held(&path), scratch.join("leaf"), LeafLaunch::fixture()).expect("the job");
    let (helper, _pipes) =
        Job::spawn_piped(&scratch.join("leaf"), SPEECH, &[&job]).expect("a leaf");
    std::fs::write(scratch.join(LEAF_PID), helper.pid().to_string())
        .expect("record the leaf's pid");
    std::process::exit(0);
}

/// Runs the brain stand-in in a group of its own and returns once it has exited, unreaped, with
/// its leaf's pid.
fn run_brain(test: &str, scratch: &Path) -> (Group, libc::pid_t) {
    let spawning = crate::platform::spawn_lock();
    let mut command = Command::new(std::env::current_exe().expect("the test binary"));
    command
        .args(["--exact", &format!("{HERE}{test}"), "--nocapture"])
        .env(BRAIN, scratch)
        .stdout(Stdio::null());
    let (group, _, _) = Group::spawn(&mut command).expect("the brain stand-in");
    drop(spawning);
    let status = group
        .observe_exit(Instant::now() + BOUND)
        .expect("the stand-in exited");
    assert_eq!(status.exit_status(), Some(0), "the stand-in exited cleanly");
    let leaf = std::fs::read_to_string(scratch.join(LEAF_PID))
        .expect("read the leaf's pid")
        .parse()
        .expect("parse the leaf's pid");
    (group, leaf)
}

/// The kernel's status for `pid` and its process group, or None once it's gone.
fn state(pid: libc::pid_t) -> Option<(u32, u32)> {
    // SAFETY: an all-zero proc_bsdinfo is a valid value for proc_pidinfo to fill.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).expect("fits");
    // SAFETY: `info` is valid for `size` bytes of writes.
    let wrote =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (wrote == size).then_some((info.pbi_status, info.pbi_pgid))
}

/// Whether `pid` is seen in `group` with a status `wanted` accepts within the bound.
fn seen_within(pid: libc::pid_t, group: &Group, wanted: impl Fn(u32) -> bool) -> bool {
    let group = group.id().as_raw_nonzero().get().unsigned_abs();
    let by = Instant::now() + BOUND;
    while Instant::now() < by {
        if let Some((status, pgid)) = state(pid)
            && pgid == group
            && wanted(status)
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// A leaf that ends on its own once `stop` appears beside it, within 30 s at most.
const RUNNING: &str = "i=0\nwhile [ ! -e \"${0%/*}/stop\" ] && [ $i -lt 600 ]; do /bin/sleep 0.05; i=$((i+1)); done\n";
/// A leaf that stops itself once its brain is gone, when its stdin reads to the end.
const STOPPING: &str = "read line\nkill -STOP $$\n";

/// A leaf whose brain is gone, running or stopped, keeps the edition's helpers lock, so a second
/// root's gate stays shut; once the leaf ends the lock frees. The running leaf ends itself, so no
/// signal makes that row pass, and the group guard's cleanup after it finds the group empty; the
/// stopped one ends with the stand-in's group, which the test still holds. Mutation: no lock on 4
/// in the leaf.
#[test]
fn a_leaf_keeps_the_lock_after_its_brain_is_gone_running_or_stopped() {
    const TEST: &str = "a_leaf_keeps_the_lock_after_its_brain_is_gone_running_or_stopped";
    if let Some(scratch) = std::env::var_os(BRAIN) {
        brain_child(Path::new(&scratch));
        return;
    }
    for (label, leaf, stops) in [
        ("helpers-running", RUNNING, false),
        ("helpers-stopped", STOPPING, true),
    ] {
        let (scratch, path, _) = fixture(label, leaf);
        let (group, pid) = run_brain(TEST, scratch.dir());
        let seen = seen_within(pid, &group, |status| (status == libc::SSTOP) == stops);
        let kept = busy(&path);
        let freed = if stops {
            drop(group);
            frees_within(&path, BOUND)
        } else {
            std::fs::write(scratch.dir().join("stop"), b"").expect("the stop file");
            let freed = frees_within(&path, BOUND);
            drop(group);
            freed
        };
        assert!(seen, "{label}: the leaf is seen in the stand-in's group");
        assert!(kept, "{label}: the leaf still holds the lock");
        assert!(freed, "{label}: its end frees the lock");
    }
}

fn stopped_picture_orphan(support: &Path, file: File) -> Group {
    let script = "exec 3<&0; /bin/sh -c '
        n=500
        while [ ! -e stop ]; do
            n=$((n-1)); [ $n -gt 0 ] || exit 1
            /bin/sleep 0.02
        done
        kill -STOP $$
    ' <&3 & echo $! > leaf.pid";
    let (group, _, _) = {
        let _spawn = crate::platform::spawn_lock();
        Group::spawn(
            Command::new("/bin/sh")
                .current_dir(support)
                .stdin(file)
                .args(["-c", script]),
        )
        .unwrap()
    };
    assert_eq!(
        group
            .observe_exit(Instant::now() + BOUND)
            .unwrap()
            .exit_status(),
        Some(0)
    );
    // Becoming an orphan can continue a stopped process group. Stop only afterwards.
    std::fs::write(support.join("stop"), b"").unwrap();
    let pid = std::fs::read_to_string(support.join(LEAF_PID))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(seen_within(pid, &group, |status| status == libc::SSTOP));
    group
}

#[tokio::test]
async fn a_stopped_picture_orphan_keeps_the_erase_owed_across_start_and_retry() {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};

    use kumochi_protocol::constants::DATA_DIR;
    use kumochi_protocol::message::{Category, EraseState, Remaining};

    use crate::connections::vault::fake::FakeStore;
    use crate::erase::{self, Models, Profile, Settings};
    use crate::platform::credential::PasteStage;
    use crate::startup::custody::SessionCustody;

    if crate::test_support::ran_in_child(&format!(
        "{HERE}a_stopped_picture_orphan_keeps_the_erase_owed_across_start_and_retry"
    )) {
        return;
    }
    let scratch = Scratch::trusted("picture-orphan");
    let support = scratch.dir();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(support)
        .unwrap();
    let path = support.join(format!("{DATA_DIR}.pictures.lock"));
    let file = kumochi_storage::admit_support(support)
        .unwrap()
        .share_pictures(DATA_DIR)
        .unwrap();
    let original = file.metadata().unwrap().ino();
    {
        let old = SessionCustody::bootstrap_at(support).unwrap();
        erase::mark_profile(&old.lend_fixture().unwrap(), Models::Remove).unwrap();
    }
    let group = stopped_picture_orphan(support, file);
    assert!(busy(&path));

    let custody = SessionCustody::bootstrap_at(support).unwrap();
    let lock = custody.lend_fixture().unwrap();
    let mut attempt = crate::startup::attempts(&lock, |lock, models, finalization| {
        erase::run(
            lock,
            &Profile {
                settings: Settings::Local,
                claude: lock.data_dir().to_owned(),
            },
            models,
            FakeStore::default(),
            PasteStage::Shared,
            "picture-orphan",
            || Ok(()),
            finalization,
        )
    });
    let mut remaining = Remaining::default();
    remaining.add(Category::Other);
    for models in [Models::Keep, Models::Remove] {
        if models == Models::Remove {
            remaining.add(Category::Models);
        }
        assert_eq!(
            crate::ipc::attempt(attempt(models)).await,
            EraseState::Incomplete { remaining }
        );
        assert!(
            matches!(erase::owed_profile(&lock), Ok(Some(owed)) if owed.models == Models::Remove)
        );
    }
    drop(group);
    assert!(frees_within(&path, BOUND));
    assert_eq!(
        crate::ipc::attempt(attempt(Models::Keep)).await,
        EraseState::Complete {
            remote_confirmed: false,
            others: 0
        }
    );
    assert!(matches!(erase::owed_profile(&lock), Ok(None)));
    let left = std::fs::metadata(path).unwrap();
    assert_eq!((left.ino(), left.len()), (original, 0));
}

#[test]
fn speech_fixture_rejects_a_late_zero_and_stops_its_lock_holder() {
    let (scratch, path, _) = fixture("speech-fixture-late-leader", STOPPING);
    let (mut group, pid) = run_brain(
        "a_leaf_keeps_the_lock_after_its_brain_is_gone_running_or_stopped",
        scratch.dir(),
    );
    assert!(seen_within(pid, &group, |status| status == libc::SSTOP));
    assert!(
        busy(&path),
        "the stopped leaf still holds the actual job lock"
    );
    assert_eq!(
        group
            .finish(Instant::now(), || Ok(()))
            .expect_err("a late zero is not success")
            .kind(),
        ErrorKind::TimedOut,
    );
    assert!(
        frees_within(&path, BOUND),
        "the owned-group fallback freed the stopped leaf's lock"
    );
}

/// A held lock whose descriptor can't be kept fails the admission and frees the lock at once,
/// rather than reading as busy. Mutation: every failure gives the file back.
#[test]
fn a_lock_that_cant_be_kept_fails_and_frees_at_once() {
    let (_scratch, path, image) = fixture("helpers-dup", "exit 0\n");
    // A launch on another thread copies every open file for a moment, and with it this lock.
    let _spawning = crate::platform::spawn_lock();
    faults::DUP_FAILS.set(true);
    let admitted = admit_helpers(open(&path), image, LeafLaunch::fixture());
    faults::DUP_FAILS.set(false);
    let code = match admitted {
        Ok(Err(error)) => error.raw_os_error(),
        Ok(Ok(_)) => panic!("a job without a kept lock"),
        Err(busy) => panic!("read as busy, with the lock still taken: {busy:?}"),
    };
    assert_eq!(code, Some(libc::EMFILE));
    assert_eq!(
        open(&path).try_lock().map_err(|error| error.to_string()),
        Ok(()),
        "the lock is free at once"
    );
}

/// A gate on a busy lock runs no start until the lock frees, then runs each with a live job, at once
/// once open; after teardown no start runs, and the job refuses workers.
#[test]
fn a_gate_opens_only_on_a_free_lock_and_never_after_teardown() {
    let (_scratch, path, image) = fixture("helpers-gate", "exec /bin/sleep 30\n");
    let other = open(&path);
    other.try_lock().expect("another root holds the lock");
    let gate = HelpersGate::open(
        admitting(open(&path), image.clone(), LeafLaunch::fixture()),
        RETRY,
    )
    .expect("the gate");
    let (sent, ran) = mpsc::channel();
    let first = sent.clone();
    gate.when_open(Box::new(move |job| {
        first.send(job.is_shut_down()).expect("sent");
    }));
    assert!(
        ran.recv_timeout(Duration::from_millis(200)).is_err(),
        "shut while busy"
    );
    drop(other);
    assert_eq!(
        ran.recv_timeout(BOUND),
        Ok(false),
        "open once the lock frees"
    );
    gate.when_open(Box::new(move |job| {
        sent.send(job.is_shut_down()).expect("sent");
    }));
    assert_eq!(ran.recv_timeout(BOUND), Ok(false), "at once while open");

    let job = gate.stop().expect("the gate made the job");
    assert!(job.is_shut_down(), "teardown refuses new workers");
    assert_eq!(
        Job::spawn_piped(&image, SPEECH, &[&job])
            .map(drop)
            .map_err(|error| error.kind()),
        Err(ErrorKind::Other),
        "a refusing job starts nothing"
    );
    let late = HelpersGate::open(admitting(open(&path), image, LeafLaunch::fixture()), RETRY)
        .expect("a second gate");
    let (sent, ran) = mpsc::channel();
    late.when_open(Box::new(move |_| sent.send(()).expect("sent")));
    assert!(late.stop().is_none(), "the held lock kept it shut");
    drop(job);
    assert!(frees_within(&path, BOUND), "the job's end frees the lock");
    assert!(
        ran.recv_timeout(Duration::from_millis(200)).is_err(),
        "no start after teardown"
    );
}

/// Teardown's stop waits for no process launch: it lands while another thread holds the spawn
/// lock, and the job refuses a worker after it. Mutation: refusing takes the spawn lock.
#[test]
fn a_stop_lands_while_a_launch_holds_the_spawn_lock() {
    let (_scratch, path, image) = fixture("helpers-stop-launch", "exit 0\n");
    let gate = HelpersGate::open(
        admitting(open(&path), image.clone(), LeafLaunch::fixture()),
        RETRY,
    )
    .expect("the gate");
    let (sent, opened) = mpsc::channel();
    gate.when_open(Box::new(move |_| sent.send(()).expect("sent")));
    opened
        .recv_timeout(BOUND)
        .expect("the gate opens on a free lock");
    let launching = crate::platform::spawn_lock();
    let (sent, stopped) = mpsc::channel();
    std::thread::spawn(move || sent.send(gate.stop()).ok());
    let landed = stopped.recv_timeout(BOUND);
    drop(launching);
    let job = landed
        .expect("stop returned while a launch held the spawn lock")
        .expect("the job");
    assert!(job.is_shut_down());
    assert_eq!(
        Job::spawn_piped(&image, SPEECH, &[&job])
            .map(drop)
            .map_err(|error| error.kind()),
        Err(ErrorKind::Other)
    );
}

/// Starts are claimed one at a time: a stop while the first runs drops the second unrun.
/// Mutation: the gate takes every queued start at once.
#[test]
fn a_stop_drops_every_start_not_yet_claimed() {
    let (_scratch, path, image) = fixture("helpers-claims", "exit 0\n");
    let other = open(&path);
    other.try_lock().expect("another root holds the lock");
    let gate = HelpersGate::open(admitting(open(&path), image, LeafLaunch::fixture()), RETRY)
        .expect("the gate");
    let (entered, first_in) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    gate.when_open(Box::new(move |_| {
        entered.send(()).expect("sent");
        released.recv_timeout(BOUND).ok();
    }));
    let (sent, second) = mpsc::channel::<()>();
    gate.when_open(Box::new(move |_| sent.send(()).expect("sent")));
    drop(other);
    first_in
        .recv_timeout(BOUND)
        .expect("the first start runs once the lock frees");
    let job = gate.stop().expect("the job");
    release.send(()).expect("the first start waits");
    assert_eq!(
        second.recv_timeout(BOUND),
        Err(mpsc::RecvTimeoutError::Disconnected),
        "the unclaimed start was dropped, never run"
    );
    assert!(job.is_shut_down());
}

/// A start runs inside the runtime its gate was opened in, so it can spawn its supervisor's tasks.
/// Mutation: the gate's thread enters no runtime.
#[test]
fn a_start_can_spawn_tasks_on_the_runtime_that_opened_the_gate() {
    let (_scratch, path, image) = fixture("helpers-runtime", "exit 0\n");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let spawned = runtime.block_on(async move {
        let gate = HelpersGate::open(admitting(open(&path), image, LeafLaunch::fixture()), RETRY)
            .expect("the gate");
        let (sent, ran) = tokio::sync::oneshot::channel();
        gate.when_open(Box::new(move |job| {
            drop(tokio::spawn(async move {
                sent.send(job.is_shut_down()).ok();
            }));
        }));
        let ran = tokio::time::timeout(BOUND, ran).await;
        drop(gate.stop());
        ran
    });
    assert!(
        matches!(spawned, Ok(Ok(false))),
        "the start's task ran on the runtime: {spawned:?}"
    );
}

/// A retirement that reports short but whose leaves were reaped still confirms the join.
/// Mutation: the join decides from the retirement's result.
#[test]
fn a_retirement_short_of_its_target_still_confirms_a_reaped_join() {
    let (_scratch, path, image) = fixture("helpers-late", "exec /bin/sleep 30\n");
    let job = Arc::new(
        Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).expect("the job"),
    );
    let (_helper, _pipes) = Job::spawn_piped(&image, SPEECH, &[&job]).expect("a leaf");
    job.refuse();
    let retire = Arc::clone(&job);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let stage = runtime.block_on(async move {
        let retiring = tokio::task::spawn_blocking(move || {
            retire
                .retire_by(Instant::now() + BOUND)
                .and(Err(ErrorKind::TimedOut.into()))
        });
        joined(job, retiring).await
    });
    assert_eq!(stage, Stage::Confirmed);
}

/// A spawn still being made holds no lock a retirement or its join needs: both finish while it's
/// paused, the join reports it in flight, and the leaf made across the refusal is ended at its
/// registration. Mutations: the native spawn holds the job's lock; the join counts a spawn in
/// flight as settled; a leaf registered after the refusal is left running.
#[test]
fn a_spawn_in_flight_holds_up_no_retirement_and_fails_the_join() {
    let (_scratch, path, image) = fixture("helpers-in-flight", "exec /bin/sleep 30\n");
    let job = Arc::new(
        Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).expect("the job"),
    );
    let (entered_tx, entered) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let spawning = Arc::clone(&job);
    let maker = std::thread::spawn(move || {
        faults::SPAWN_PAUSE.set(Some((entered_tx, released)));
        Job::spawn_piped(&image, SPEECH, &[&spawning])
            .map(|(helper, _)| helper.pid())
            .map_err(|error| error.to_string())
    });
    entered.recv_timeout(BOUND).expect("the spawn is in flight");
    job.refuse();
    let (sent, looked) = mpsc::channel();
    let retiring = Arc::clone(&job);
    std::thread::spawn(move || {
        let retired = retiring
            .retire_by(Instant::now() + Duration::from_millis(100))
            .map_err(|error| error.kind());
        let joined = retiring.all_reaped().map_err(|error| error.kind());
        sent.send((retired, joined)).ok();
    });
    let looked = looked.recv_timeout(Duration::from_secs(2));
    release.send(()).expect("the spawn waits");
    let spawned = maker.join().expect("the spawning thread");
    let by = Instant::now() + BOUND;
    while job.all_reaped().is_err() && Instant::now() < by {
        std::thread::sleep(Duration::from_millis(10));
    }
    let settled = job.all_reaped().map_err(|error| error.kind());
    assert_eq!(
        looked,
        Ok((Ok(()), Err(ErrorKind::WouldBlock))),
        "the retirement and its join finish while the spawn is paused"
    );
    assert_eq!(spawned, Err("the job was shut down".to_owned()));
    assert_eq!(
        settled,
        Ok(()),
        "the leaf made across the refusal was ended"
    );
}

/// A reap that lands after the retirement's target is seen at the next look: the first look
/// finds the leaf running, and once it has exited the next one confirms. Mutation: the look reads
/// only the reaps already recorded.
#[test]
fn a_reap_after_the_target_is_seen_at_the_next_look() {
    let (_scratch, path, image) = fixture("helpers-reap", "read line\n");
    let job = Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).expect("the job");
    let (helper, pipes) = Job::spawn_piped(&image, SPEECH, &[&job]).expect("a leaf");
    let refused = KillRefused::new(helper.pid());
    let retired = job.retire_by(Instant::now()).map_err(|error| error.kind());
    let first = job.all_reaped().map_err(|error| error.kind());
    drop(refused);
    drop(pipes);
    let exited = exited_within(helper.pid(), BOUND);
    let next = job.all_reaped().map_err(|error| error.kind());
    assert_eq!(
        retired,
        Err(ErrorKind::PermissionDenied),
        "the kill was refused"
    );
    assert_eq!(first, Err(ErrorKind::TimedOut), "running at the first look");
    assert!(exited, "the leaf exits once its stdin ends");
    assert_eq!(next, Ok(()), "the late exit is reaped at the next look");
}

/// A leaf the retirement couldn't end fails the join. Mutation: the join counts a running child as
/// ended.
#[test]
fn a_leaf_left_running_fails_the_join() {
    let (_scratch, path, image) = fixture("helpers-unreaped", "exec /bin/sleep 30\n");
    let job = Arc::new(
        Job::admitted(held(&path), image.clone(), LeafLaunch::fixture()).expect("the job"),
    );
    let (helper, _pipes) = Job::spawn_piped(&image, SPEECH, &[&job]).expect("a leaf");
    let refused = KillRefused::new(helper.pid());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let retire = Arc::clone(&job);
    let joining = Arc::clone(&job);
    let stage = runtime.block_on(async move {
        let retiring = tokio::task::spawn_blocking(move || {
            retire.retire_by(Instant::now() + Duration::from_millis(50))
        });
        joined(joining, retiring).await
    });
    drop(refused);
    job.terminate().expect("ended for the next test");
    assert_eq!(stage, Stage::Failed, "unreaped at the join");
}

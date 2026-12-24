//! C5b-1a on the lane's fake: the launch's handles from admission (§1), the stdin writer and its
//! byte caps (§3), and S4's Idle half (T15).

use std::io::{self, Write};
#[cfg(windows)]
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use kumochi_protocol::message::RunId;
#[cfg(windows)]
use tokio::time::timeout;

use super::tests::{Pause, Stdin, WAIT, barrier, pause, question};
#[cfg(windows)]
use super::tests::{echoed, end, found, pipes, queue};
use super::{CHUNK, Input, MAX_CONTROL, MAX_SEED, StdinRefused, admit, write_input};
#[cfg(windows)]
use super::{Revoked, Teardown};
use crate::coordinator::{BuildKey, Input as CoordinatorInput, LeaseId, PictureGrant, SendKey};
use crate::engines::SendLease;
#[cfg(windows)]
use crate::engines::claude_code::lane::tests::Base;

fn far() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

#[test]
fn the_caps_hold() {
    assert_eq!(MAX_SEED, 16_777_216);
    assert_eq!(MAX_CONTROL, 4096);
    assert_eq!(CHUNK, 65_536);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fence {
    None,
    PlainLease,
    GrantClosed,
    PartialThenClose,
    InterruptedThenClose,
    Stop,
    Deadline,
    Eof,
    ReadError,
}

struct TerminalStdout {
    error: bool,
    cleanup: Option<Pause>,
}

impl io::Read for TerminalStdout {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        if self.error {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(0)
        }
    }
}

impl Drop for TerminalStdout {
    fn drop(&mut self) {
        pause(self.cleanup.take());
    }
}

struct PartialPipe {
    calls: Vec<usize>,
    close: Option<(PictureGrant, bool)>,
}

impl Write for PartialPipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.calls.push(bytes.len());
        if self.calls.len() == 1 {
            if let Some((grant, interrupted)) = self.close.take() {
                grant.close();
                if interrupted {
                    return Err(io::ErrorKind::Interrupted.into());
                }
            }
            Ok(1)
        } else {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "keeps both pump barriers and the lease assertions together"
)]
fn pictured_stdin_distinguishes_no_write_from_a_partial_first_chunk() {
    for fence in [
        Fence::None,
        Fence::PlainLease,
        Fence::GrantClosed,
        Fence::PartialThenClose,
        Fence::InterruptedThenClose,
        Fence::Stop,
        Fence::Deadline,
        Fence::Eof,
        Fence::ReadError,
    ] {
        let (start, launch) = admit(question(Duration::from_secs(60))).expect("launch");
        let (inputs, mut settled) = tokio::sync::mpsc::unbounded_channel();
        let id = LeaseId {
            key: SendKey::Build(BuildKey {
                run: RunId(1),
                round: 1,
                attempt: 1,
            }),
            send: 1,
        };
        let picture = PictureGrant::open_for_tests();
        launch
            .hold_send(
                SendLease::new(id, inputs)
                    .with_picture((fence != Fence::PlainLease).then(|| picture.clone())),
            )
            .expect("held");
        let (sent, mut first) = tokio::sync::oneshot::channel();
        let until = if fence == Fence::Deadline {
            Instant::now()
        } else {
            far()
        };
        for (len, ack) in [(CHUNK, Some(sent)), (2, None)] {
            start
                .round_stdin
                .try_send(Input::Picture(super::PictureChunk {
                    bytes: zeroize::Zeroizing::new(vec![b'p'; len]),
                    until,
                    first: ack,
                }))
                .expect("queued");
        }
        let (paused, gate) = barrier();
        let super::Start { stdin, control, .. } = start;
        let mut pipe = PartialPipe {
            calls: Vec::new(),
            close: matches!(fence, Fence::PartialThenClose | Fence::InterruptedThenClose)
                .then(|| (picture.clone(), fence == Fence::InterruptedThenClose)),
        };
        std::thread::scope(|scope| {
            let control = &control;
            let pipe = &mut pipe;
            let wrote = scope.spawn(move || {
                write_input(
                    pipe,
                    stdin,
                    control,
                    Stdin {
                        admit: Some(paused),
                        ..Stdin::default()
                    },
                );
            });
            let stdout = matches!(fence, Fence::Eof | Fence::ReadError).then(|| {
                let (pause_cleanup, at_cleanup) = barrier();
                let reader = scope.spawn(move || {
                    let (tx, _rx) = tokio::sync::mpsc::channel(1);
                    let pipe = TerminalStdout {
                        error: fence == Fence::ReadError,
                        cleanup: Some(pause_cleanup),
                    };
                    super::read_output(pipe, &tx, control);
                });
                let reached = at_cleanup.reached_within(WAIT);
                (at_cleanup, reader, reached)
            });
            let reached = gate.reached_within(WAIT);
            if reached {
                match fence {
                    Fence::GrantClosed => picture.close(),
                    Fence::Stop => {
                        let _ = launch.lease().revoke();
                    }
                    _ => {}
                }
            }
            gate.release();
            assert!(reached, "pump took the chunk before any write");
            wrote.join().expect("pump ended");
            if let Some((cleanup, reader, reached)) = stdout {
                cleanup.release();
                reader.join().expect("reader ended");
                assert!(reached, "reader observed the end before stdin ran");
            }
        });
        let expected_writes: &[usize] = match fence {
            Fence::None => &[CHUNK, CHUNK - 1],
            Fence::PartialThenClose | Fence::InterruptedThenClose => &[CHUNK],
            _ => &[],
        };
        assert_eq!(pipe.calls, expected_writes, "{fence:?}");
        let expected = match fence {
            Fence::Stop => Err(tokio::sync::oneshot::error::TryRecvError::Closed),
            Fence::Deadline => Ok(Err(StdinRefused::Deadline)),
            _ => Ok(Err(StdinRefused::Revoked)),
        };
        assert_eq!(first.try_recv(), expected);
        assert!(settled.try_recv().is_err(), "pump does not settle");
        drop(control.seal_send());
        assert_eq!(
            settled.try_recv().expect("settled"),
            if expected_writes.is_empty() {
                CoordinatorInput::SendUnsent { lease: id }
            } else {
                CoordinatorInput::SendSettled { lease: id }
            },
            "{fence:?}",
        );
    }
}

/// A text send with words sent on says so as the pump admits the first of its seed, while the process
/// still runs, and settles as written; one whose launch was revoked first settles as unsent, and so
/// does one with only a control line admitted. One with a grant of its own isn't marked by text.
/// Mutations: never mark the seed; mark it before it's admitted; mark a control line.
#[test]
fn a_text_send_says_whether_any_of_it_was_admitted() {
    let seed = || Input::Seed(b"hi".to_vec());
    let line = || Input::Chunk(b"hi".to_vec());
    let cases: [(fn() -> Input, _, _, _); 4] = [
        (seed, false, false, true),
        (seed, true, false, false),
        (seed, false, true, false),
        (line, false, false, false),
    ];
    for (input, revoked, granted, written) in cases {
        let (start, launch) = admit(question(Duration::from_secs(60))).expect("launch");
        let (inputs, mut settled) = tokio::sync::mpsc::unbounded_channel();
        let id = LeaseId {
            key: SendKey::Build(BuildKey {
                run: RunId(1),
                round: 1,
                attempt: 1,
            }),
            send: 1,
        };
        launch
            .hold_send(
                SendLease::new(id, inputs)
                    .with_picture(granted.then(PictureGrant::open_for_tests))
                    .with_words(true),
            )
            .expect("held");
        start.round_stdin.try_send(input()).expect("queued");
        start.round_stdin.try_send(Input::End).expect("queued");
        if revoked {
            let _ = launch.lease().revoke();
        }
        let super::Start { stdin, control, .. } = start;
        let mut pipe = Vec::new();
        write_input(&mut pipe, stdin, &control, Stdin::default());
        assert_eq!(pipe.is_empty(), revoked);
        let wrote = CoordinatorInput::SendWrote { lease: id };
        assert_eq!(settled.try_recv().ok(), written.then_some(wrote));
        drop(control.seal_send());
        let expected = if written {
            CoordinatorInput::SendSettled { lease: id }
        } else {
            CoordinatorInput::SendUnsent { lease: id }
        };
        let case = format!("{:?} {revoked} {granted}", input());
        assert_eq!(settled.try_recv(), Ok(expected), "{case}");
    }
}

/// A pipe that takes two lines, and whose second write returns only once it's let go.
struct SlowPipe {
    taken: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    writes: usize,
    go: std::sync::mpsc::Receiver<()>,
}

impl Write for SlowPipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.writes += 1;
        self.taken.lock().expect("pipe").extend_from_slice(bytes);
        if self.writes == 2 {
            self.go.recv_timeout(WAIT).ok();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// How often the coordinator marks words sent on as the cloud's when their round, on a synthetic
/// Claude Code, answers its control requests before it reads them, starts, and ends with `last`. Both
/// control lines are let through under the held send; the seed only when `seeded`, before the start.
/// A `stuck` teardown can't be confirmed, so it gives the send up with no receipt.
#[expect(clippy::too_many_lines, reason = "one round, told from start to end")]
#[expect(clippy::fn_params_excessive_bools, reason = "the test's own table")]
async fn marks_of_a_round(last: Option<&str>, seeded: bool, stuck: bool) -> usize {
    use std::sync::Arc;

    use kumochi_protocol::message::{ClaudeVersion, ThreadId};
    use tokio::sync::mpsc;
    use tokio::time::timeout;
    use zeroize::Zeroizing;

    use super::{Pipes, SendSlot, Start};
    use crate::coordinator::{Effect, StoreOp};
    use crate::engines::claude_code::launch::{
        Attempt, ClaudeQuestion, Clock, LaunchSnapshot, Offer, Report,
    };
    use crate::engines::{self, Answer, Asks, Engine as _, RunRequest, SendGate};

    const FACTS: &str = include_str!("../../../../fixtures/claude-code/facts.jsonl");
    const TEXT: &str = include_str!("../../../../fixtures/claude-code/text.jsonl");
    let line = |text: &str| Zeroizing::new(format!("{text}\n").into_bytes());
    let marked = |effects: Vec<Effect>| {
        let reached =
            |effect: &&Effect| matches!(effect, Effect::Store(StoreOp::ReachedCloud { .. }));
        effects.iter().filter(reached).count()
    };

    let (mut core, key) = crate::coordinator::sent_on_built();
    let SendKey::Build(build) = key else {
        panic!("a build")
    };
    let (start, launch) = admit(question(Duration::from_secs(60))).expect("launch");
    let id = launch.id();
    let Start {
        stdin,
        round_stdin,
        started,
        control,
        ..
    } = start;
    let (out, stdout) = mpsc::channel(16);
    let pipes = Pipes {
        stdin: Some(round_stdin),
        control: Arc::clone(&control),
        stdout,
    };
    assert!(started.send(Ok(pipes)).is_ok());
    let mut facts = FACTS.lines();
    for (from, to) in [("p0-init", "k-initialize"), ("p0-mcp", "k-mcp-status")] {
        let fact = facts.next().expect("a fact").replace(from, to);
        out.send(line(&fact)).await.expect("stdout");
    }

    let snapshot = LaunchSnapshot {
        thread: ThreadId(1),
        model: "claude-test".to_owned(),
        effort: None,
        account: 1,
        offer: Offer::Nothing,
        version: ClaudeVersion {
            major: 2,
            minor: 1,
            patch: 306,
        },
    };
    let (notes, _notes) = mpsc::unbounded_channel();
    let attempt = Attempt::new(snapshot, launch, Report::new(id, notes.clone()), None);
    let budget = Arc::new(crate::connections::model::budget::Budget::limited(None));
    let round = ClaudeQuestion::new(attempt, budget, notes, Clock::default());
    let mut request = RunRequest::for_tests(build.run, ThreadId(1), "Be brief.");
    request.key = key;
    let asks = Asks::default();
    let (inputs, mut heard) = mpsc::unbounded_channel();
    let (events_tx, mut events) = mpsc::channel(64);
    let gate = SendGate::new(key, Arc::clone(&asks), inputs.clone());
    let round = tokio::spawn(round.start(request, events_tx, gate));

    let ask = timeout(WAIT, heard.recv()).await.expect("in time");
    let granted = core.handle(ask.expect("an ask")).expect("current");
    let lease = granted.iter().find_map(|effect| match effect {
        Effect::Grant(lease) => Some(*lease),
        _ => None,
    });
    let lease = lease.expect("granted");
    let mut marks = marked(granted);
    let send = SendLease::new(lease, inputs).with_words(core.carries_words(lease));
    engines::answer(&asks, key, Answer::Grant(send));
    let holds = || matches!(*control.send.lock().expect("slot"), SendSlot::Open(Some(_)));
    timeout(WAIT, async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the launch holds the send");

    let taken = Arc::<std::sync::Mutex<Vec<u8>>>::default();
    let (go, let_go) = std::sync::mpsc::channel();
    let pipe = SlowPipe {
        taken: Arc::clone(&taken),
        writes: 0,
        go: let_go,
    };
    let pumped = Arc::clone(&control);
    let pump = std::thread::spawn(move || write_input(pipe, stdin, &pumped, Stdin::default()));
    let went = || String::from_utf8_lossy(&taken.lock().expect("pipe")).into_owned();
    if seeded {
        go.send(()).expect("the pump");
    }
    let through = if seeded { 3 } else { 2 };
    timeout(WAIT, async {
        while went().lines().count() < through {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the lines went");
    let mut init: serde_json::Value =
        serde_json::from_str(TEXT.lines().next().expect("an init")).expect("json");
    init["tools"] = serde_json::json!([]);
    out.send(line(&init.to_string())).await.expect("stdout");
    if let Some(last) = last {
        let mut result: serde_json::Value =
            serde_json::from_str(TEXT.lines().last().expect("a result")).expect("json");
        result["subtype"] = last.into();
        result["is_error"] = true.into();
        for count in result["usage"].as_object_mut().expect("usage").values_mut() {
            if count.is_number() {
                *count = 0.into();
            }
        }
        out.send(line(&result.to_string())).await.expect("stdout");
    }
    drop(out);
    let mut ended = false;
    while let Some(event) = timeout(WAIT, events.recv()).await.expect("in time") {
        ended |= matches!(event, engines::TurnEvent::Finished(_));
        let said = CoordinatorInput::Engine { key: build, event };
        marks += marked(core.handle(said).unwrap_or_default());
    }
    assert!(ended, "the round said how it ended");
    timeout(WAIT, round).await.expect("in time").expect("ran");
    assert!(control.is_revoked(), "the ended round revoked its launch");
    go.send(()).ok();
    pump.join().expect("the pump");
    assert_eq!(went().contains("Be brief."), seeded);
    assert_eq!(went().lines().count(), through);

    let held = control.seal_send().expect("a held send");
    if stuck {
        held.abandon();
    } else {
        drop(held);
    }
    while let Ok(input) = heard.try_recv() {
        marks += marked(core.handle(input).expect("its lease"));
    }
    marks
}

/// Words sent on are the cloud's once the first of the seed is let through, and only then: not for
/// the control lines let through under the same held send, nor for a start, an end of stdout or a
/// result with no usage. That holds with no receipt too, when the teardown can't be confirmed.
/// Mutations: mark them for a control line, or for what the round says.
#[tokio::test]
async fn only_the_seed_let_through_makes_a_rounds_words_the_clouds() {
    let mut wrong = Vec::new();
    for last in [None, Some("error_max_turns")] {
        for seeded in [false, true] {
            for stuck in [false, true] {
                let marks = marks_of_a_round(last, seeded, stuck).await;
                if marks != usize::from(seeded) {
                    wrong.push((last, seeded, stuck, marks));
                }
            }
        }
    }
    assert_eq!(wrong, [], "how it ended, seeded, stuck, marks");
}

/// A seed of exactly the cap reaches the child whole, in full chunks, and uses up the one seed.
#[cfg(windows)]
#[tokio::test]
async fn a_seed_of_exactly_the_cap_reaches_the_child_whole() {
    let base = Base::new("stdin-seed-cap");
    let lane = found(&base, "echo").await;
    let (mut start, mut launch) = admit(question(Duration::from_secs(60))).expect("a launch id");
    let (entries, entered) = std_mpsc::channel();
    start.hooks.entries = Some(entries);
    queue(&lane, start);
    let mut pipes = pipes(&mut launch).await;
    let mut writer = pipes.writer().expect("the writer");
    assert!(pipes.writer().is_none(), "one writer per launch");
    let mut stdout = std::mem::replace(&mut pipes.stdout, tokio::sync::mpsc::channel(1).1);
    let drained = tokio::spawn(async move {
        let mut total = 0;
        while let Some(chunk) = stdout.recv().await {
            total += chunk.len();
            if total == 16_777_216 {
                break;
            }
        }
        total
    });
    writer
        .seed(&vec![b'a'; 16_777_216], far())
        .await
        .expect("queued whole");
    assert_eq!(writer.seed(b"x", far()).await, Err(StdinRefused::Second));
    assert_eq!(
        timeout(Duration::from_secs(60), drained)
            .await
            .expect("echoed")
            .expect("the drain ends"),
        16_777_216
    );
    writer.end();
    assert_eq!(end(launch).await, Teardown::Done);
    let entered: Vec<usize> = entered.try_iter().collect();
    assert_eq!(entered, vec![65_536; 256]);
    assert_eq!(echoed(&base).iter().sum::<usize>(), 16_777_216);
}

/// One byte over the cap is refused whole, and the refusal uses up the one seed.
#[cfg(windows)]
#[tokio::test]
async fn a_seed_one_over_the_cap_queues_nothing() {
    let base = Base::new("stdin-seed-over");
    let lane = found(&base, "echo").await;
    let (mut start, mut launch) = admit(question(Duration::from_secs(20))).expect("a launch id");
    let (entries, entered) = std_mpsc::channel();
    start.hooks.entries = Some(entries);
    queue(&lane, start);
    let mut pipes = pipes(&mut launch).await;
    let mut writer = pipes.writer().expect("the writer");
    assert_eq!(
        writer.seed(&vec![b'a'; 16_777_217], far()).await,
        Err(StdinRefused::TooLarge)
    );
    assert_eq!(writer.seed(b"x", far()).await, Err(StdinRefused::Second));
    writer.end();
    assert_eq!(end(launch).await, Teardown::Done);
    assert_eq!(entered.try_iter().count(), 0);
    assert_eq!(echoed(&base), Vec::<usize>::new());
}

/// The control lines share their own 4 KiB, apart from the seed; a seed one byte over a chunk
/// goes as two.
#[cfg(windows)]
#[tokio::test]
async fn control_lines_have_their_own_cap_and_the_seed_goes_in_chunks() {
    let base = Base::new("stdin-control");
    let lane = found(&base, "echo").await;
    let (mut start, mut launch) = admit(question(Duration::from_secs(20))).expect("a launch id");
    let (entries, entered) = std_mpsc::channel();
    start.hooks.entries = Some(entries);
    queue(&lane, start);
    let mut pipes = pipes(&mut launch).await;
    let mut writer = pipes.writer().expect("the writer");
    writer.control(&[b'c'; 4000], far()).await.expect("under");
    writer
        .control(&[b'c'; 96], far())
        .await
        .expect("exactly 4,096");
    assert_eq!(
        writer.control(b"c", far()).await,
        Err(StdinRefused::TooLarge)
    );
    writer
        .seed(&vec![b's'; 65_537], far())
        .await
        .expect("queued");
    let mut seen = Vec::new();
    while seen.len() < 4 {
        seen.push(entered.recv_timeout(WAIT).expect("admitted"));
    }
    assert_eq!(seen, [4000, 96, 65_536, 1]);
    writer.end();
    assert_eq!(end(launch).await, Teardown::Done);

    let (start, mut launch) = admit(question(Duration::from_secs(20))).expect("a launch id");
    queue(&lane, start);
    let mut second = super::tests::pipes(&mut launch).await;
    let mut writer = second.writer().expect("the writer");
    assert_eq!(
        writer.control(&[b'c'; 4097], far()).await,
        Err(StdinRefused::TooLarge)
    );
    writer.end();
    assert_eq!(end(launch).await, Teardown::Done);
}

/// A deaf child: the writer waits for room and sees each end of its wait. Dropped while it
/// waits it queues nothing more, its deadline gives `Deadline`, and a revocation gives
/// `Revoked` once the pump lets go. A control wait that ends any of these ways charges none of
/// the control allowance, so a whole-allowance control is still taken after each.
#[cfg(windows)]
#[tokio::test]
async fn a_full_stdin_wait_ends_on_drop_deadline_and_revocation() {
    let base = Base::new("stdin-full");
    let lane = found(&base, "deaf").await;
    let (mut start, mut launch) = admit(question(Duration::from_secs(20))).expect("a launch id");
    let (paused, write) = barrier();
    let (entries, entered) = std_mpsc::channel();
    start.hooks.write = Some(paused);
    start.hooks.entries = Some(entries);
    queue(&lane, start);
    let mut pipes = pipes(&mut launch).await;
    let mut writer = pipes.writer().expect("the writer");
    let seed = vec![b's'; 6 * 65_536];
    assert!(
        timeout(Duration::from_millis(500), writer.seed(&seed, far()))
            .await
            .is_err(),
        "the sixth chunk waits"
    );
    assert!(write.reached_within(WAIT), "the first chunk was admitted");
    assert_eq!(writer.seed(b"x", far()).await, Err(StdinRefused::Second));
    let whole = [b'c'; MAX_CONTROL];
    let soon = Instant::now() + Duration::from_millis(300);
    assert_eq!(
        writer.control(&whole, soon).await,
        Err(StdinRefused::Deadline)
    );
    assert!(
        timeout(Duration::from_millis(300), writer.control(&whole, far()))
            .await
            .is_err(),
        "dropped while it waits"
    );
    let waiting = tokio::spawn(async move { writer.control(&whole, far()).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(launch.lease().revoke(), Revoked::WriteInFlight);
    write.release();
    assert_eq!(end(launch).await, Teardown::Done);
    assert_eq!(
        timeout(WAIT, waiting).await.expect("ends").expect("joined"),
        Err(StdinRefused::Revoked)
    );
    assert_eq!(entered.try_iter().collect::<Vec<_>>(), [65_536]);
}

/// T15, S4's Idle half: once `revoke()` returns `Idle`, a chunk the pump took just before it
/// never enters a write, while the teardown is held at the job and after.
#[cfg(windows)]
#[tokio::test]
async fn after_an_idle_revocation_no_write_is_entered() {
    let base = Base::new("stdin-idle");
    let lane = found(&base, "echo").await;
    let (mut start, mut launch) = admit(question(Duration::from_secs(20))).expect("a launch id");
    let (held, termination) = barrier();
    let (taken, at_admission) = barrier();
    let (entries, entered) = std_mpsc::channel();
    start.hooks.terminate = Some(held);
    start.hooks.admit = Some(taken);
    start.hooks.entries = Some(entries);
    queue(&lane, start);
    let pipes = pipes(&mut launch).await;
    pipes
        .raw()
        .try_send(Input::Chunk(vec![b'a'; 10]))
        .expect("room");
    assert!(at_admission.reached_within(WAIT), "taken, not yet admitted");
    assert_eq!(launch.lease().revoke(), Revoked::Idle);
    at_admission.release();
    let teardown = tokio::spawn(end(launch));
    // Waited off this runtime, which serves the listener the teardown aborts first.
    let termination = tokio::task::spawn_blocking(move || {
        assert!(termination.reached_within(WAIT), "held at the job");
        termination
    })
    .await
    .expect("the wait");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(entered.try_iter().count(), 0, "while held");
    termination.release();
    assert_eq!(teardown.await.expect("ends"), Teardown::Done);
    assert_eq!(entered.try_iter().count(), 0, "after");
    assert_eq!(echoed(&base), Vec::<usize>::new());
}

/// §1: the id, deadline, binding and gate are the launch's own from admission, the same ones the
/// worker and the listener use.
#[cfg(windows)]
#[tokio::test]
async fn a_launch_carries_its_id_deadline_binding_and_gate_from_admission() {
    let base = Base::new("launch-handles");
    let lane = found(&base, "echo").await;
    let (mut start, mut launch) = admit(question(Duration::from_secs(20))).expect("a launch id");
    assert_eq!(launch.deadline(), start.deadline);
    launch
        .binding()
        .bind(Some((
            crate::coordinator::BuildKey {
                run: RunId(7),
                round: 1,
                attempt: 1,
            },
            launch.deadline().into(),
        )))
        .expect("unbound");
    assert!(start.binding.bind(None).is_err(), "one binding");
    launch.gate().pass();
    assert!(start.control.gate.may_call(), "one gate");
    let (ids, id) = std_mpsc::channel();
    start.hooks.id = Some(ids);
    queue(&lane, start);
    let _pipes = pipes(&mut launch).await;
    assert_eq!(id.recv_timeout(WAIT).expect("drawn"), launch.id());
    assert_eq!(launch.lease().revoke(), Revoked::Idle);
    assert_eq!(end(launch).await, Teardown::Done);
}

/// A seed whose deadline has passed queues nothing, even with room on stdin.
#[cfg(windows)]
#[tokio::test]
async fn a_seed_past_its_deadline_queues_nothing_with_room() {
    let base = Base::new("stdin-seed-late");
    let lane = found(&base, "echo").await;
    let (mut start, mut launch) = admit(question(Duration::from_secs(20))).expect("a launch id");
    let (entries, entered) = std_mpsc::channel();
    start.hooks.entries = Some(entries);
    queue(&lane, start);
    let mut pipes = pipes(&mut launch).await;
    let mut writer = pipes.writer().expect("the writer");
    assert_eq!(
        writer.seed(b"x", Instant::now()).await,
        Err(StdinRefused::Deadline)
    );
    writer.end();
    assert_eq!(end(launch).await, Teardown::Done);
    assert_eq!(entered.try_iter().count(), 0);
    assert_eq!(echoed(&base), Vec::<usize>::new());
}

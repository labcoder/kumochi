//! An attached image's upload through a served pair: the turn refused in its place while
//! dormant, an open upload zeroed at its deadline and when the pair ends, an admitted turn
//! reaching its model, and a stop during the pair's grace cancelling its send.

use std::time::Duration;

use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::message::{
    ConnectionKind, ControlToShell, DataToBrain, DataToShell, IMAGE_UPLOAD_TIME, ImageBytes,
    MAX_IMAGE_CHUNK, ModelSlug, ScreenChoice, ScreenRecipient,
};
use tokio::io::AsyncWriteExt as _;
use tokio::time::timeout;
use zeroize::Zeroizing;

use super::{Shell, duplex};
use crate::coordinator::ImageFrame;
use crate::runtime::Ended;
use crate::tap::Tap;
use crate::test_support::{self, Captured, Scratch};

async fn send<S: tokio::io::AsyncRead + tokio::io::AsyncWrite>(
    shell: &mut Shell<S>,
    messages: impl IntoIterator<Item = DataToBrain>,
) {
    for message in messages {
        let frame = frame::encode(&message, Pipe::Data).expect("encodes");
        shell.data_out.write_all(&frame).await.expect("sent");
    }
}

/// Turn 2's upload begun and half sent: a JPEG's first two of four bytes.
fn half_upload() -> [DataToBrain; 2] {
    [
        DataToBrain::ImageBegin {
            turn: 2,
            lens: vec![4],
        },
        DataToBrain::ImageChunk {
            turn: 2,
            bytes: ImageBytes(Zeroizing::new(vec![0xFF, 0xD8])),
        },
    ]
}

/// While attached images are dormant, an attached submit is refused in its place and its
/// upload's frames, one past its length among them, are dropped without ending the pair.
/// Mutation: the loop drops an attached turn.
#[tokio::test]
async fn a_dormant_attached_turn_is_refused_in_its_place() {
    let scratch = Scratch::new("attached-dormant");
    let mut brain = test_support::brain(&scratch, "0 text a");
    brain.holds.refuse_images();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        assert_eq!(shell.scenes().await, []);
        let image = vec![0xFF, 0xD8, 0xFF, 0x00, 0xFF, 0xD9];
        let chunk = || DataToBrain::ImageChunk {
            turn: 1,
            bytes: ImageBytes(Zeroizing::new(image.clone())),
        };
        let submit = DataToBrain::TextSubmit {
            turn: 1,
            screen: ScreenChoice::Attached(ScreenRecipient {
                connection: ConnectionKind::ChatGpt,
                slug: ModelSlug::new("synthetic-model").expect("a slug"),
            }),
            thread: None,
            text: "look".into(),
        };
        let begin = DataToBrain::ImageBegin {
            turn: 1,
            lens: vec![6],
        };
        send(&mut shell, [begin, chunk(), chunk(), submit]).await;
        assert_eq!(
            shell.control().await,
            Some(ControlToShell::TurnRefused {
                turn: 1,
                thread: None,
                reason: None,
            })
        );
        drop(shell);
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
}

/// An open upload the shell leaves waiting is zeroed at its deadline, while no frame arrives.
/// Mutation: the core's deadline arm doesn't expire the upload.
#[tokio::test(start_paused = true)]
async fn an_upload_left_waiting_is_zeroed_at_its_deadline() {
    let captured = Captured::default();
    let _logging = captured.install();
    let scratch = Scratch::new("attached-deadline");
    let mut brain = test_support::brain(&scratch, "0 text a");
    brain.holds.attach_images();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        assert_eq!(shell.scenes().await, []);
        send(&mut shell, half_upload()).await;
        let wait = IMAGE_UPLOAD_TIME + Duration::from_secs(1);
        assert!(
            timeout(wait, shell.control()).await.is_err(),
            "nothing to say"
        );
        assert!(captured.text().contains("an image upload ran out of time"));
        drop(shell);
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
}

/// The pair's end zeroes both an arriving upload and a held image, before the loss's grace.
/// Mutation: losing the pair keeps the slot.
#[tokio::test]
async fn the_pairs_end_zeroes_its_upload_and_held_image() {
    let scratch = Scratch::new("attached-lost");
    let mut brain = test_support::brain(&scratch, "0 text a");
    brain.holds.attach_images();
    let image = test_support::sealed_jpeg(8, 8);
    let now = tokio::time::Instant::now();
    let len = u32::try_from(image.len()).unwrap();
    for (turn, whole) in [(1, true), (2, false)] {
        let uploads = brain.holds.uploads();
        let mut slot = uploads.lock();
        slot.frame(
            ImageFrame::Begin {
                turn,
                lens: vec![len],
            },
            now,
        )
        .unwrap();
        let bytes = ImageBytes(Zeroizing::new(image.clone()));
        slot.frame(ImageFrame::Chunk { turn, bytes }, now).unwrap();
        if whole {
            slot.submit(turn, ConnectionKind::ChatGpt, now).unwrap();
            assert_eq!(slot.holds(), Some(1));
        } else {
            assert!(slot.deadline().is_some());
        }
        drop(slot);
        brain.holds.lost();
        let slot = uploads.lock();
        assert_eq!((slot.holds(), slot.deadline()), (None, None));
    }
    brain.close().await;
}

const SOL: &str = "gpt-6-sol";

/// A brain whose default model, `gpt-6-sol` on `ChatGPT`, takes images, with attached images
/// switched on, playing `engine`.
fn seeing(scratch: &Scratch, engine: impl crate::engines::Engine + 'static) -> super::Brain {
    let mut brain = test_support::brain(scratch, "0 text a");
    crate::runtime::hold::tests::screen_hold::image_recipients(&mut brain);
    brain.fixture.as_mut().unwrap().images = Some(vec![ModelSlug::new(SOL).unwrap()]);
    brain.holds.attach_images();
    brain.engine = Box::new(engine);
    brain
}

/// Turn 1's whole upload of `images`, then its attached submit for `gpt-6-sol`.
fn attached_turn(images: &[&[u8]]) -> Vec<DataToBrain> {
    let lens = images
        .iter()
        .map(|image| u32::try_from(image.len()).unwrap());
    let mut frames = vec![DataToBrain::ImageBegin {
        turn: 1,
        lens: lens.collect(),
    }];
    frames.extend(
        (images.iter())
            .flat_map(|image| image.chunks(MAX_IMAGE_CHUNK))
            .map(|part| DataToBrain::ImageChunk {
                turn: 1,
                bytes: ImageBytes(Zeroizing::new(part.to_vec())),
            }),
    );
    frames.push(DataToBrain::TextSubmit {
        turn: 1,
        screen: ScreenChoice::Attached(ScreenRecipient {
            connection: ConnectionKind::ChatGpt,
            slug: ModelSlug::new(SOL).unwrap(),
        }),
        thread: None,
        text: "what is this".into(),
    });
    frames
}

/// Reads until the next run ends.
async fn run_ends<S: tokio::io::AsyncRead + tokio::io::AsyncWrite>(shell: &mut Shell<S>) {
    let ends = async {
        let (run, _) = shell.state().await;
        loop {
            match shell.data().await {
                DataToShell::RunEnd { run: ended } if ended == run => break,
                DataToShell::AssistantText { delta, .. } => {
                    shell.credit(delta.len() + 64).await;
                }
                _ => {}
            }
        }
    };
    timeout(Duration::from_secs(30), ends)
        .await
        .expect("the run ends");
}

/// The app named before an attached turn's submit, after its upload, waits out the image's read and
/// is stored with the task. Mutation: drop the name of a turn that waits for its picture.
#[tokio::test]
async fn an_attached_turn_keeps_the_app_named_for_its_task() {
    let scratch = Scratch::new("attached-app");
    let (seen, _requests) = tokio::sync::mpsc::unbounded_channel();
    let mut brain = seeing(&scratch, super::holds::Requested(seen));
    let mut frames = attached_turn(&[&test_support::sealed_jpeg(40, 30)]);
    let named = DataToBrain::TaskApp {
        turn: 1,
        app: kumochi_protocol::message::AppName::new("Notes").expect("a name"),
    };
    frames.insert(frames.len() - 1, named);
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        assert_eq!(shell.scenes().await, []);
        send(&mut shell, frames).await;
        run_ends(&mut shell).await;
        let task = shell.thread.expect("the new task").0;
        assert_eq!(super::linked_app(&scratch, task).as_deref(), Some("Notes"));
        drop(shell);
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
}

/// An attached turn through a served pair reaches its model: the request goes to the model the
/// shell showed, with the uploaded images in order and their own line, never the screenshot's.
/// Mutations: the loop stops taking the attached read's answer; the run gets only the first image.
#[tokio::test]
async fn an_attached_turn_reaches_its_model_with_its_images() {
    use crate::context::{InputItem, Role};
    let scratch = Scratch::new("attached-served");
    let (seen, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let mut brain = seeing(&scratch, super::holds::Requested(seen));
    let sizes = [[40, 30], [24, 56], [8, 16], [16, 8], [32, 32]];
    let images = sizes.map(|[w, h]| test_support::sealed_jpeg(w, h));
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        assert_eq!(shell.scenes().await, []);
        send(
            &mut shell,
            attached_turn(&images.each_ref().map(Vec::as_slice)),
        )
        .await;
        run_ends(&mut shell).await;
        drop(shell);
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    let request = requests.try_recv().expect("the request");
    assert!(requests.is_empty());
    let choice = request.request.choice.as_ref().expect("a model");
    assert_eq!(
        (choice.connection, choice.model.as_str()),
        (ConnectionKind::ChatGpt, SOL)
    );
    let got: Vec<_> = request
        .request
        .input
        .iter()
        .filter_map(|item| match item {
            InputItem::Image(jpeg) => jpeg.capture(),
            _ => None,
        })
        .collect();
    let whole: Vec<_> = images.iter().map(Vec::as_slice).zip(sizes).collect();
    assert_eq!(got, whole);
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("count", images.len());
    let line = crate::context::localized_line("images-attached", Some(&args)).unwrap();
    let lines: Vec<_> = request
        .request
        .input
        .iter()
        .filter_map(|item| match item {
            InputItem::Message {
                role: Role::Developer,
                text,
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(lines.contains(&line.as_str()), "{lines:?}");
    assert!(
        !lines
            .iter()
            .any(|text| text.contains("screenshot of the user's screen")),
        "{lines:?}"
    );
    brain.close().await;
}

/// Reports when dropped.
struct Dropped(tokio::sync::mpsc::UnboundedSender<()>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.send(()).ok();
    }
}

/// An engine whose round is granted its send, reports it, and then holds before its first
/// write until the round is dropped, which it reports too.
struct HeldWriter {
    granted: tokio::sync::mpsc::UnboundedSender<()>,
    dropped: tokio::sync::mpsc::UnboundedSender<()>,
}

impl std::fmt::Debug for HeldWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeldWriter")
    }
}

impl crate::engines::Engine for HeldWriter {
    fn start(
        &self,
        _request: crate::engines::RunRequest,
        events: tokio::sync::mpsc::Sender<crate::engines::TurnEvent>,
        gate: crate::engines::SendGate,
    ) -> crate::engines::Round {
        let granted = self.granted.clone();
        let dropped = Dropped(self.dropped.clone());
        Box::pin(async move {
            let _held = (dropped, events);
            let crate::engines::Answer::Grant(_lease) = gate.ask().await else {
                return;
            };
            granted.send(()).ok();
            std::future::pending::<()>().await;
        })
    }
}

/// A stop the shell sent as its data pipe ended, read by the control leg during the pair's
/// grace, cancels the attached run's granted send before its first write, before the grace runs
/// out. Time is paused from the grant, so the grace can't run out unseen: the drop must come
/// before the clock reaches the server's own grace deadline. Mutation: the grace's control path
/// ignores `CancelPictured`, so the send waits for the pair's loss.
#[tokio::test]
async fn a_stop_during_the_grace_cancels_a_granted_send_before_its_first_write() {
    let scratch = Scratch::new("attached-served-grace");
    let (granted, mut grant) = tokio::sync::mpsc::unbounded_channel();
    let (dropped, mut cancelled) = tokio::sync::mpsc::unbounded_channel();
    let mut brain = seeing(&scratch, HeldWriter { granted, dropped });
    let mut observed = brain.observe();
    let ((control, data), mut shell) = duplex();
    let mut tap = Tap::from_env();
    let client = async {
        assert_eq!(shell.scenes().await, []);
        send(
            &mut shell,
            attached_turn(&[&test_support::sealed_jpeg(8, 8)]),
        )
        .await;
        let granted = async {
            loop {
                tokio::select! {
                    biased;
                    granted = grant.recv() => break granted.expect("the send is granted"),
                    _ = shell.data() => {}
                }
            }
        };
        timeout(Duration::from_secs(30), granted)
            .await
            .expect("granted in time");
        tokio::time::pause();
        assert!(cancelled.try_recv().is_err(), "held before its first write");
        let super::Shell {
            mut control_out,
            control_in,
            data_in,
            data_out,
            ..
        } = shell;
        drop((data_in, data_out));
        let grace = async { while observed.recv().await != Some(crate::runtime::Seen::Grace) {} };
        timeout(Duration::from_secs(1), grace)
            .await
            .expect("in grace at once");
        // With time paused since the grant, this is the server's own grace deadline.
        let grace_ends = tokio::time::Instant::now() + super::super::QUIT_GRACE;
        let stop = kumochi_protocol::message::ControlToBrain::CancelPictured { through: 1 };
        let frame = frame::encode(&stop, Pipe::Control).expect("encodes");
        control_out.write_all(&frame).await.expect("sent");
        tokio::time::timeout_at(grace_ends, cancelled.recv())
            .await
            .expect("cancelled within the grace")
            .expect("the round reports its drop");
        assert!(tokio::time::Instant::now() < grace_ends);
        drop((control_in, control_out));
    };
    let (ended, ()) = tokio::join!(brain.serve(control, data, &mut tap), client);
    assert_eq!(ended, Ended::Lost);
    brain.close().await;
}

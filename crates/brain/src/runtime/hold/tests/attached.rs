//! An attached turn through the brain: its upload's slot under a stop, its thread's read pinning
//! the recipient the shell showed, its image moved to its run, and each refusal in its place.

use kumochi_protocol::message::{ConnectionKind, ErrorKey, ModelSlug, ScreenRecipient};

use super::*;
use crate::context::Screen;
use crate::coordinator::{AttachedTurn, ImageFrame, NoImage, TypedKey, TypedSnapshot};
use crate::test_support::sealed_jpeg;

/// A brain whose default model, `gpt-6-sol`, takes images and whose `gpt-6.1-sol` doesn't, with
/// attached images switched on, and a link whose shell output the test owns.
struct Desk {
    brain: Brain,
    out: mpsc::Sender<Vec<u8>>,
    _output: mpsc::Receiver<Vec<u8>>,
    queue: RefCell<DataQueue>,
    ready: Notify,
    tap: Tap,
}

impl Desk {
    fn new(scratch: &Scratch) -> Self {
        let mut brain = test_support::brain(scratch, "0 text selected answer");
        let (sol, _) = screen_hold::image_recipients(&mut brain);
        let Availability::Ready(mut ready) = brain
            .coordinator
            .availability_of(ConnectionKind::ChatGpt)
            .clone()
        else {
            panic!("ChatGPT is signed in");
        };
        ready.images = Some(vec![sol.model]);
        let images = Input::Engines(ConnectionKind::ChatGpt, Availability::Ready(ready));
        brain.coordinator.handle(images).unwrap();
        brain.holds.attach_images();
        let (out, output) = mpsc::channel(64);
        Self {
            brain,
            out,
            _output: output,
            queue: RefCell::new(DataQueue::new(crate::runtime::window())),
            ready: Notify::new(),
            tap: Tap::from_env(),
        }
    }

    /// Turn `turn`'s image of `size`, uploaded whole and held, as its data reader would.
    fn upload(&mut self, turn: u32, size: [u32; 2]) {
        self.uploads(turn, size).unwrap();
    }

    /// Turn `turn`'s whole upload of `size`, then its submit: whether it's held.
    fn uploads(&mut self, turn: u32, size: [u32; 2]) -> Result<(), NoImage> {
        let image = sealed_jpeg(size[0], size[1]);
        let now = tokio::time::Instant::now();
        let len = u32::try_from(image.len()).unwrap();
        let mut uploads = self.brain.holds.uploads.lock();
        uploads
            .frame(
                ImageFrame::Begin {
                    turn,
                    lens: vec![len],
                },
                now,
            )
            .unwrap();
        let bytes = kumochi_protocol::message::ImageBytes(zeroize::Zeroizing::new(image));
        uploads
            .frame(ImageFrame::Chunk { turn, bytes }, now)
            .unwrap();
        uploads.submit(turn, ConnectionKind::ChatGpt, now)
    }

    /// Another sign-in on `ChatGPT` offering the very same models.
    fn signs_in_anew(&mut self) {
        let kind = ConnectionKind::ChatGpt;
        let Availability::Ready(mut ready) = self.brain.coordinator.availability_of(kind).clone()
        else {
            panic!("ChatGPT is signed in");
        };
        ready.connection.0 += 1;
        let anew = Input::Engines(kind, Availability::Ready(ready));
        self.brain.coordinator.handle(anew).unwrap();
    }

    /// Takes back turn `turn`, as the shell does ahead of an account change.
    fn takes_back(&mut self, turn: u32) {
        let mut link = Link::new(&self.out, &self.queue, &self.ready, &mut self.tap);
        let withdraw = ControlToBrain::WithdrawAttached { turn };
        assert!(!self.brain.hold_control(&withdraw, &mut link).unwrap());
    }

    /// Attached turn `turn` on its way to a send: the run its image started.
    fn runs(&mut self, turn: u32) -> Option<kumochi_protocol::message::RunId> {
        self.upload(turn, [8, 8]);
        assert_eq!(self.turn(turn, SOL, Ok(())), None);
        let on_sol = Some(choice(ConnectionKind::ChatGpt, SOL));
        let picture = self.read(turn, Ok(on_sol)).expect("the picture");
        let effects = self.brain.handle(picture).expect("effects");
        let mut link = Link::new(&self.out, &self.queue, &self.ready, &mut self.tap);
        self.brain.apply(effects, Some(&mut link)).unwrap();
        let run = self.brain.coordinator.current_run();
        assert!(run.is_some());
        run
    }

    fn held(&self) -> Option<u32> {
        self.brain.holds.uploads.lock().holds()
    }

    /// Takes attached turn `turn` for `to`: what the core then handles, if anything yet.
    fn turn(&mut self, turn: u32, to: &str, image: Result<(), NoImage>) -> Option<Input> {
        self.takes(AttachedTurn {
            turn,
            thread: None,
            text: "what is this".into(),
            to: recipient(ConnectionKind::ChatGpt, to),
            sent_on: false,
            image,
        })
    }

    fn takes(&mut self, attached: AttachedTurn) -> Option<Input> {
        let mut link = Link::new(&self.out, &self.queue, &self.ready, &mut self.tap);
        self.brain.attached_turn(attached, &mut link).unwrap()
    }

    /// Answers turn `turn`'s read with its thread on `choice`, or a failed read, as the store would.
    fn read(&mut self, turn: u32, choice: Result<Option<ModelChoice>, ()>) -> Option<Input> {
        let key = TypedKey { epoch: 0, turn };
        let Some(StoreOp::ReadTyped(read)) =
            self.brain
                .coordinator
                .prepare_typed(key, None, self.brain.snapshot(Origin::Kumo))
        else {
            panic!("no typed read");
        };
        let mut snapshot: TypedSnapshot = read.snapshot;
        let result = choice.map(|choice| {
            snapshot.defaults.choice = choice;
            snapshot
        });
        assert!(self.brain.reads_attached(key));
        self.brain.attached_prepared(key, result)
    }

    fn admits_turn(&mut self) -> bool {
        let mut link = Link::new(&self.out, &self.queue, &self.ready, &mut self.tap);
        link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
        self.brain.admits_turn(&link)
    }
}

fn recipient(connection: ConnectionKind, slug: &str) -> ScreenRecipient {
    ScreenRecipient {
        connection,
        slug: ModelSlug::new(slug).unwrap(),
    }
}

fn choice(connection: ConnectionKind, slug: &str) -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new(slug).unwrap(),
        effort: kumochi_protocol::message::Effort::Low,
        connection,
    }
}

fn refused(turn: u32, reason: Option<ErrorKey>) -> Input {
    Input::TypedRefused {
        turn,
        thread: None,
        reason,
    }
}

const SOL: &str = "gpt-6-sol";

/// A read on the very model the shell showed hands the turn its image, moved out of the slot with
/// its real size, for the recipient the read pinned; later turns waited behind the read.
/// Mutation: hand over without the image, or with a stand-in size.
#[tokio::test]
async fn an_attached_turn_on_the_shown_model_gets_its_image() {
    let scratch = Scratch::new("attached-admitted");
    let mut desk = Desk::new(&scratch);
    desk.upload(1, [40, 30]);
    assert!(desk.admits_turn());
    assert_eq!(desk.turn(1, SOL, Ok(())), None);
    assert!(!desk.admits_turn(), "later turns wait behind the read");
    let Some(Input::TypedPicture(picture)) =
        desk.read(1, Ok(Some(choice(ConnectionKind::ChatGpt, SOL))))
    else {
        panic!("no picture");
    };
    assert!(desk.admits_turn());
    assert_eq!(desk.held(), None, "the image moved to its turn");
    assert_eq!(picture.picked, crate::coordinator::Picked::File);
    assert_eq!(picture.recipient.model.as_str(), SOL);
    assert_eq!(picture.recipient.route.kind, ConnectionKind::ChatGpt);
    let Screen::Images(images) = &picture.screen else {
        panic!("not an attached image: {:?}", picture.screen);
    };
    let sizes: Vec<_> = (images.iter())
        .map(|image| image.capture().map(|(_, size)| size))
        .collect();
    assert_eq!(sizes, [Some([40, 30])]);
    desk.brain.close().await;
}

/// Words for a local model sent on with an image are handed over as only that image's model's.
/// Mutation: hand them over as anyone's.
#[tokio::test]
async fn an_attached_turn_s_words_stay_only_for_the_model_they_were_sent_on_to() {
    let scratch = Scratch::new("attached-sent-on");
    let mut desk = Desk::new(&scratch);
    for (turn, sent_on) in [(1, false), (2, true)] {
        desk.upload(turn, [8, 8]);
        let to = recipient(ConnectionKind::ChatGpt, SOL);
        let attached = AttachedTurn {
            turn,
            thread: None,
            text: "what is this".into(),
            to: to.clone(),
            sent_on,
            image: Ok(()),
        };
        assert_eq!(desk.takes(attached), None);
        let on_sol = Some(choice(ConnectionKind::ChatGpt, SOL));
        let Some(Input::TypedPicture(picture)) = desk.read(turn, Ok(on_sol)) else {
            panic!("no picture");
        };
        assert_eq!(picture.sent_on, sent_on.then_some(to));
    }
    desk.brain.close().await;
}

/// Only the exact kind and slug the shell showed pass: each differing alone refuses the turn as
/// changed, as does a thread with no choice, and a model that can't take images is refused as
/// such. Each refusal zeroes the image. Mutations: drop either comparison, fall back to the default
/// on no choice, skip the capability check.
#[tokio::test]
async fn an_attached_turn_goes_only_to_the_model_the_shell_showed() {
    let scratch = Scratch::new("attached-pinned");
    let mut desk = Desk::new(&scratch);
    let cases = [
        (
            Some(choice(ConnectionKind::ChatGpt, "gpt-6.1-sol")),
            SOL,
            ErrorKey::ImageModelChanged,
        ),
        (
            Some(choice(ConnectionKind::AnthropicKey, SOL)),
            SOL,
            ErrorKey::ImageModelChanged,
        ),
        (None, SOL, ErrorKey::ImageModelChanged),
        (
            Some(choice(ConnectionKind::ChatGpt, "gpt-6.1-sol")),
            "gpt-6.1-sol",
            ErrorKey::ImageModelCantSee,
        ),
    ];
    for (turn, (read, shown, reason)) in (1..).zip(cases) {
        desk.upload(turn, [8, 8]);
        assert_eq!(desk.turn(turn, shown, Ok(())), None);
        assert_eq!(desk.read(turn, Ok(read)), Some(refused(turn, Some(reason))));
        assert_eq!(desk.held(), None, "case {turn} zeroed its image");
    }
    desk.brain.close().await;
}

/// A failed read refuses the turn as unavailable, and a turn whose upload wasn't held is refused
/// before any read with its upload's reason. Mutation: map a failed read to no reason.
#[tokio::test]
async fn an_attached_turn_without_a_read_or_an_image_is_refused_in_its_place() {
    let scratch = Scratch::new("attached-unread");
    let mut desk = Desk::new(&scratch);
    desk.upload(1, [8, 8]);
    assert_eq!(desk.turn(1, SOL, Ok(())), None);
    assert_eq!(
        desk.read(1, Err(())),
        Some(refused(1, Some(ErrorKey::ImageUnavailable)))
    );
    assert_eq!(desk.held(), None);
    for (turn, no, reason) in [
        (2, NoImage::Missing, Some(ErrorKey::ImageUnreadable)),
        (3, NoImage::Busy, Some(ErrorKey::ImageBusy)),
        (4, NoImage::Unfit, Some(ErrorKey::ImageUnreadable)),
        (5, NoImage::Dormant, None),
    ] {
        assert_eq!(desk.turn(turn, SOL, Err(no)), Some(refused(turn, reason)));
        assert!(desk.admits_turn(), "no read waits");
    }
    desk.brain.close().await;
}

/// A stop while the read is out drops the image at once, and the read's late answer refuses the
/// turn in its place with no reason. A read answer for another pair's turn takes nothing.
/// Mutations: drop the slot's stop; let the read take a stopped turn.
#[tokio::test]
async fn a_stop_during_the_read_drops_the_image_before_the_answer() {
    let scratch = Scratch::new("attached-stopped");
    let mut desk = Desk::new(&scratch);
    desk.upload(1, [8, 8]);
    assert_eq!(desk.turn(1, SOL, Ok(())), None);
    let stale = TypedKey { epoch: 9, turn: 1 };
    assert!(!desk.brain.reads_attached(stale));
    assert_eq!(desk.brain.attached_prepared(stale, Err(())), None);
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    let cancel = ControlToBrain::CancelPictured { through: 1 };
    assert!(!desk.brain.hold_control(&cancel, &mut link).unwrap());
    drop(link);
    assert_eq!(desk.held(), None, "dropped at the stop");
    assert_eq!(
        desk.read(1, Ok(Some(choice(ConnectionKind::ChatGpt, SOL)))),
        Some(refused(1, None))
    );
    desk.brain.close().await;
}

/// Stopping an attached turn after its run started stops that run. Mutation: `typed_picture_run`
/// matches typed screen pictures only.
#[tokio::test]
async fn stopping_an_attached_turn_stops_the_run_its_image_started() {
    let scratch = Scratch::new("attached-stop-run");
    let mut desk = Desk::new(&scratch);
    desk.upload(1, [8, 8]);
    assert_eq!(desk.turn(1, SOL, Ok(())), None);
    let picture = desk
        .read(1, Ok(Some(choice(ConnectionKind::ChatGpt, SOL))))
        .expect("the picture");
    let effects = desk.brain.handle(picture).expect("effects");
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.apply(effects, Some(&mut link)).unwrap();
    let run = desk.brain.coordinator.typed_picture_run(0, 1);
    assert!(run.is_some());
    assert_eq!(desk.brain.coordinator.current_run(), run);
    let cancel = ControlToBrain::CancelPictured { through: 1 };
    assert!(!desk.brain.hold_control(&cancel, &mut link).unwrap());
    assert_eq!(desk.brain.coordinator.current_run(), None);
    drop(link);
    desk.brain.close().await;
}

/// A stop covering an open upload's turn zeroes it, and that turn's next upload never opens.
/// Mutation: `CancelPictured` no longer stops uploads, or stops the turn before its own.
#[tokio::test]
async fn a_stop_closes_its_turns_upload_for_good() {
    let scratch = Scratch::new("attached-stop");
    let mut brain = test_support::brain(&scratch, "0 text a");
    brain.holds.attach_images();
    let (out, _output) = mpsc::channel(8);
    let queue = RefCell::new(DataQueue::new(0));
    let ready = Notify::new();
    let mut tap = Tap::from_env();
    let begin = || ImageFrame::Begin {
        turn: 2,
        lens: vec![4],
    };
    brain.image_frame(begin()).unwrap();
    brain
        .image_frame(ImageFrame::Chunk {
            turn: 2,
            bytes: kumochi_protocol::message::ImageBytes(zeroize::Zeroizing::new(vec![0xFF, 0xD8])),
        })
        .unwrap();
    assert!(brain.holds.upload_deadline().is_some());
    let mut link = Link::new(&out, &queue, &ready, &mut tap);
    let cancel = ControlToBrain::CancelPictured { through: 2 };
    assert!(!brain.hold_control(&cancel, &mut link).unwrap());
    assert_eq!(brain.holds.upload_deadline(), None);
    brain.image_frame(begin()).unwrap();
    assert_eq!(
        brain.holds.upload_deadline(),
        None,
        "a stopped turn's upload"
    );
    brain.close().await;
}

/// A stop or blank words refuse a turn with no reason, whatever its ticket or its read says.
/// Mutations: check the ticket before them; let a failed read after a stop give its reason.
#[tokio::test]
async fn a_stop_or_blank_words_refuse_with_no_reason_over_any_other() {
    let scratch = Scratch::new("attached-no-reason");
    let mut desk = Desk::new(&scratch);
    let blank = AttachedTurn {
        turn: 1,
        thread: None,
        text: " ".into(),
        to: recipient(ConnectionKind::ChatGpt, SOL),
        sent_on: false,
        image: Err(NoImage::Busy),
    };
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    assert_eq!(
        desk.brain.attached_turn(blank, &mut link).unwrap(),
        Some(refused(1, None))
    );
    let cancel = ControlToBrain::CancelPictured { through: 2 };
    assert!(!desk.brain.hold_control(&cancel, &mut link).unwrap());
    drop(link);
    assert_eq!(
        desk.turn(2, SOL, Err(NoImage::Busy)),
        Some(refused(2, None))
    );

    desk.upload(3, [8, 8]);
    assert_eq!(desk.turn(3, SOL, Ok(())), None);
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    let cancel = ControlToBrain::CancelPictured { through: 3 };
    assert!(!desk.brain.hold_control(&cancel, &mut link).unwrap());
    drop(link);
    assert_eq!(desk.read(3, Err(())), Some(refused(3, None)));
    desk.brain.close().await;
}

/// A stop the control leg takes after the data leg ended, while the pair is in its grace, still
/// stops the run the image started, before a grant can take it; a stop of earlier turns leaves
/// it. Mutation: the control path without a shell ignores `CancelPictured`.
#[tokio::test]
async fn a_stop_after_the_data_leg_ended_still_stops_the_run() {
    let scratch = Scratch::new("attached-stop-offline");
    let mut desk = Desk::new(&scratch);
    desk.upload(1, [8, 8]);
    assert_eq!(desk.turn(1, SOL, Ok(())), None);
    let picture = desk
        .read(1, Ok(Some(choice(ConnectionKind::ChatGpt, SOL))))
        .expect("the picture");
    let effects = desk.brain.handle(picture).expect("effects");
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.apply(effects, Some(&mut link)).unwrap();
    drop(link);
    let run = desk.brain.coordinator.current_run();
    assert!(run.is_some());
    desk.brain.holds.lost();
    let earlier = ControlToBrain::CancelPictured { through: 0 };
    desk.brain.control_offline(earlier, 0, &mut desk.tap);
    assert_eq!(desk.brain.coordinator.current_run(), run);
    let covering = ControlToBrain::CancelPictured { through: 1 };
    desk.brain.control_offline(covering, 0, &mut desk.tap);
    assert_eq!(desk.brain.coordinator.current_run(), None);
    desk.brain.close().await;
}

/// Where an attached turn is when an account change takes it back.
#[derive(Clone, Copy, Debug)]
enum Taken {
    BeforeItsUpload,
    WaitingToStart,
    ReadingItsThread,
}

/// An attached turn the shell took back ahead of an account change never reaches the new sign-in,
/// though that offers the very same model: its image is dropped, and it's refused without a run
/// wherever it was. The turn sent after the change goes to the new one. Mutation: a withdrawal
/// that leaves a later upload, a held image or a read alone.
#[tokio::test]
async fn a_turn_taken_back_before_a_new_sign_in_never_reaches_it() {
    let on_sol = || Ok(Some(choice(ConnectionKind::ChatGpt, SOL)));
    for at in [
        Taken::BeforeItsUpload,
        Taken::WaitingToStart,
        Taken::ReadingItsThread,
    ] {
        let scratch = Scratch::new("attached-taken-back");
        let mut desk = Desk::new(&scratch);
        if !matches!(at, Taken::BeforeItsUpload) {
            desk.upload(1, [8, 8]);
        }
        if matches!(at, Taken::ReadingItsThread) {
            assert_eq!(desk.turn(1, SOL, Ok(())), None);
        }
        desk.takes_back(1);
        desk.signs_in_anew();
        assert_eq!(desk.held(), None, "{at:?}");
        let answer = match at {
            Taken::BeforeItsUpload => {
                let image = desk.uploads(1, [8, 8]);
                assert_eq!(image, Err(NoImage::Stopped));
                desk.turn(1, SOL, image)
            }
            Taken::WaitingToStart => desk.turn(1, SOL, Ok(())),
            Taken::ReadingItsThread => desk.read(1, on_sol()),
        };
        assert_eq!(answer, Some(refused(1, None)), "{at:?}");
        assert_eq!(desk.held(), None, "{at:?}");

        desk.upload(2, [8, 8]);
        assert_eq!(desk.turn(2, SOL, Ok(())), None);
        assert!(matches!(
            desk.read(2, on_sol()),
            Some(Input::TypedPicture(_))
        ));
        desk.brain.close().await;
    }
}

/// Taking a turn back stops no run: neither its own, begun before the shell heard so, which keeps the
/// sign-in it pinned, nor an earlier one's while the turn itself is refused. A user's stop still ends
/// it. Mutations: stop as `CancelPictured` does; take back every turn up to it.
#[tokio::test]
async fn taking_a_turn_back_stops_no_run() {
    let scratch = Scratch::new("attached-withdrawn-run");
    let mut desk = Desk::new(&scratch);
    let run = desk.runs(1);
    desk.takes_back(1);
    assert_eq!(desk.brain.coordinator.current_run(), run, "its own run");
    desk.takes_back(2);
    assert_eq!(desk.brain.coordinator.current_run(), run, "an earlier run");
    let image = desk.uploads(2, [8, 8]);
    assert_eq!(desk.turn(2, SOL, image), Some(refused(2, None)));
    assert_eq!(desk.brain.coordinator.current_run(), run);
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    let stop = ControlToBrain::CancelPictured { through: 2 };
    assert!(!desk.brain.hold_control(&stop, &mut link).unwrap());
    drop(link);
    assert_eq!(desk.brain.coordinator.current_run(), None);
    desk.brain.close().await;
}

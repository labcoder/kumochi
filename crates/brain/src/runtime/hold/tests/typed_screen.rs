//! A typed turn that asks for the screen: its checks in order, its thread's recipient read
//! first, and, while nothing captures, its refusal in its place.

use kumochi_protocol::geometry::{PhysicalPoint, ReleasePointer};
use kumochi_protocol::message::{ConnectionKind, LeaseGeneration, ModelSlug, TypedRelease};

use super::*;
use crate::context::{PictureRecipient, Route};
use crate::coordinator::{TypedKey, TypedSnapshot, TypedTurn};

/// A brain whose default model, `gpt-6-sol`, takes images, with the screen shown and typed screen
/// turns switched on, and a link whose shell output the test owns.
struct Desk {
    brain: Brain,
    _rig: crate::supervise::fixture::Rig<crate::screen::Holds>,
    out: mpsc::Sender<Vec<u8>>,
    _output: mpsc::Receiver<Vec<u8>>,
    queue: RefCell<DataQueue>,
    ready: Notify,
    tap: Tap,
}

impl Desk {
    fn new(scratch: &Scratch) -> Self {
        let mut brain = test_support::brain(scratch, "0 text selected answer");
        let rig = screen_hold::seeing(&mut brain);
        screen_hold::image_recipients(&mut brain);
        brain.holds.typed.on = true;
        let (out, output) = mpsc::channel(64);
        let mut desk = Self {
            brain,
            _rig: rig,
            out,
            _output: output,
            queue: RefCell::new(DataQueue::new(crate::runtime::window())),
            ready: Notify::new(),
            tap: Tap::from_env(),
        };
        let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
        desk.brain.screen_holds_changed(&mut link).unwrap();
        desk
    }

    /// Turn `turn` with `text` under `lease`, sent at `t_qpc` and excluded at `excluded`, under
    /// the offer last sent.
    fn typed(&self, turn: u32, text: &str, lease: u32, (t_qpc, excluded): (u64, u64)) -> TypedTurn {
        TypedTurn {
            turn,
            thread: None,
            text: text.into(),
            release: Box::new(TypedRelease {
                lease: LeaseGeneration(lease),
                t_qpc,
                excluded_qpc: excluded,
                pointer: ReleasePointer(PhysicalPoint([0, 0])),
                notice: self.brain.holds.notice.unwrap(),
            }),
        }
    }

    /// `choice`'s model on `ChatGPT`'s sign-in.
    fn recipient(&self, choice: &ModelChoice) -> PictureRecipient {
        let crate::coordinator::Availability::Ready(ready) = self
            .brain
            .coordinator
            .availability_of(ConnectionKind::ChatGpt)
        else {
            panic!("ChatGPT is signed in");
        };
        PictureRecipient {
            route: Route {
                kind: ConnectionKind::ChatGpt,
                tag: ready.connection,
            },
            model: choice.model.clone(),
        }
    }

    /// Takes `typed`: what the core then handles, if anything yet.
    fn turn(&mut self, typed: TypedTurn) -> Option<Input> {
        let mut link = Link::new(&self.out, &self.queue, &self.ready, &mut self.tap);
        self.brain.typed_turn(typed, &mut link).unwrap()
    }

    fn control(&mut self, message: &ControlToBrain) {
        let mut link = Link::new(&self.out, &self.queue, &self.ready, &mut self.tap);
        assert!(!self.brain.hold_control(message, &mut link).unwrap());
    }

    /// Answers turn `turn`'s read with its thread on `choice`, as the store would.
    fn read(&mut self, turn: u32, choice: Option<ModelChoice>) -> Option<Input> {
        let key = TypedKey { epoch: 0, turn };
        let Some(StoreOp::ReadTyped(read)) =
            self.brain
                .coordinator
                .prepare_typed(key, None, self.brain.snapshot(Origin::Kumo))
        else {
            panic!("no typed read");
        };
        let mut snapshot: TypedSnapshot = read.snapshot;
        snapshot.defaults.choice = choice;
        self.brain.typed_prepared(key, Ok(snapshot))
    }

    fn last(&self) -> Option<Result<PictureRecipient, NoScreen>> {
        self.brain.holds.typed.last.clone()
    }
}

fn refused(turn: u32) -> Input {
    Input::ScreenTurn { turn, thread: None }
}

/// The default model, which the offer names.
fn sol() -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new("gpt-6-sol").unwrap(),
        effort: kumochi_protocol::message::Effort::Low,
        connection: ConnectionKind::ChatGpt,
    }
}

/// Another model that takes images too.
fn other() -> ModelChoice {
    ModelChoice {
        model: ModelSlug::new("gpt-6.1-sol").unwrap(),
        effort: kumochi_protocol::message::Effort::High,
        connection: ConnectionKind::ChatGpt,
    }
}

const FRESH: (u64, u64) = (100, 200);

/// While typed screen is off, a screen turn is refused at once, with no read and no lease taken.
/// Mutation: drop the switch's check.
#[tokio::test]
async fn a_typed_screen_turn_is_refused_at_once_while_dormant() {
    let scratch = Scratch::new("typed-screen-dormant");
    let mut desk = Desk::new(&scratch);
    desk.brain.holds.typed.on = false;
    assert_eq!(
        desk.turn(desk.typed(1, "words", 3, FRESH)),
        Some(refused(1))
    );
    assert_eq!(desk.last(), Some(Err(NoScreen::Dormant)));
    assert!(!desk.brain.holds.typed_waiting());
    desk.brain.close().await;
}

/// A turn with no words is refused before its read. Mutation: drop the words' check.
#[tokio::test]
async fn a_typed_screen_turn_without_words_is_refused_before_its_read() {
    let scratch = Scratch::new("typed-screen-blank");
    let mut desk = Desk::new(&scratch);
    assert_eq!(desk.turn(desk.typed(1, " \n ", 3, FRESH)), Some(refused(1)));
    assert_eq!(desk.last(), Some(Err(NoScreen::Blank)));
    assert!(!desk.brain.holds.typed_waiting());
    desk.brain.close().await;
}

/// A second turn naming a lease already named is refused before its read, and so is one naming
/// a hold's. Mutation: drop the high-water check.
#[tokio::test]
async fn a_typed_screen_turn_naming_a_seen_lease_is_refused() {
    let scratch = Scratch::new("typed-screen-duplicate");
    let mut desk = Desk::new(&scratch);
    assert_eq!(desk.turn(desk.typed(1, "words", 3, FRESH)), None);
    assert!(desk.brain.holds.typed_waiting());
    assert_eq!(desk.read(1, Some(sol())), Some(refused(1)));
    assert!(!desk.brain.holds.typed_waiting());
    assert_eq!(
        desk.turn(desk.typed(2, "words", 3, FRESH)),
        Some(refused(2))
    );
    assert_eq!(desk.last(), Some(Err(NoScreen::Stale)));
    desk.brain.holds.typed.seen(LeaseGeneration(9));
    assert_eq!(
        desk.turn(desk.typed(3, "words", 9, FRESH)),
        Some(refused(3))
    );
    assert_eq!(desk.last(), Some(Err(NoScreen::Stale)));
    desk.brain.close().await;
}

/// A lease that lapsed before its turn came never captures; a later lease still reads.
/// Mutation: drop the lapse check.
#[tokio::test]
async fn a_typed_screen_turn_whose_lease_lapsed_first_is_refused() {
    let scratch = Scratch::new("typed-screen-lapsed");
    let mut desk = Desk::new(&scratch);
    desk.control(&ControlToBrain::ExclusionLapsed {
        lease: LeaseGeneration(5),
    });
    assert_eq!(
        desk.turn(desk.typed(1, "words", 5, FRESH)),
        Some(refused(1))
    );
    assert_eq!(desk.last(), Some(Err(NoScreen::Lapsed)));
    assert_eq!(desk.turn(desk.typed(2, "words", 6, FRESH)), None);
    desk.brain.close().await;
}

/// The turn's own lease lapsing while its read is out ends it after the read, though its send
/// already named that lease. Mutation: record only lapses above the named leases.
#[tokio::test]
async fn a_lapse_of_the_turns_own_lease_while_its_read_is_out_refuses_it() {
    let scratch = Scratch::new("typed-screen-lapsed-reading");
    let mut desk = Desk::new(&scratch);
    assert_eq!(desk.turn(desk.typed(1, "words", 5, FRESH)), None);
    desk.control(&ControlToBrain::ExclusionLapsed {
        lease: LeaseGeneration(5),
    });
    assert_eq!(desk.read(1, Some(sol())), Some(refused(1)));
    assert_eq!(desk.last(), Some(Err(NoScreen::Lapsed)));
    desk.brain.close().await;
}

/// A typed screen turn's carrier prints neither its words nor its pointer.
#[tokio::test]
async fn a_typed_screen_input_shows_no_words_or_pointer() {
    let scratch = Scratch::new("typed-screen-debug");
    let desk = Desk::new(&scratch);
    let marker = "SENTINEL-typed-1105";
    let mut typed = desk.typed(1, marker, 3, FRESH);
    typed.release.pointer = ReleasePointer(PhysicalPoint([31_337, 27_182]));
    let shown = format!("{:?}", Input::TypedScreen(typed));
    crate::test_support::assert_no_preview(&shown, marker);
    for coordinate in ["31337", "27182"] {
        assert!(!shown.contains(coordinate), "{shown}");
    }
    desk.brain.close().await;
}

/// A turn the user stopped before the brain named its run is refused before its read, and one
/// stopped while its read is out is refused after it; the next turn still reads. Mutation: drop
/// the stop's check.
#[tokio::test]
async fn a_typed_screen_turn_stopped_before_its_run_is_refused() {
    let scratch = Scratch::new("typed-screen-cancelled");
    let mut desk = Desk::new(&scratch);
    desk.control(&ControlToBrain::CancelPictured { through: 7 });
    assert_eq!(
        desk.turn(desk.typed(7, "words", 3, FRESH)),
        Some(refused(7))
    );
    assert_eq!(desk.last(), Some(Err(NoScreen::Cancelled)));
    assert_eq!(desk.turn(desk.typed(8, "words", 4, FRESH)), None);
    desk.control(&ControlToBrain::CancelPictured { through: 8 });
    assert_eq!(desk.read(8, Some(sol())), Some(refused(8)));
    assert_eq!(desk.last(), Some(Err(NoScreen::Cancelled)));
    desk.brain.close().await;
}

/// A thread read as the offer's own model pins that model on its kind's sign-in; one pinned to
/// another model, or read with no choice, is refused before any capture. Mutation: skip the
/// choice's check.
#[tokio::test]
async fn a_typed_screen_turn_pins_only_the_offered_model() {
    let scratch = Scratch::new("typed-screen-recipient");
    let mut desk = Desk::new(&scratch);
    for (turn, choice, verdict) in [
        (1, Some(sol()), Ok(desk.recipient(&sol()))),
        (2, Some(other()), Err(NoScreen::OtherModel)),
        (3, None, Err(NoScreen::OtherModel)),
    ] {
        assert_eq!(
            desk.turn(desk.typed(turn, "words", turn, FRESH)),
            None,
            "{turn}"
        );
        assert_eq!(desk.read(turn, choice), Some(refused(turn)), "{turn}");
        assert_eq!(desk.last(), Some(verdict), "{turn}");
    }
    desk.brain.close().await;
}

/// A send exactly `LATEST_START` old passes, excluded at the send itself; one tick older is too
/// late. Mutation: count the bound itself as too late.
#[tokio::test]
async fn a_typed_screen_turn_takes_stamps_up_to_latest_start() {
    let scratch = Scratch::new("typed-screen-stamps");
    let mut desk = Desk::new(&scratch);
    for (turn, stamps, verdict) in [
        (1, (1_500, 1_500), Ok(desk.recipient(&sol()))),
        (2, (1_501, 1_600), Err(NoScreen::TooLate)),
    ] {
        assert_eq!(
            desk.turn(desk.typed(turn, "words", turn, stamps)),
            None,
            "{turn}"
        );
        assert_eq!(desk.read(turn, Some(sol())), Some(refused(turn)), "{turn}");
        assert_eq!(desk.last(), Some(verdict), "{turn}");
    }
    desk.brain.close().await;
}

/// Later turns wait while a typed turn's read is out, and go on once its refusal is decided.
/// Mutation: drop the wait from the turns' admission.
#[tokio::test]
async fn later_turns_wait_behind_a_typed_turns_read() {
    let scratch = Scratch::new("typed-screen-waits");
    let mut desk = Desk::new(&scratch);
    let typed = desk.typed(1, "words", 3, FRESH);
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
    assert!(desk.brain.admits_turn(&link));
    assert_eq!(desk.brain.typed_turn(typed, &mut link).unwrap(), None);
    assert!(!desk.brain.admits_turn(&link));
    drop(link);
    assert_eq!(desk.read(1, Some(sol())), Some(refused(1)));
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
    assert!(desk.brain.admits_turn(&link));
    desk.brain.close().await;
}

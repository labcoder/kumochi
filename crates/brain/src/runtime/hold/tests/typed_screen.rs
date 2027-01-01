//! A typed turn that asks for the screen: its checks in order, its thread's recipient read
//! first, its capture and its closers, and its picture handed to its turn.

use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, ReleasePointer};
use kumochi_protocol::message::{ConnectionKind, LeaseGeneration, ModelSlug, TypedRelease};

use super::*;
use crate::context::{PictureRecipient, Route};
use crate::coordinator::{CaptureKey, TypedKey, TypedSnapshot, TypedTurn};
use crate::runtime::hold::screen::{Outcome, ScreenEvent};
use crate::screen::Generation;

/// The display a typed release names.
const DISPLAY: Option<DisplayId> = DisplayId::new(5);

/// A brain whose default model, `gpt-6-sol`, takes images, with the screen shown and typed screen
/// turns switched on, and a link whose shell output the test owns.
struct Desk {
    brain: Brain,
    rig: crate::supervise::fixture::Rig<crate::screen::Holds>,
    out: mpsc::Sender<Vec<u8>>,
    output: mpsc::Receiver<Vec<u8>>,
    queue: RefCell<DataQueue>,
    ready: Notify,
    tap: Tap,
}

impl Desk {
    fn new(scratch: &Scratch) -> Self {
        let mut brain = test_support::brain(scratch, "0 text selected answer");
        let rig = screen_hold::seeing(&mut brain);
        screen_hold::image_recipients(&mut brain);
        // The coordinator hears which models take pictures, as the catalog's refresh tells it.
        let crate::coordinator::Availability::Ready(mut ready) = brain
            .coordinator
            .availability_of(ConnectionKind::ChatGpt)
            .clone()
        else {
            panic!("ChatGPT is signed in");
        };
        ready.images = Some(vec![sol().model, other().model]);
        let images = Input::Engines(
            ConnectionKind::ChatGpt,
            crate::coordinator::Availability::Ready(ready),
        );
        brain.coordinator.handle(images).unwrap();
        brain.holds.typed.on = Some(true);
        let (out, output) = mpsc::channel(64);
        let mut desk = Self {
            brain,
            rig,
            out,
            output,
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
                display: DISPLAY,
                notice: self.brain.holds.notice.unwrap(),
            }),
            sent_on: None,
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

    /// Answers turn `turn`'s capture with `outcome` from worker `generation`.
    fn answer(
        &mut self,
        turn: u32,
        generation: Option<Generation>,
        outcome: Outcome,
    ) -> Option<Input> {
        self.answer_by(turn, generation, outcome, screen_deadline())
    }

    /// [`Self::answer`] under the capture's `deadline`.
    fn answer_by(
        &mut self,
        turn: u32,
        generation: Option<Generation>,
        outcome: Outcome,
        deadline: CaptureDeadline,
    ) -> Option<Input> {
        let event = ScreenEvent {
            key: typed_key(turn),
            generation,
            deadline,
            outcome,
        };
        let mut link = Link::new(&self.out, &self.queue, &self.ready, &mut self.tap);
        self.brain.typed_event(Some(event), &mut link).unwrap()
    }

    /// A closed capture's refusal, which is due once.
    fn due(&mut self) -> Option<Input> {
        assert!(self.brain.holds.typed.due());
        let mut link = Link::new(&self.out, &self.queue, &self.ready, &mut self.tap);
        let refused = self.brain.typed_event(None, &mut link).unwrap();
        assert!(!self.brain.holds.typed.due());
        refused
    }

    /// Turn `turn`'s capture asked the worker for the display its release named, and its frame was
    /// retired.
    async fn retired(&mut self, turn: u32) {
        let (_, request) = self.rig.next().await;
        let named = matches!(request, Request::Display { display, .. } if display == DISPLAY);
        assert!(named, "{request:?}");
        let release = crate::screen::release_next(&mut self.rig, typed_key(turn));
        tokio::time::timeout(Duration::from_secs(5), release)
            .await
            .expect("the typed frame is retired");
    }

    /// How many `CaptureFailed` the core sends for `refused`, and whether later turns go on.
    fn refused_once(&mut self, refused: Input) -> (usize, bool) {
        let effects = self.brain.handle(refused).expect("effects");
        let failed = effects
            .iter()
            .filter(|effect| {
                matches!(
                    effect,
                    crate::coordinator::Effect::Control(ControlToShell::CaptureFailed { .. })
                )
            })
            .count();
        let mut link = Link::new(&self.out, &self.queue, &self.ready, &mut self.tap);
        link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
        (failed, self.brain.admits_turn(&link))
    }

    /// Claude Code signed in with `sol`'s model, which takes pictures there, and `choice` as the
    /// default.
    fn on_claude_code(&mut self, choice: &ModelChoice) {
        use crate::context::ConnectionTag;
        use crate::coordinator::{Availability, PictureRoutes, Ready};
        use kumochi_protocol::message::{ModelInfo, ModelName};

        (self.brain.coordinator).set_pictures(PictureRoutes::new(false, true));
        let ready = Input::Engines(
            ConnectionKind::ClaudeCode,
            Availability::Ready(Ready {
                connection: ConnectionTag(5),
                models: vec![ModelInfo {
                    slug: sol().model,
                    display_name: ModelName::new("Fixture model").unwrap(),
                    supported_efforts: None,
                }],
                images: Some(vec![sol().model]),
                trusted_draw: false,
            }),
        );
        self.brain.coordinator.handle(ready).unwrap();
        set(&mut self.brain, SettingsOp::SetDefaultModel(choice.clone()));
    }

    /// Takes turn `turn`'s read on the offered model, which starts its capture.
    fn capturing(&mut self, turn: u32) {
        assert_eq!(self.turn(self.typed(turn, "words", turn, FRESH)), None);
        assert_eq!(self.read(turn, Some(sol())), None);
        assert!(self.brain.holds.typed.capturing());
    }
}

type Request = <crate::screen::Holds as crate::supervise::Kind>::Request;

fn typed_key(turn: u32) -> CaptureKey {
    CaptureKey::Typed(TypedKey { epoch: 0, turn })
}

const HELD: Option<Generation> = Some(Generation(0));

fn sealed() -> Outcome {
    Outcome::Sealed(crate::screen::ScreenContext::fixture(JPEG))
}

fn refused(turn: u32) -> Input {
    Input::ScreenTurn {
        turn,
        thread: None,
        reason: None,
    }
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

/// Mutation: `TYPED_SCREEN` is off.
#[tokio::test]
async fn a_shipped_brain_reads_a_typed_screen_turns_thread() {
    let scratch = Scratch::new("typed-screen-shipped");
    let mut desk = Desk::new(&scratch);
    desk.brain.holds.typed.on = None;
    assert_eq!(desk.turn(desk.typed(1, "words", 3, FRESH)), None);
    assert!(desk.brain.holds.typed_waiting());
    desk.brain.close().await;
}

/// While typed screen is off, a screen turn is refused at once, with no read and no lease taken.
/// Mutation: drop the switch's check.
#[tokio::test]
async fn a_typed_screen_turn_is_refused_at_once_while_dormant() {
    let scratch = Scratch::new("typed-screen-dormant");
    let mut desk = Desk::new(&scratch);
    desk.brain.holds.refuse_typed_screens();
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
    assert_eq!(desk.read(1, Some(other())), Some(refused(1)));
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
        let read = verdict.is_err().then(|| refused(turn));
        assert_eq!(desk.read(turn, choice), read, "{turn}");
        assert_eq!(desk.last(), Some(verdict), "{turn}");
        desk.brain.holds.typed_lost();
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
        let read = verdict.is_err().then(|| refused(turn));
        assert_eq!(desk.read(turn, Some(sol())), read, "{turn}");
        assert_eq!(desk.last(), Some(verdict), "{turn}");
        desk.brain.holds.typed_lost();
    }
    desk.brain.close().await;
}

/// With the user's switch off, a typed screen turn still hands over its picture and a hold under
/// the same offer arms nothing. A check ticked before the switch went off is refused. Mutations:
/// gate typed turns by the switch; let a hold use a typed-only offer; keep the revision.
#[tokio::test]
async fn a_switched_off_screen_still_goes_with_a_typed_turn_and_never_with_a_hold() {
    let scratch = Scratch::new("typed-screen-switched-off");
    let mut desk = Desk::new(&scratch);
    let ticked_before = desk.typed(1, "words", 1, FRESH);
    set(&mut desk.brain, SettingsOp::SetShowScreen(false));
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.screen_holds_changed(&mut link).unwrap();
    drop(link);
    let notice = desk.brain.holds.notice;
    assert!(matches!(
        gates(&mut desk.output).last(),
        Some(ScreenHolds::TypedOnly { slug, revision, .. })
            if *slug == sol().model && Some(*revision) == notice
    ));
    assert_eq!(desk.turn(ticked_before), Some(refused(1)));
    assert_eq!(desk.last(), Some(Err(NoScreen::Unoffered)));
    assert_eq!(
        desk.brain.hold_arm(KEY, notice),
        Err(NoScreen::Unoffered),
        "a hold reads the switch"
    );
    desk.capturing(2);
    assert_eq!(desk.answer(2, HELD, Outcome::Held), None);
    let Some(Input::TypedPicture(picture)) = desk.answer(2, HELD, sealed()) else {
        panic!("no picture");
    };
    assert_eq!(picture.recipient, desk.recipient(&sol()));
    desk.brain.close().await;
}

/// The switch going off withdraws pictures as it's taken and again as its save commits, so typed
/// messages are offered the screen only after the commit, and what they then capture stays.
/// Mutation: offer it while the save is out.
#[tokio::test]
async fn a_switch_still_going_off_offers_typed_messages_nothing_until_it_is_saved() {
    use crate::runtime::settings::{Gate, written};
    use kumochi_protocol::message::ScreenOff;

    let scratch = Scratch::new("typed-screen-going-off");
    let mut desk = Desk::new(&scratch);
    controls(&mut desk.output);
    let save = desk.brain.hold_config_write();
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    screen_hold::taken(&mut desk.brain, &mut link, SettingsOp::SetShowScreen(false));
    drop(link);
    assert_eq!(
        gates(&mut desk.output),
        [ScreenHolds::Off(ScreenOff::TurnedOff)]
    );
    assert_eq!(
        desk.turn(desk.typed(1, "words", 1, FRESH)),
        Some(refused(1))
    );
    save.send(Gate::Write).unwrap();
    let done = written(&mut desk.brain.config_write).await;
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.settings_done(done, Some(&mut link)).unwrap();
    desk.brain.screen_holds_changed(&mut link).unwrap();
    drop(link);
    assert!(matches!(
        gates(&mut desk.output)[..],
        [ScreenHolds::TypedOnly { .. }]
    ));
    desk.capturing(2);
    assert_eq!(desk.answer(2, HELD, Outcome::Held), None);
    assert!(matches!(
        desk.answer(2, HELD, sealed()),
        Some(Input::TypedPicture(_))
    ));
    desk.brain.close().await;
}

/// A saved Off with an On and another Off waiting behind it offers typed messages nothing: that
/// last Off's commit withdraws every picture, one captured meanwhile too. Mutation: go by the
/// saved Off alone.
#[tokio::test]
async fn a_switch_turned_on_and_off_again_offers_typed_messages_nothing_until_both_are_saved() {
    use crate::runtime::settings::{Gate, written};
    use kumochi_protocol::message::ScreenOff;

    let scratch = Scratch::new("typed-screen-on-and-off");
    let mut desk = Desk::new(&scratch);
    set(&mut desk.brain, SettingsOp::SetShowScreen(false));
    let on = desk.brain.hold_config_write();
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.screen_holds_changed(&mut link).unwrap();
    assert!(matches!(
        gates(&mut desk.output).last(),
        Some(ScreenHolds::TypedOnly { .. })
    ));
    screen_hold::taken(&mut desk.brain, &mut link, SettingsOp::SetShowScreen(true));
    screen_hold::taken(&mut desk.brain, &mut link, SettingsOp::SetShowScreen(false));
    assert_eq!(
        gates(&mut desk.output),
        [ScreenHolds::Off(ScreenOff::TurnedOff)]
    );
    on.send(Gate::Write).unwrap();
    for offered in [false, true] {
        let done = written(&mut desk.brain.config_write).await;
        desk.brain.settings_done(done, Some(&mut link)).unwrap();
        desk.brain.screen_holds_changed(&mut link).unwrap();
        let sent = gates(&mut desk.output);
        assert_eq!(
            matches!(sent[..], [ScreenHolds::TypedOnly { .. }]),
            offered,
            "{sent:?}"
        );
    }
    drop(link);
    desk.brain.close().await;
}

/// A settings file that can't be read shows the switch off without anyone turning it off, so typed
/// messages are offered nothing, by a task's own model too. Mutation: offer it on any switch off.
#[tokio::test]
async fn a_switch_off_because_the_file_cant_be_read_offers_typed_messages_nothing() {
    use kumochi_protocol::message::ScreenOff;

    let scratch = Scratch::new("typed-screen-unreadable");
    let mut desk = Desk::new(&scratch);
    let model = sol();
    let gate = |desk: &Desk| {
        desk.brain
            .display_gate(Some((model.connection, &model.model)))
    };
    set(&mut desk.brain, SettingsOp::SetShowScreen(false));
    assert!(matches!(gate(&desk), ScreenHolds::TypedOnly { .. }));
    let file = (scratch.dir()).join(kumochi_protocol::constants::CONFIG_FILE);
    std::fs::write(file, "[voice]\nshow_screen = false\nnot toml [").unwrap();
    desk.brain.config = scratch.config();
    assert!(!desk.brain.config.view().show_screen);
    assert_eq!(gate(&desk), ScreenHolds::Off(ScreenOff::TurnedOff));
    desk.brain.close().await;
}

/// Any save whose outcome isn't known leaves the switch unknown too, so it withdraws an offer for
/// typed messages only, and the capture under way for one. Mutations: offer it on any switch off;
/// withdraw only when the switch was on.
#[tokio::test]
async fn a_save_that_isnt_confirmed_withdraws_an_offer_for_typed_messages_only() {
    use crate::runtime::settings::{Gate, written};
    use kumochi_protocol::message::ScreenOff;

    let scratch = Scratch::new("typed-screen-unconfirmed");
    let mut desk = Desk::new(&scratch);
    set(&mut desk.brain, SettingsOp::SetShowScreen(false));
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.screen_holds_changed(&mut link).unwrap();
    drop(link);
    assert!(matches!(
        gates(&mut desk.output).last(),
        Some(ScreenHolds::TypedOnly { .. })
    ));
    desk.capturing(1);
    let save = desk.brain.hold_config_write();
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    screen_hold::taken(&mut desk.brain, &mut link, SettingsOp::SetTaskbar(true));
    save.send(Gate::Unconfirmed).unwrap();
    let done = written(&mut desk.brain.config_write).await;
    desk.brain.settings_done(done, Some(&mut link)).unwrap();
    desk.brain.screen_holds_changed(&mut link).unwrap();
    drop(link);
    assert_eq!(
        gates(&mut desk.output),
        [ScreenHolds::Off(ScreenOff::TurnedOff)]
    );
    assert!(!desk.brain.holds.typed.capturing());
    desk.retired(1).await;
    assert_eq!(desk.due(), Some(refused(1)));
    desk.brain.close().await;
}

/// Later turns wait while a typed turn's read and then its capture are out, and go on once its
/// refusal is decided. Mutation: drop the wait from the turns' admission, or the capture's from
/// the wait.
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
    assert_eq!(desk.read(1, Some(sol())), None);
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
    assert!(!desk.brain.admits_turn(&link));
    drop(link);
    desk.brain.holds.typed_control(None, Some(1));
    assert_eq!(desk.due(), Some(refused(1)));
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    link.recovery = Some(crate::runtime::Recovery::new(&[], 1024));
    assert!(desk.brain.admits_turn(&link));
    desk.brain.close().await;
}

/// A read on the offered model captures the display under the turn's pointer. The held frame
/// answers the shell's lease, and the seal hands the picture to the turn for the recipient the
/// read pinned. Mutation: refuse a live seal.
#[tokio::test]
async fn a_typed_capture_hands_its_sealed_picture_to_the_pinned_recipient() {
    let scratch = Scratch::new("typed-screen-sealed");
    let mut desk = Desk::new(&scratch);
    desk.capturing(1);
    let (_, request) = desk.rig.next().await;
    assert!(matches!(request, Request::Display { .. }), "{request:?}");
    controls(&mut desk.output);
    assert_eq!(desk.answer(1, HELD, Outcome::Held), None);
    assert_eq!(
        controls(&mut desk.output),
        [ControlToShell::CaptureDone {
            capture_for: kumochi_protocol::message::CaptureFor::Turn(1),
        }]
    );
    let Some(Input::TypedPicture(picture)) = desk.answer(1, HELD, sealed()) else {
        panic!("no picture");
    };
    assert_eq!(picture.recipient, desk.recipient(&sol()));
    assert_eq!(
        picture.text,
        kumochi_protocol::message::Content::from("words")
    );
    assert!(matches!(
        picture.screen,
        crate::context::Screen::Picture(..)
    ));
    assert!(!desk.brain.holds.typed_waiting());
    desk.brain.close().await;
}

/// Words for a local model sent on with the screen keep the one model they may go to through the
/// capture. Mutation: hand them over as anyone's.
#[tokio::test]
async fn a_typed_screen_s_words_stay_only_for_the_model_they_were_sent_on_to() {
    let scratch = Scratch::new("typed-screen-sent-on");
    let mut desk = Desk::new(&scratch);
    let to = kumochi_protocol::message::ScreenRecipient {
        connection: sol().connection,
        slug: sol().model,
    };
    let mut typed = desk.typed(1, "words", 1, FRESH);
    typed.sent_on = Some(to.clone());
    assert_eq!(desk.turn(typed), None);
    assert_eq!(desk.read(1, Some(sol())), None);
    drop(desk.rig.next().await);
    assert_eq!(desk.answer(1, HELD, Outcome::Held), None);
    let Some(Input::TypedPicture(picture)) = desk.answer(1, HELD, sealed()) else {
        panic!("no picture");
    };
    assert_eq!(picture.sent_on, Some(to));
    desk.brain.close().await;
}

/// Words sent on to another model, or to this one on another connection, are refused before any
/// capture, though their thread runs on the offered model. Mutation: skip the check of the model
/// they were sent on to.
#[tokio::test]
async fn a_typed_screen_turn_sent_on_to_another_model_is_refused_before_its_capture() {
    use kumochi_protocol::message::ScreenRecipient;

    let scratch = Scratch::new("typed-screen-sent-on-other");
    let mut desk = Desk::new(&scratch);
    for (turn, connection, slug) in [
        (1, sol().connection, other().model),
        (2, ConnectionKind::AnthropicKey, sol().model),
    ] {
        let mut typed = desk.typed(turn, "words", turn, FRESH);
        typed.sent_on = Some(ScreenRecipient { connection, slug });
        assert_eq!(desk.turn(typed), None, "{turn}");
        assert_eq!(desk.read(turn, Some(sol())), Some(refused(turn)), "{turn}");
        assert_eq!(desk.last(), Some(Err(NoScreen::OtherModel)), "{turn}");
        assert!(!desk.brain.holds.typed_waiting(), "{turn}");
    }
    desk.brain.close().await;
}

/// The offer moving between the read and the seal, by a new default model or a new sign-in,
/// refuses the picture at hand-over; the held frame already answered the lease, so the turn's
/// refusal owes no capture answer. Mutation: skip the hand-over's checks.
#[tokio::test]
async fn a_typed_picture_is_checked_again_at_hand_over() {
    type Moved = fn(&mut Brain);
    let cases: [Moved; 2] = [
        |brain| set(brain, SettingsOp::SetDefaultModel(other())),
        |brain| {
            let input = screen_hold::signed_in(brain, 7);
            drop(brain.coordinator.handle(input).unwrap());
        },
    ];
    for (n, moved) in cases.into_iter().enumerate() {
        let scratch = Scratch::new(&format!("typed-screen-hand-over-{n}"));
        let mut desk = Desk::new(&scratch);
        desk.capturing(1);
        assert_eq!(desk.answer(1, HELD, Outcome::Held), None);
        moved(&mut desk.brain);
        let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
        desk.brain.screen_holds_changed(&mut link).unwrap();
        drop(link);
        assert_eq!(
            desk.answer(1, HELD, sealed()),
            Some(Input::TypedRefused {
                turn: 1,
                thread: None,
                reason: None,
            }),
            "{n}"
        );
        assert_eq!(desk.last(), Some(Err(NoScreen::Unoffered)), "{n}");
        assert!(!desk.brain.holds.typed_waiting(), "{n}");
        let refused = Input::TypedRefused {
            turn: 1,
            thread: None,
            reason: None,
        };
        assert_eq!(desk.refused_once(refused), (0, true), "{n}");
        desk.brain.close().await;
    }
}

/// Each closer ends a capture before its frame: its frame is retired and its refusal, which
/// answers its capture, is due once. Mutation, one per closer: leave the capture open.
#[tokio::test]
async fn each_closer_retires_a_typed_capture_and_refuses_it_once() {
    type Closer = fn(&mut Desk);
    let closers: [(Closer, NoScreen); 4] = [
        (
            |desk| {
                desk.control(&ControlToBrain::ExclusionLapsed {
                    lease: LeaseGeneration(1),
                });
            },
            NoScreen::Lapsed,
        ),
        (
            |desk| desk.control(&ControlToBrain::CancelPictured { through: 1 }),
            NoScreen::Cancelled,
        ),
        (
            |desk| {
                let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
                desk.brain.show_screen_off(Some(&mut link)).unwrap();
            },
            NoScreen::Gate(kumochi_protocol::message::ScreenOff::TurnedOff),
        ),
        (
            |desk| {
                let mut blind = screen_hold::signed_in(&desk.brain, 0);
                if let Input::Engines(_, crate::coordinator::Availability::Ready(ready)) =
                    &mut blind
                {
                    ready.connection = desk.recipient(&sol()).route.tag;
                    ready.images = Some(Vec::new());
                }
                desk.brain.coordinator.handle(blind).unwrap();
                let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
                desk.brain.screen_holds_changed(&mut link).unwrap();
            },
            NoScreen::Gate(kumochi_protocol::message::ScreenOff::ModelCantSee),
        ),
    ];
    for (n, (close, why)) in closers.into_iter().enumerate() {
        let scratch = Scratch::new(&format!("typed-screen-closer-{n}"));
        let mut desk = Desk::new(&scratch);
        desk.capturing(1);
        close(&mut desk);
        assert!(!desk.brain.holds.typed.capturing(), "{n}");
        desk.retired(1).await;
        assert_eq!(desk.due(), Some(refused(1)), "{n}");
        assert_eq!(desk.last(), Some(Err(why)), "{n}");
        assert!(!desk.brain.holds.typed_waiting(), "{n}");
        desk.brain.close().await;
    }
}

/// Claude Code's sign-in moving withdraws an offer for its model with the user's switch off too, so
/// a check ticked before the move is refused. Mutation: withdraw only an offer holds may use.
#[tokio::test]
async fn a_claude_code_sign_in_moving_withdraws_an_offer_for_typed_messages_only() {
    let scratch = Scratch::new("typed-screen-claude-offer");
    let mut desk = Desk::new(&scratch);
    desk.on_claude_code(&ModelChoice {
        connection: ConnectionKind::ClaudeCode,
        ..sol()
    });
    set(&mut desk.brain, SettingsOp::SetShowScreen(false));
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.screen_holds_changed(&mut link).unwrap();
    drop(link);
    assert!(matches!(
        gates(&mut desk.output).last(),
        Some(ScreenHolds::TypedOnly {
            connection: ConnectionKind::ClaudeCode,
            ..
        })
    ));
    let ticked_before = desk.typed(1, "words", 1, FRESH);
    desk.brain.claude.lose_pictures_for_tests();
    desk.brain.claude_generation_moved();
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.screen_holds_changed(&mut link).unwrap();
    drop(link);
    assert_eq!(desk.turn(ticked_before), Some(refused(1)));
    assert_eq!(desk.last(), Some(Err(NoScreen::Unoffered)));
    desk.brain.close().await;
}

/// Claude Code's sign-in moving during a capture for its model closes that capture at once, and
/// leaves one for a `ChatGPT` model open. Its catalog still says the model takes pictures, so no
/// other closer ends it. Mutation: leave typed captures out of the move.
#[cfg(windows)]
#[tokio::test]
async fn a_claude_code_sign_in_moving_closes_only_a_typed_capture_for_claude_code() {
    use crate::engines::claude_code::lane::Lane;
    use crate::engines::claude_code::lane::tests::{Base, host, soon};
    use crate::runtime::claude::{Claude, SignInStore};
    use kumochi_protocol::message::{ClaudeCodeView, ConnectionOp, ScreenOff};

    let claude = ModelChoice {
        connection: ConnectionKind::ClaudeCode,
        ..sol()
    };
    for (choice, closed) in [(claude, true), (sol(), false)] {
        let kind = choice.connection;
        let scratch = Scratch::new("typed-screen-claude-move");
        let base = Base::new("typed-screen-claude-move");
        let mut desk = Desk::new(&scratch);
        let (host, _switches) = host(&base, "in");
        desk.brain.attach_claude(Claude::new(
            Some(Lane::start(host).expect("lane")),
            SignInStore::FileWithDacl,
            ClaudeCodeView::NotFound,
        ));
        desk.on_claude_code(&choice);
        let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
        desk.brain.screen_holds_changed(&mut link).unwrap();
        drop(link);
        assert_eq!(desk.turn(desk.typed(1, "words", 1, FRESH)), None);
        assert_eq!(desk.read(1, Some(choice)), None, "{kind:?}");

        desk.brain.claude.op(ConnectionOp::FindClaudeCode);
        desk.brain.claude_generation_moved();

        assert_eq!(desk.brain.holds.typed.capturing(), !closed, "{kind:?}");
        if closed {
            desk.retired(1).await;
            assert_eq!(desk.due(), Some(refused(1)));
            assert_eq!(
                desk.last(),
                Some(Err(NoScreen::Gate(ScreenOff::ModelCantSee)))
            );
        }
        assert!(desk.brain.claude.close(soon()).await);
        desk.brain.close().await;
    }
}

/// A closer after the held frame answered the lease refuses the turn without a second answer;
/// a lapse of the lease then is the shell's own and closes nothing. Mutation: close on any
/// lapse.
#[tokio::test]
async fn a_typed_capture_whose_frame_answered_its_lease_is_refused_without_another_answer() {
    let scratch = Scratch::new("typed-screen-answered");
    let mut desk = Desk::new(&scratch);
    desk.capturing(1);
    assert_eq!(desk.answer(1, HELD, Outcome::Held), None);
    desk.control(&ControlToBrain::ExclusionLapsed {
        lease: LeaseGeneration(1),
    });
    assert!(desk.brain.holds.typed.capturing());
    desk.control(&ControlToBrain::CancelPictured { through: 1 });
    assert_eq!(
        desk.due(),
        Some(Input::TypedRefused {
            turn: 1,
            thread: None,
            reason: None,
        })
    );
    desk.brain.close().await;
}

/// M4: a typed turn's read that comes back once Delete everything is fenced starts no capture, so
/// the worker is asked for nothing, and the turn is refused in its order. One that comes back
/// after the fence was let go captures as ever. Mutation: take the read whatever the erase.
#[tokio::test]
async fn a_typed_read_answered_under_delete_everything_asks_the_worker_nothing() {
    use crate::coordinator::EraseKey;

    let scratch = Scratch::new("typed-screen-erase");
    let mut desk = Desk::new(&scratch);
    let key = EraseKey {
        epoch: 0,
        request: 1,
        models: crate::erase::Models::Keep,
    };
    assert_eq!(desk.turn(desk.typed(1, "words", 1, FRESH)), None);
    assert!(
        desk.brain.coordinator.fence_erase(key),
        "a typed turn whose read is out doesn't hold the erase back"
    );
    assert_eq!(desk.read(1, Some(sol())), Some(refused(1)));
    assert_eq!(desk.last(), Some(Err(NoScreen::Erasing)));
    assert!(!desk.brain.holds.typed.capturing(), "no capture started");

    desk.brain.coordinator.release_erase();
    desk.capturing(2);
    desk.brain.holds.lost();
    desk.retired(2).await;
    desk.brain.close().await;
}

/// A lost connection retires its typed capture and owes its turn no refusal. Mutation: keep the
/// capture past the loss.
#[tokio::test]
async fn a_lost_connection_retires_its_typed_capture() {
    let scratch = Scratch::new("typed-screen-lost");
    let mut desk = Desk::new(&scratch);
    desk.capturing(1);
    desk.brain.holds.lost();
    desk.retired(1).await;
    assert!(!desk.brain.holds.typed.due());
    assert!(!desk.brain.holds.typed_waiting());
    desk.brain.close().await;
}

/// A hold's capture and a typed one never hold the worker's one frame together: a typed read
/// while a hold captures is refused as busy, and a hold doesn't start while a typed capture is
/// open. Mutation, one per side: drop its check.
#[tokio::test]
async fn hold_and_typed_captures_exclude_each_other() {
    let scratch = Scratch::new("typed-screen-busy");
    let mut desk = Desk::new(&scratch);
    let far = Instant::now() + Duration::from_secs(60);
    screen_hold(
        &mut desk.brain,
        KEY,
        ScreenPart::Capturing {
            generation: None,
            stop: Arc::default(),
            until: far,
        },
    );
    assert_eq!(desk.turn(desk.typed(1, "words", 1, FRESH)), None);
    assert_eq!(desk.read(1, Some(sol())), Some(refused(1)));
    assert_eq!(desk.last(), Some(Err(NoScreen::Busy)));
    desk.brain.holds.lost();

    desk.capturing(2);
    screen_hold(&mut desk.brain, KEY, ScreenPart::Armed);
    let aim = crate::runtime::hold::screen::Aim {
        detail: crate::screen::MarkDetail::Pack,
        point: PhysicalPoint([0, 0]),
        display: None,
        excluded: 0,
        ink: kumochi_protocol::geometry::PointerPath(Vec::new()).into(),
    };
    assert!(!desk.brain.holds.start(KEY, aim, LEASE, screen_deadline()));
    assert!(matches!(
        desk.brain.holds.pending.as_ref().unwrap().screen,
        ScreenPart::Armed
    ));
    desk.brain.close().await;
}

/// Stopping a pictured turn after its picture started its run, before the shell knew the run,
/// stops that run. Taking back a later attached turn doesn't. Mutations: drop the stop; stop the
/// run as the later turn is taken back.
#[tokio::test]
async fn stopping_a_typed_turn_stops_the_run_its_picture_started() {
    let scratch = Scratch::new("typed-screen-stop-run");
    let mut desk = Desk::new(&scratch);
    desk.capturing(1);
    assert_eq!(desk.answer(1, HELD, Outcome::Held), None);
    let picture = desk.answer(1, HELD, sealed()).expect("the picture");
    let effects = desk.brain.handle(picture).expect("effects");
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.apply(effects, Some(&mut link)).unwrap();
    drop(link);
    let run = desk.brain.coordinator.typed_picture_run(0, 1);
    assert!(run.is_some());
    assert_eq!(desk.brain.coordinator.current_run(), run);
    desk.control(&ControlToBrain::WithdrawAttached { turn: 2 });
    assert_eq!(desk.brain.coordinator.current_run(), run);
    desk.control(&ControlToBrain::CancelPictured { through: 1 });
    assert_eq!(desk.brain.coordinator.current_run(), None);
    desk.brain.close().await;
}

/// Neither a typed capture's state nor its picture's carrier, nor anything the capture logs,
/// shows the words or the pointer.
#[tokio::test]
async fn a_typed_capture_shows_no_words_or_pointer() {
    let captured = test_support::Captured::default();
    let _logging = captured.install();
    let scratch = Scratch::new("typed-screen-capture-debug");
    let mut desk = Desk::new(&scratch);
    let marker = "SENTINEL-typed-1105";
    let mut typed = desk.typed(1, marker, 1, FRESH);
    typed.release.pointer = ReleasePointer(PhysicalPoint([31_337, 27_182]));
    assert_eq!(desk.turn(typed), None);
    assert_eq!(desk.read(1, Some(sol())), None);
    assert_eq!(desk.answer(1, HELD, Outcome::Held), None);
    let state = format!("{:?}", desk.brain.holds.typed);
    let picture = desk.answer(1, HELD, sealed()).expect("the picture");
    for shown in [state, format!("{picture:?}"), captured.text()] {
        crate::test_support::assert_no_preview(&shown, marker);
        for coordinate in ["31337", "27182"] {
            assert!(!shown.contains(coordinate), "{shown}");
        }
    }
    desk.brain.close().await;
}

/// The worker refusing a capture before its frame ends it: the turn is refused with a single
/// capture answer, and later turns go on. Mutation: ignore the worker's close.
#[tokio::test]
async fn a_typed_capture_the_worker_refuses_is_refused_once() {
    let scratch = Scratch::new("typed-screen-worker-closed");
    let mut desk = Desk::new(&scratch);
    desk.capturing(1);
    let closed = Outcome::Closed(crate::screen::Closed::Refused(
        crate::screen::Refusal::WindowChanged,
    ));
    assert_eq!(desk.answer(1, None, closed), Some(refused(1)));
    assert_eq!(desk.last(), Some(Err(NoScreen::Uncaptured)));
    assert_eq!(desk.refused_once(refused(1)), (1, true));
    desk.brain.close().await;
}

/// A capture the worker refuses because its display changed or is mirrored, or because the system
/// didn't permit it, tells the shell which, before its frame or after it, with the lease still
/// answered once; any other refusal names nothing. The lease's own answer says the system didn't
/// permit the capture, and that any other was cancelled. Mutations: close both as `Uncaptured`; name nothing once the frame answered the lease.
#[tokio::test]
async fn a_typed_capture_refused_for_its_display_says_which() {
    use crate::coordinator::Effect;
    use crate::screen::{Closed, Refusal};
    use kumochi_protocol::message::{CaptureFailure, CaptureFor, ErrorKey};

    let scratch = Scratch::new("typed-screen-display-reason");
    let mut desk = Desk::new(&scratch);
    let changed = (NoScreen::DisplayChanged, ErrorKey::ScreenDisplayChanged);
    for (turn, held, refusal, why, key) in [
        (
            1,
            false,
            Refusal::DisplayChanged,
            changed.0,
            Some(changed.1),
        ),
        (
            2,
            false,
            Refusal::Mirrored,
            NoScreen::Mirrored,
            Some(ErrorKey::ScreenMirrored),
        ),
        (3, true, Refusal::DisplayChanged, changed.0, Some(changed.1)),
        (4, false, Refusal::WindowChanged, NoScreen::Uncaptured, None),
        (
            5,
            false,
            Refusal::NotPermitted,
            NoScreen::NotPermitted,
            Some(ErrorKey::ScreenNotPermitted),
        ),
    ] {
        desk.capturing(turn);
        let generation = held.then(|| {
            assert_eq!(desk.answer(turn, HELD, Outcome::Held), None);
            HELD.expect("a frame")
        });
        let closed = Outcome::Closed(Closed::Refused(refusal));
        let refused = desk.answer(turn, generation, closed).expect("refused");
        assert_eq!(desk.last(), Some(Err(why)), "turn {turn}");
        let mut told = vec![Effect::Control(ControlToShell::TurnRefused {
            turn,
            thread: None,
            reason: key.map(Into::into),
        })];
        if !held {
            let reason = match refusal {
                Refusal::NotPermitted => CaptureFailure::NotPermitted,
                _ => CaptureFailure::Cancelled,
            };
            told.push(Effect::Control(ControlToShell::CaptureFailed {
                capture_for: CaptureFor::Turn(turn),
                reason,
            }));
        }
        assert_eq!(desk.brain.handle(refused), Some(told), "turn {turn}");
    }
    desk.brain.close().await;
}

/// A frame held after the capture's deadline is retired and the turn refused with a single
/// capture answer. Mutation: ignore a late frame.
#[tokio::test]
async fn a_typed_frame_held_too_late_is_retired_and_refused() {
    let scratch = Scratch::new("typed-screen-held-late");
    let mut desk = Desk::new(&scratch);
    desk.capturing(1);
    let late = CaptureDeadline::after(Duration::ZERO);
    assert_eq!(
        desk.answer_by(1, HELD, Outcome::Held, late),
        Some(refused(1))
    );
    desk.retired(1).await;
    assert_eq!(desk.last(), Some(Err(NoScreen::Uncaptured)));
    assert_eq!(desk.refused_once(refused(1)), (1, true));
    desk.brain.close().await;
}

/// A seal that comes after the capture's deadline is retired and the turn refused; the held
/// frame already answered the lease, so there's no second answer. Mutation: ignore a late seal.
#[tokio::test]
async fn a_typed_picture_sealed_too_late_is_refused() {
    let scratch = Scratch::new("typed-screen-sealed-late");
    let mut desk = Desk::new(&scratch);
    desk.capturing(1);
    assert_eq!(desk.answer(1, HELD, Outcome::Held), None);
    let late = CaptureDeadline::after(Duration::ZERO);
    let refused = Input::TypedRefused {
        turn: 1,
        thread: None,
        reason: None,
    };
    assert_eq!(
        desk.answer_by(1, HELD, sealed(), late),
        Some(refused.clone())
    );
    desk.retired(1).await;
    assert_eq!(desk.last(), Some(Err(NoScreen::Uncaptured)));
    assert_eq!(desk.refused_once(refused), (0, true));
    desk.brain.close().await;
}

/// A worker that never answers ends the capture at the 1.5 s capture budget, not before, and
/// the turn is refused. Mutation: give the capture a longer deadline.
#[tokio::test]
async fn a_hung_typed_capture_is_refused_at_its_budget() {
    let scratch = Scratch::new("typed-screen-hung");
    let mut desk = Desk::new(&scratch);
    tokio::time::pause();
    let at = Instant::now();
    desk.capturing(1);
    let (_, display) = desk.rig.next().await;
    assert!(matches!(display, Request::Display { .. }), "{display:?}");
    assert!(
        tokio::time::timeout_at(
            at + Duration::from_millis(1499),
            next(&mut desk.brain.holds)
        )
        .await
        .is_err(),
        "the unanswered capture doesn't end early"
    );
    let event = tokio::time::timeout_at(
        at + Duration::from_millis(1501),
        next(&mut desk.brain.holds),
    )
    .await
    .expect("the capture ends at its budget");
    let Event::Typed(event) = event else {
        panic!("not the typed capture's answer");
    };
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    let refusal = desk.brain.typed_event(event, &mut link).unwrap();
    drop(link);
    assert_eq!(refusal, Some(refused(1)));
    assert_eq!(desk.last(), Some(Err(NoScreen::Uncaptured)));
    tokio::time::resume();
    desk.rig.held().await;
    desk.rig.confirm.send(true).unwrap();
    desk.brain.close().await;
}

/// B9. Under a blind default, a typed turn in the chat whose model the shell asked about reads,
/// captures and hands its picture to that model. Mutation: `typed_offered` gates the default
/// before the read.
#[tokio::test]
async fn a_typed_screen_turn_under_an_asked_offer_passes_a_blind_default() {
    use kumochi_protocol::message::ScreenRecipient;

    let scratch = Scratch::new("typed-screen-asked");
    let mut desk = Desk::new(&scratch);
    let luna = ModelChoice {
        model: ModelSlug::new("gpt-6-luna").unwrap(),
        ..sol()
    };
    set(&mut desk.brain, SettingsOp::SetDefaultModel(luna));
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    desk.brain.screen_holds_changed(&mut link).unwrap();
    drop(link);
    assert_eq!(
        gates(&mut desk.output).last(),
        Some(&ScreenHolds::Off(ScreenOff::ModelCantSee))
    );
    let asked = ControlToBrain::ScreenOfferFor(Some(ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: sol().model,
    }));
    let mut link = Link::new(&desk.out, &desk.queue, &desk.ready, &mut desk.tap);
    assert!(desk.brain.hold_control(&asked, &mut link).unwrap());
    drop(link);
    assert!(matches!(
        controls(&mut desk.output).as_slice(),
        [ControlToShell::ScreenOfferAnswered(ScreenHolds::On { slug, .. })] if *slug == sol().model
    ));
    desk.capturing(1);
    let (_, request) = desk.rig.next().await;
    assert!(matches!(request, Request::Display { .. }), "{request:?}");
    controls(&mut desk.output);
    assert_eq!(desk.answer(1, HELD, Outcome::Held), None);
    let Some(Input::TypedPicture(picture)) = desk.answer(1, HELD, sealed()) else {
        panic!("no picture");
    };
    assert_eq!(picture.recipient, desk.recipient(&sol()));
    desk.brain.close().await;
}

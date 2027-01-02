//! What the shell knows of the link and its own windows, and decides from them. No `NativeShell`
//! name appears here, so it is tested without the framework; `platform` runs it on the engine
//! thread.

#[cfg(test)]
use std::future::Future;
#[cfg(all(test, windows))]
use std::future::poll_fn;
#[cfg(test)]
use std::pin::{Pin, pin};
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime};

use async_channel::Sender;
#[cfg(test)]
use async_channel::{Receiver, RecvError, TryRecvError};
#[cfg(test)]
use kumochi_protocol::message::{
    CaptureFor, DockPosition, HeldScreen, LeaseGeneration, Phase, RunOrigin, SettingsOp,
};
use kumochi_protocol::message::{ControlToBrain, GestureId, ModelChoice, RunId, ThreadId};
#[cfg(test)]
use kumochi_render::Event as StageEvent;
#[cfg(test)]
use kumochi_scene::text::Bounded;
#[cfg(test)]
use kumochi_scene::theme::Theme;
use kumochi_shell_core::app_switch::Over;
pub(crate) use kumochi_shell_core::escape::EscapeAsk;
#[cfg(test)]
use kumochi_shell_core::escape::{Escape, Panel, SpeechEscapeOwner};
#[cfg(test)]
use kumochi_shell_core::input::TalkHeld;
#[cfg(test)]
use kumochi_shell_core::input::shortcut::binding::Listener;
#[cfg(test)]
use kumochi_shell_core::link::LinkEvent;
use kumochi_shell_core::link::{
    LinkHandle, LinkState, Refusal as LinkRefusal, RefusedFolder, Session,
};
use kumochi_shell_core::onboarding::{NameAdvance, ThisRun};
use kumochi_shell_core::platform::screen_watch::Changed;
#[cfg(test)]
use kumochi_shell_core::platform::screen_watch::Unstarted;
use kumochi_shell_core::presence::dock::Dock;
#[cfg(test)]
use kumochi_shell_core::presence::dock::Shown;
use kumochi_shell_core::presence::exclusion::machine::Slot;
use kumochi_shell_core::presence::geometry::Position;
#[cfg(test)]
use kumochi_shell_core::presence::geometry::peek::Visibility;

/// Kumo's facts as the pump tells the root.
pub(crate) use kumochi_shell_core::presence::kumo::Told;
use kumochi_shell_core::presence::kumo::task::Attention;
use kumochi_shell_core::presence::kumo::{Facts, Run, Voice};
use kumochi_shell_core::presence::role::{Capability, Report, Role};
use kumochi_shell_core::presence::surface::{Binding, Op, Request};
#[cfg(test)]
use kumochi_shell_core::presence::surface::{Failure, Outcome, SurfaceId};
use kumochi_shell_core::presence::wanted::Event as SurfaceEvent;
#[cfg(test)]
use kumochi_shell_core::presence::wanted::{
    Front, Generation, PeekEvent, Primary, Tab, WindowReport,
};
#[cfg(test)]
use kumochi_shell_core::presenter::Completion;
use kumochi_shell_core::presenter::{Naming, Refuser};
#[cfg(test)]
use kumochi_shell_core::settings::Update;
use kumochi_shell_core::settings::{Settings, VoiceModels};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::gates::CutView;
use kumochi_shell_core::voice::level::VoiceLevel;

#[cfg(test)]
use super::backstop::Backstop;
#[cfg(test)]
use super::capture::{Answer, Ask, Held, Refusal};
use super::capture::{Capture, Stand};
#[cfg(test)]
use crate::drawing::{Anchor, Drawings};
use crate::drawing::{DismissSample, SavedDrawingNotice};
#[cfg(test)]
use crate::platform::EscapeSource;
#[cfg(test)]
use crate::platform::erase::Press;
use crate::platform::erase::{Page, Screen};
#[cfg(test)]
use crate::platform::shortcut::Event as ShortcutEvent;
use crate::platform::shortcut::{
    Lease as ShortcutLease, PairedLease, Section as ShortcutSection, keys_wired_for,
};
use crate::platform::{Grants as _, Host as _, Login as _, Os, Watch as _};
use crate::ui::theme::Backdrop;

/// How long a request that asks the UI thread for something new, a bind or a place, waits for its
/// answer, and how long a quit waits for the binding's retire; an undo, a hide or a retire, has no
/// deadline. Sized from the backstop's grace, which keeps about 1.8 s spare past the link's quit
/// and `NativeShell`'s quit hooks: a quit's one retire fits in it.
// shortcut: a budget, not a measured bound: no UI-thread round trip has been measured; the native
// session measures the bind's before anything relies on this number.
pub(crate) const ANSWER: Duration = Duration::from_secs(1);

#[path = "shell/copy.rs"]
mod copy;
pub(crate) use copy::{Hint, PeekCopy};
#[path = "shell/announce.rs"]
mod announce;
pub(crate) use announce::Announcement;
#[path = "shell/about.rs"]
mod about;
#[path = "shell/chat.rs"]
pub(crate) mod chat;
#[path = "shell/check.rs"]
mod check;
pub(crate) use check::{CheckEvent, CheckView};
#[path = "shell/connections.rs"]
pub(crate) mod connections;
#[path = "shell/erase.rs"]
mod erase;
#[path = "shell/escape.rs"]
mod escape;
use escape::EscapeRole;
#[path = "shell/events.rs"]
pub(super) mod events;
pub(crate) use events::{
    Act, HoldEnd, HoldKey, KeyEffect, NarrationRetry, NativeEvent, Next, Pick, Post, SettingsPress,
    TypingAsk, TypingEvent, Verdict, WindowAsk, WindowEvent, fence_stops,
};
#[path = "shell/general.rs"]
mod general;
pub(crate) use general::{TaskbarAttempt, TaskbarRefresh};
#[path = "shell/grants.rs"]
mod grants;
pub(crate) use grants::{GrantPress, Visit};
#[path = "shell/hold.rs"]
mod hold;
pub(crate) use hold::{Join, Listen, MicEvent};
#[path = "shell/keys.rs"]
mod keys;
pub(crate) use keys::KeysLoss;
use keys::KeysRole;
pub(super) use keys::KeysState;
#[path = "shell/link.rs"]
mod link;
#[path = "shell/native.rs"]
mod native;
#[path = "shell/panel_placement.rs"]
mod panel_placement;
#[path = "shell/peek.rs"]
pub(crate) mod peek;
pub(crate) use peek::{DockGeometry, Presentation, Reopen};
#[path = "shell/perch.rs"]
mod perch;
#[path = "shell/pointer.rs"]
pub(crate) mod pointer;
#[path = "shell/privacy.rs"]
mod privacy;
#[path = "shell/pull.rs"]
pub(crate) mod pull;
#[path = "shell/pump.rs"]
mod pump;
pub(crate) use pump::{
    Begun, Drawing, Quit, Stage, answer_kind, before, linked, retired, serve, started,
};
#[cfg(test)]
pub(crate) use pump::{NoDrawing, narration, pump, run};
#[cfg(test)]
use pump::{NoStage, settle};
#[path = "shell/recovery.rs"]
mod recovery;
#[cfg(test)]
use recovery::PLACED_BACK_BY;
use recovery::{Offer, Recovery};
#[path = "shell/reply.rs"]
mod reply;
#[path = "shell/seat.rs"]
pub(crate) mod seat;
#[path = "shell/stage.rs"]
mod stage;
use stage::Scenes;
#[path = "shell/tray.rs"]
pub(crate) mod tray;
#[path = "shell/voice_settings.rs"]
pub(crate) mod voice_settings;
#[path = "shell/watch.rs"]
mod watch;
pub(crate) use watch::WatchAsk;
use watch::{Admission, ReleaseWatch, WatchPhase};
#[path = "shell/welcome.rs"]
mod welcome;

/// What an event owes the root beyond its one answer, in order.
#[derive(Debug)]
enum Owed {
    Act(Act),
    Next(Next),
}

/// The link and the shell's windows as this shell follows them, owned by the root's pump alone.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is its own fact, and `delete_everything` is the platform's capability"
)]
pub(crate) struct Shell {
    link: LinkHandle,
    pulls: pull::KumoPull,
    /// The open connection; every grant and refusal goes through it.
    session: Option<Session>,
    scenes: Scenes,
    dismissal_sample: Option<(DismissSample, Option<bool>)>,
    dismissal_available: bool,
    panel_placement: Option<panel_placement::PendingPanel>,
    /// The draw-timing fixture's question, until it is asked.
    fixture: Option<&'static str>,
    /// The default model sent on each open connection, for a brain started on the drawing replay
    /// ([`crate::platform::Host::replay_model`]).
    replay: Option<ModelChoice>,
    /// The connection whose answer to [`Self::replay`] the draw-timing fixture waits for: a turn
    /// doesn't wait for a model change still in flight. A refusal releases the question too (the
    /// brain's as an error then its answer, the link's as nothing owed), and it then starts no run.
    replay_owed: Option<u64>,
    /// Asked to quit: final.
    quit: bool,
    /// The hidden main window, bound as the dock's surface.
    dock: Binding,
    /// Where the dock goes, asked of the bound window.
    placing: Dock,
    peek: Option<peek::Peek>,
    /// The begun quit's wait, which ends when this drops: once the binding is settled.
    quitting: Option<Sender<()>>,
    /// When the bind was asked.
    asked: Option<Instant>,
    /// The bind's outcome, until the pump hands it on.
    decided: Option<Verdict>,
    /// The binding ended with its window while no bind was out, until the pump hands it on.
    ended: bool,
    /// The brain's settings as the shell last heard them, and the position saves it sent.
    prefs: Settings,
    taskbar: general::Taskbar,
    shortcut: ShortcutSection,
    /// `VoiceOver` is running, as the Mac last said.
    voice_over: bool,
    attention: Attention,
    copy: copy::Key<'static>,
    drawing_turn_notice: Option<(ThreadId, Text)>,
    drawing_notice_run: Option<RunId>,
    saved_drawing_notice: SavedDrawingNotice,
    /// Whether the view's peek is open, so each opening is announced once.
    voice: announce::PeekVoice,
    voice_models: VoiceModels,
    devices: voice_settings::Devices,
    sample: voice_settings::Sample,
    check: check::CheckOwner,
    /// The permission rows and their one attempt.
    grants: kumochi_shell_core::grants::Grants,
    /// The open attempt's press, and the page and section that drew it.
    pressed: Option<grants::Pressed>,
    /// How many attempts ended allowed, and the last one's grant, for the rows that announce it.
    allowed: (u64, Option<kumochi_shell_core::grants::Grant>),
    /// The link's state as its events last told it.
    linked: LinkState,
    /// The link's reason, read once as it last reported Failed.
    failed: Option<LinkRefusal>,
    /// The folder that refusal names, where the link found one: shown on the peek only.
    failed_folder: Option<RefusedFolder>,
    /// The failed link's recovery the pump serves after the link's channel ended.
    recovery: Recovery,
    /// Kumo's facts as the root last heard them.
    kumo: Told,
    /// The hold whose level the root last heard, if one was pending.
    heard: Option<GestureId>,
    offer: Offer,
    tray: tray::Tray,
    /// The last offer's id.
    offers: u64,
    keys: KeysRole,
    plain_escape: EscapeRole,
    /// The speech lease, as Kumo's voice and Esc's stop read it.
    speech: escape::Speech,
    /// The pending hold, its notice and its gates.
    hold: hold::HoldOwner,
    screen_seen: (u64, u64, bool),
    screen_publish: bool,
    /// The capture exclusion's lease; this shell's one request for it is refused.
    capture: Capture,
    watch: Option<ReleaseWatch>,
    display: Option<Changed>,
    /// The other app in front, which any drawing on screen is shown over.
    over: Over,
    watch_failed: bool,
    /// The input counter a screen release is stamped with after its cover; none leaves every
    /// hold voice only.
    counter: Option<fn() -> i64>,
    /// The richest backdrop the system can draw, as the root was last told; it starts at Solid.
    drawable: Backdrop,
    owed: Vec<Owed>,
    /// Both Chat hosts' history and the one run owner, including Delete everything's admission.
    pub(crate) chat: chat::Chat,
    /// The app window's page.
    page: Page,
    onboarding_run: ThisRun,
    reopen_app: bool,
    welcome_finish: welcome::FinishOffer,
    welcome_name_advance: NameAdvance,
    /// Settings › Models' picker, while it's open, and the host and view it was opened from.
    settings_picker: Option<(
        voice_settings::Admission,
        kumochi_shell_core::picker::Picker,
    )>,
    /// What the root was last told the app window shows.
    screen: Screen,
    connections: connections::Mounted,
    /// Whether this shell takes a confirmation: the platform's [`Host::DELETE_EVERYTHING`], which
    /// the tests set themselves.
    delete_everything: bool,
    /// This build offers a model server on this computer; only a test turns it on.
    local_chat: bool,
    /// The opening a confirmation is taken for now, and the last one issued.
    opening: Option<u64>,
    openings: u64,
    /// The app window the page is shown in: [`Screen::window`].
    window: u64,
    /// What the last Clear of Kumo's chat came to, until the next Settings visit.
    clear_said: Option<Text>,
    /// Open when Windows starts, as the system's entry last read.
    login: crate::platform::settings_view::LoginDisplay,
    /// The profile's folder didn't open, until the next press or Settings visit.
    folder_failed: bool,
    /// The documents the platform found to open, and whether the last one failed to, until the
    /// next Settings visit.
    about: crate::platform::settings_view::AboutDisplay,
}

impl Shell {
    #[cfg(test)]
    pub(crate) fn new(link: LinkHandle) -> Self {
        Self::reopening(link, Reopen::Unread)
    }

    /// A shell that starts from `reopen`, on a system that brings an app's windows back after a
    /// relaunch or one that never does, whatever this one does.
    #[cfg(test)]
    pub(crate) fn reopening(link: LinkHandle, reopen: Reopen) -> Self {
        let mut shell = Self::with_chat(link, chat::Chat::default(), CutView::default());
        shell.peek = Some(peek::Peek::new(reopen));
        shell
    }

    fn with_chat(link: LinkHandle, chat: chat::Chat, cuts: CutView) -> Self {
        let prefs = Settings::default();
        let grants = Self::usable_grants(Os::GATED, Os::REPORT, grants::DISPLAYS);
        let shortcut = ShortcutSection::project(&prefs.shortcut, KeysState::Armed)
            .granting(grants.row(kumochi_shell_core::grants::Grant::Keys));
        Self {
            link,
            pulls: pull::KumoPull::default(),
            session: None,
            scenes: Scenes::Refused(Refuser::default()),
            dismissal_sample: None,
            dismissal_available: false,
            panel_placement: None,
            fixture: None,
            replay: Os::replay_model(),
            replay_owed: None,
            quit: false,
            dock: Binding::new(Slot::Dock),
            placing: Dock::new(ANSWER),
            peek: Some(peek::Peek::new(
                if <Os as crate::platform::Panels>::POPOUT_CAN_REOPEN {
                    Reopen::Unread
                } else {
                    Reopen::Never
                },
            )),
            quitting: None,
            asked: None,
            decided: None,
            ended: false,
            prefs,
            shortcut,
            voice_over: false,
            attention: Attention::default(),
            copy: copy::Key::default(),
            drawing_turn_notice: None,
            drawing_notice_run: None,
            saved_drawing_notice: SavedDrawingNotice::Unseen,
            voice: announce::PeekVoice::default(),
            voice_models: Os::VOICE_MODELS,
            taskbar: general::Taskbar::with_setter(Os::SET_TASKBAR),
            devices: voice_settings::Devices::for_host(),
            sample: voice_settings::Sample::default(),
            check: check::CheckOwner::default(),
            grants,
            pressed: None,
            allowed: (0, None),
            linked: Told::UNLINKED.facts.link,
            failed: None,
            failed_folder: None,
            recovery: Recovery::Unheld,
            kumo: Told::UNLINKED,
            heard: None,
            offer: Offer::None,
            tray: tray::Tray::default(),
            offers: 0,
            keys: KeysRole::default(),
            plain_escape: EscapeRole::default(),
            speech: escape::Speech::default(),
            hold: hold::HoldOwner::sharing(cuts),
            screen_seen: (0, 0, false),
            screen_publish: false,
            capture: Capture::default(),
            watch: None,
            display: None,
            over: Over::new(std::process::id()),
            watch_failed: false,
            counter: Os::RELEASE_COUNTER,
            drawable: Backdrop::Solid,
            owed: Vec::new(),
            chat,
            page: Page::Hidden,
            onboarding_run: ThisRun::Owed,
            reopen_app: false,
            welcome_finish: welcome::FinishOffer::Idle,
            welcome_name_advance: NameAdvance::default(),
            settings_picker: None,
            screen: Screen::default(),
            connections: connections::Mounted::default(),
            delete_everything: Os::DELETE_EVERYTHING,
            local_chat: kumochi_protocol::constants::LOCAL_CHAT,
            opening: None,
            openings: 0,
            window: 0,
            clear_said: None,
            login: crate::platform::settings_view::LoginDisplay {
                offered: Os::LOGIN,
                ..Default::default()
            },
            folder_failed: false,
            about: crate::platform::settings_view::AboutDisplay::default(),
        }
    }

    /// Asks the UI thread to bind the hidden main window as the dock's surface, if `report` has
    /// a backend for its role; otherwise nothing is asked, ever. A missing keys backend leaves
    /// the dock and shortcut editor unwired, not failed.
    pub(crate) fn start(&mut self, report: Report, now: Instant) -> Option<Post> {
        if !keys_wired_for(report) {
            self.keys.state = KeysState::Unwired;
            self.grants = Self::usable_grants(Os::GATED, report, grants::DISPLAYS);
            self.shortcut = ShortcutSection::project(&self.prefs.shortcut, self.keys.state)
                .voicing(self.voice_over);
        }
        self.plain_escape.failed |= report.get(Role::Escape) != Capability::Available;
        self.watch_failed |= report.get(Role::Pointer) != Capability::Available;
        let request = self.dock.bind(report, now.checked_add(ANSWER)?).ok()?;
        self.asked = Some(now);
        Some(self.post(request))
    }

    /// The connection's settings came with the dock's saved position: the dock goes there once
    /// its window is bound, and shows nothing before.
    pub(crate) fn settings(&mut self, position: Position, now: Instant) -> Option<Post> {
        let request = self.placing.want(position, &mut self.dock, now)?;
        Some(self.post(request))
    }

    /// Tells the root Kumo's facts when what it holds changes. A completion's hop or a reply's
    /// Done window ends with no event, so its facts go with what follows them and when: the view's
    /// presenter wakes for that deadline, and the pump arms nothing for Kumo. A speech lease's end
    /// moves while the speaker plays, so it isn't one: the pump wakes at it and reads it again.
    fn tell_kumo(&mut self, now: Instant) {
        self.read_speech(now);
        let glance = copy::Glance::read(self.session.as_ref(), &self.prefs);
        let speaking = self.speaking(now);
        let live = match self.linked {
            LinkState::Failed | LinkState::StoreFull | LinkState::Busy => Facts {
                run: match self.kumo.at(now).run {
                    failed @ Run::Failed(_) => failed,
                    _ => Run::Failed(now),
                },
                ..Facts::READY
            },
            link => Facts {
                link,
                voice: if speaking.is_some() {
                    Voice::Speaking
                } else if glance.voice_off() {
                    Voice::Off
                } else {
                    Voice::On
                },
                run: (self.hold.failed(now)).map_or(Facts::READY.run, |(at, _)| Run::Failed(at)),
                listening: matches!(
                    self.hold.state.status,
                    Some(Text::HoldListening | Text::HoldNearLimit)
                ),
                ..Facts::READY
            },
        };
        let wall = SystemTime::now();
        let runs = self.chat.runs();
        let view = self.attention.project(&runs, live, now, wall);
        let playing = speaking
            .filter(|_| live.voice == Voice::Speaking)
            .map(|(run, _)| run);
        let facts = runs.kumo_reply_expression(view.facts, playing, now);
        // A hop hides the reply's expression, so at most one of the two ends is ahead.
        let then = view
            .hop_ends
            .or_else(|| runs.reply_expression_ends(&facts))
            .map(|end| (end, self.attention.project(&runs, live, end, wall).facts));
        drop(runs);
        let told = Told { facts, then };
        if self.kumo.settled(now) != told {
            self.kumo = told;
            self.owed.push(Owed::Next(Next::Kumo(told)));
        }
        // One clone of the gate owner's level as it begins, a hold's or Welcome's check's, and a
        // silent level once it ends, however.
        let owner = (self.hold.state.pending.as_ref())
            .map(|hold| (hold.token().gesture(), hold.level()))
            .or_else(|| self.check.heard());
        if owner.map(|(gesture, _)| gesture) != self.heard {
            self.heard = owner.map(|(gesture, _)| gesture);
            let level = owner.map_or_else(VoiceLevel::default, |(_, level)| level.clone());
            self.owed.push(Owed::Next(Next::Heard(level)));
        }
        let (control, stops) = self.control_or_warning(now);
        let local = self.chat.runs().answering_locally().map(str::to_owned);
        let key = copy::Key::project(
            view.facts.mood(now),
            view.notice.map(|row| row.title.as_str()),
            view.failure.and_then(|(_, cause)| cause),
            glance,
            self.linked,
            self.failed,
            self.keys,
            self.offer,
            self.hold.failed(now).map(|(_, text)| text),
            self.attention.working(),
        )
        .naming(self.failed_folder.as_ref())
        .answered_by(local.as_deref())
        .answer(self.hold.answered.as_ref())
        .glance_line(self.peek_notice(), self.answer_line())
        .escape(control, self.escape_held(now))
        .stops(stops.as_deref())
        .on(self.peek.as_ref());
        let event = match (key.status_word(), view.facts.run) {
            (Text::KumoDone, Run::Done(_)) => self
                .session
                .as_ref()
                .zip(view.notice.and_then(|row| row.task?.latest_run))
                .map(|(session, completed)| {
                    announce::StatusEvent::Completion(session.generation(), completed.id)
                }),
            (Text::PeekShortcutFailed, _) => Some(announce::StatusEvent::ShortcutFailed),
            (word, _) if copy::link_failure(word) => Some(announce::StatusEvent::LinkFailure(word)),
            (_, Run::Failed(_)) if key.is_failure() => {
                self.session
                    .as_ref()
                    .zip(view.failure)
                    .map(|(session, (run, _))| {
                        announce::StatusEvent::Failure(session.generation(), run)
                    })
            }
            _ => None,
        };
        let reason = self.reason_to_say();
        let unsaved = self.unsaved_to_say(&key);
        let spoken = (self.voice).announce(&key, event, reason, &mut self.hold.reasoned, unsaved);
        let lines = key.changed(&mut self.copy).map(Next::PeekCopy);
        let nexts = lines.into_iter().chain(spoken.map(Next::Announce));
        self.owed.extend(nexts.map(Owed::Next));
    }

    /// The request for the UI thread, with its deadline; a placement, which can make the dock's
    /// proxy, revokes a capture exclusion's lease first.
    fn post(&mut self, request: Request) -> Post {
        if matches!(request.op, Op::Place(_)) {
            self.capture.revoke();
        }
        let due = match request.op {
            Op::Bind => self.dock.due(),
            Op::Place(_) | Op::Hide => self.placing.due(),
            Op::Retire => None,
        };
        Post { request, due }
    }

    fn ask_quit(&mut self) -> Option<Act> {
        self.end(Act::Quit)
    }

    /// The link ended for an erase: the shell ends for a fresh one, once, and nothing quits after.
    /// The window's row is owed first and the restart after it, so the root hears them in order.
    fn restart(&mut self) -> Option<Act> {
        self.erase_screen();
        if let Some(act) = self.end(Act::Restart) {
            self.owed.push(Owed::Act(act));
        }
        None
    }

    fn end(&mut self, act: Act) -> Option<Act> {
        self.connections.retire_key();
        self.voice.quit();
        self.images_quit();
        self.hold_quit();
        self.check_end();
        let released = self.grants_quit();
        self.owed.extend(
            released
                .into_iter()
                .map(|effect| Owed::Next(Next::Grant(effect))),
        );
        self.offer = Offer::None;
        self.attention.disconnected();
        self.prefs.shortcut.close();
        self.publish_shortcut();
        (!std::mem::replace(&mut self.quit, true)).then_some(act)
    }

    /// One delivered frame: its credit on its own connection, then a refusal of the scene a call
    /// draws on. A refusal the mailbox won't take seals the connection.
    fn frame(&mut self, generation: u64, naming: Option<Naming<'_>>, bytes: u32) -> Option<Act> {
        let Scenes::Refused(refuser) = &mut self.scenes else {
            return None;
        };
        let disposal = refuser.data(generation, naming.unwrap_or(Naming::Other), bytes)?;
        let session = self.session.as_ref()?;
        session.grant(disposal.credit);
        let scene = disposal.refuse?;
        tracing::warn!("a scene was refused: this shell draws nothing");
        if self
            .link
            .send_control(session, ControlToBrain::SceneFailed { scene })
        {
            return None;
        }
        self.end_session()
    }

    fn end_session(&mut self) -> Option<Act> {
        let session = self.session.take()?;
        session.close();
        self.forget_scenes();
        self.pair_lost();
        Some(Act::End(self.link.clone(), session))
    }

    /// The shell ends the pair itself: what a clear or erase may have removed goes, and a lost
    /// hold says what became of its words, while `Runs` still know the pair, then the chat forgets it.
    fn pair_lost(&mut self) {
        self.reset_drawing_notices();
        self.chat.forget_unconfirmed();
        self.hold_lost();
        self.attention.disconnected();
        self.chat.disconnected();
    }
}

#[cfg(test)]
#[path = "shell_tests.rs"]
pub(in crate::platform) mod tests;

#[cfg(test)]
#[path = "capture_tests.rs"]
mod capture_tests;

#[cfg(test)]
#[path = "shell_native_tests.rs"]
mod native_tests;

#[cfg(test)]
#[path = "shell_tray_tests.rs"]
pub(super) mod tray_tests;

#[cfg(test)]
#[path = "shell_drawing_tests.rs"]
mod drawing_tests;

#[cfg(test)]
#[path = "shell_erase_tests.rs"]
mod erase_tests;

#[cfg(test)]
#[path = "shell_general_tests.rs"]
mod general_tests;

#[cfg(test)]
#[path = "shell_models_tests.rs"]
mod models_tests;

#[cfg(test)]
#[path = "shell_privacy_tests.rs"]
mod privacy_tests;

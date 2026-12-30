//! What each event from the link changes.

use std::time::{Instant, SystemTime};

use kumochi_protocol::message::{
    CaptureFor, ConnectionKind, ControlToBrain, DataToShell, ErrorKey, HeldScreen, Phase,
    RunOrigin, SettingsOp, SettingsView,
};
use kumochi_scene::text::Bounded;
use kumochi_shell_core::chat_notice::Source;
use kumochi_shell_core::link::{LinkEvent, LinkState, Refusal, Session, policy, scene_naming};
use kumochi_shell_core::onboarding::NameAdvance;
use kumochi_shell_core::presence::dock::Shown;
use kumochi_shell_core::presence::kumo::Run;
use kumochi_shell_core::presence::wanted::{Event as SurfaceEvent, PeekEvent};
use kumochi_shell_core::runs::{Registration, RunTail};
use kumochi_shell_core::settings::{Error, Update};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::threads::chat::Connected;

use super::general::FIELDS;
use super::{Act, Next, Owed, Scenes, Shell, chat, copy};
use crate::drawing::SavedDrawingNotice;

impl Shell {
    fn receive_settings(&mut self, generation: u64, view: SettingsView, update: Update) {
        if self.chat.runs().maintenance_connection() {
            return;
        }
        let appearance = view.appearance;
        let unsent = FIELDS
            .map(|field| (field.error(&self.prefs) == Some(&Error::Offline)).then_some(field));
        let pair = self
            .session
            .as_ref()
            .filter(|session| session.open())
            .map(|session| (&self.link, session));
        if self
            .prefs
            .receive_and_replay_dock(pair, generation, view, update)
        {
            self.owed.push(Owed::Next(Next::Appearance(appearance)));
            if let Scenes::Drawn(drawings) = &mut self.scenes {
                drawings.saved_look(appearance.look);
            }
            self.want_saved(self.prefs.dock_position_choice());
            self.profile_opened(generation);
            if let (Some(view), Some(pair)) = (self.prefs.view(), self.session.as_ref()) {
                self.chat.settings(view, pair);
            }
            let now = Instant::now();
            self.sync_welcome(now);
            self.save_edited_fields(unsent.into_iter().flatten());
            self.reopen_window(now);
            if let Some(answer) = self.prefs.take_quit_warning_answer() {
                self.quit_warning_answered(generation, answer, now);
            }
            self.sync_taskbar();
            self.screen_recheck();
        }
    }

    /// Applies one event, in the order the link sent it, and says what the root must do.
    #[expect(
        clippy::too_many_lines,
        reason = "the final match names every link event, so a new one needs its disposition"
    )]
    pub(crate) fn apply(&mut self, event: LinkEvent) -> Option<Act> {
        // Capture bookkeeping runs before the event is handled: ask whether a new event needs it.
        match &event {
            LinkEvent::State(_) => self.capture.revoke(),
            LinkEvent::CaptureDone {
                generation,
                capture_for,
            }
            | LinkEvent::CaptureFailed {
                generation,
                capture_for,
                ..
            } => self.capture.finished(*generation, *capture_for),
            _ => {}
        }
        // A lost hold reads the target the box shows before `Runs` forget the pair's main chat.
        if !self.quit && matches!(event, LinkEvent::State(_)) {
            self.chat.forget_unconfirmed();
            self.hold_lost();
        }
        self.erase_heard(&event);
        if self.quit {
            self.excluding(Instant::now());
            return None;
        }
        self.connections_heard(&event);
        self.capture_heard(&event);
        match event {
            LinkEvent::State(_) => self.hold_cancel(),
            LinkEvent::Connected(ref session) => self.hold_connected(session),
            LinkEvent::RunState {
                phase: Phase::Thinking | Phase::Answering,
                ..
            } => self.wake_stage(),
            LinkEvent::Settings {
                generation,
                answer: true,
                ..
            } if self.replay_owed == Some(generation) => self.replay_owed = None,
            // Whether the brain takes a hold's screen now, on this pair only.
            LinkEvent::ScreenHolds {
                generation,
                ref state,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                let turned_off = {
                    let mut runs = self.chat.runs_mut();
                    let before = runs.holds_turned_off();
                    runs.set_screen_holds(state.clone());
                    !before && runs.holds_turned_off()
                };
                if turned_off {
                    #[expect(
                        clippy::redundant_closure_for_method_calls,
                        reason = "the method's path fixes the driver's lifetime before the borrow names it"
                    )]
                    self.drive(|driver| driver.marks_off());
                }
            }
            LinkEvent::ScreenOfferAnswered {
                generation,
                ref state,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.open() && session.generation() == generation) =>
            {
                let target = self.chat.screen_request_target(&self.prefs);
                let turned_off = {
                    let mut runs = self.chat.runs_mut();
                    let before = runs.holds_turned_off();
                    runs.screen_answered(generation, target, state.clone(), Instant::now());
                    !before && runs.holds_turned_off()
                };
                if turned_off {
                    #[expect(
                        clippy::redundant_closure_for_method_calls,
                        reason = "the method's path fixes the driver's lifetime before the borrow names it"
                    )]
                    self.drive(|driver| driver.marks_off());
                }
            }
            // Credited with every other frame below; only the catalog is kept here.
            LinkEvent::Data {
                generation,
                message:
                    DataToShell::Models {
                        connection,
                        ref models,
                        ref images,
                    },
                ..
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                if connection == ConnectionKind::AnthropicKey
                    && models.is_empty()
                    && !self.accounts().settled(connection)
                {
                    self.prefs.clear_models(connection);
                } else {
                    self.prefs.set_models(connection, models.clone());
                    self.prefs.set_image_models(connection, images.clone());
                }
                self.chat.set_models(self.prefs.model_choices());
                self.screen_recheck();
            }
            LinkEvent::LocalServer {
                generation,
                ref saved,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.prefs.set_local_server(saved.clone());
            }
            LinkEvent::VoiceHold {
                generation,
                gesture,
                status,
            } => self.hold_status(generation, gesture, status, Instant::now()),
            LinkEvent::Data {
                generation,
                ref message,
                ..
            } => self.hold_data(generation, message),
            _ => {}
        }
        // Read once every fact this event brought is kept, or a press right after it goes by the last
        // one's. The brain tells of a saved local model before the accounts' states, so it counts
        // from the first of them, its list still on the way.
        self.chat.set_connected(
            if self.no_engine()
                && !self.prefs.saves_local_model()
                && self.prefs.model_choices().next().is_none()
            {
                Connected::Nothing
            } else {
                Connected::Something
            },
        );
        let mut ran = self.chat_heard(&event);
        if let Some(applied) = &mut ran
            && let LinkEvent::RunState {
                generation,
                run,
                thread,
                phase,
                origin,
                ..
            } = event
        {
            if phase == Phase::Thinking
                && origin.is_some()
                && matches!(applied.registration, Registration::Named(_))
            {
                self.drawing_turn_notice = self
                    .drawing_turn_notice
                    .filter(|(owner, _)| *owner != thread);
                if self.saved_drawing_notice == SavedDrawingNotice::Showing {
                    self.saved_drawing_notice = SavedDrawingNotice::Dismissed;
                }
            }
            let tail = RunTail {
                run,
                thread,
                control_closed: false,
                data_ended: false,
            };
            self.hold_run(generation, tail, phase, origin, applied);
            self.drive(|driver| {
                driver.marks_run(run, origin, applied.visible);
                driver.registered(generation, run, applied);
            });
        }
        self.compose_heard(&event, ran.as_ref());
        self.spoken_told(Instant::now());
        self.ask_fixture();
        self.attention
            .apply(&event, || (Instant::now(), SystemTime::now()));
        self.tasks_heard(&event);
        self.edits_heard(&event);
        // Streamed text, drawing and its narration never move a task, so they don't project the
        // overview again.
        if !matches!(
            event,
            LinkEvent::Data { .. } | LinkEvent::SceneData { .. } | LinkEvent::NarrationReady(_)
        ) {
            self.chat.tasks_changed();
        }
        let stopped_link = matches!(
            event,
            LinkEvent::State(LinkState::Failed | LinkState::StoreFull | LinkState::Busy)
        ) && !matches!(
            self.linked,
            LinkState::Failed | LinkState::StoreFull | LinkState::Busy
        );
        match &event {
            LinkEvent::Connected(session) if session.open() => self.linked = LinkState::Connected,
            LinkEvent::State(state) => {
                self.linked = *state;
                if *state == LinkState::Failed {
                    let (reason, folder) = self.link.failure().unzip();
                    (self.failed, self.failed_folder) = (reason, folder.flatten());
                }
            }
            _ => {}
        }
        let replaced = match &event {
            LinkEvent::Connected(session) => self
                .session
                .as_ref()
                .is_some_and(|old| old.generation() != session.generation()),
            LinkEvent::State(_) => self.session.is_some(),
            _ => false,
        };
        if replaced {
            self.reopen_app = false;
            self.reset_drawing_notices();
            self.grant_end_open(kumochi_shell_core::grants::End::Invalid);
        }
        let act = match event {
            LinkEvent::DrawingNotice {
                generation,
                key: key @ (ErrorKey::DrawingReplacementFailed | ErrorKey::DrawingNotReturned),
                thread,
                run,
            } if self.session.as_ref().is_some_and(|session| {
                session.open() && session.generation() == generation
            }) && !self.chat.runs().maintenance_connection() =>
            {
                let runs = self.chat.runs();
                let loss = key == ErrorKey::DrawingReplacementFailed;
                let admissible = loss || (run == runs.newest_run() && !runs.output_fenced(run));
                let supersedes = loss
                    && self.drawing_notice_run == Some(run)
                    && self.drawing_turn_notice == Some((thread, Text::DrawingNotReturned));
                if admissible
                    && (supersedes || self.drawing_notice_run.is_none_or(|previous| run > previous))
                {
                    self.drawing_notice_run = Some(run);
                    let text = if loss {
                        Text::DrawingReplacementFailed
                    } else {
                        Text::DrawingNotReturned
                    };
                    self.drawing_turn_notice = Some((thread, text));
                }
                None
            }
            LinkEvent::Connected(session) => {
                self.sample_disconnected();
                self.welcome_name_advance = NameAdvance::default();
                if let Scenes::Refused(refuser) = &mut self.scenes {
                    refuser.connected(session.generation());
                }
                let open = session.open();
                // Only once the pair is up: the brain drops a shell op that comes before it. A
                // closed session refuses it in `send_control`.
                if let Some(choice) = &self.replay {
                    // shortcut: its answer isn't a pending setting, so a setting changed before it
                    // lands takes it; first light's replay only, until the replay keeps a model.
                    let op = ControlToBrain::Settings(SettingsOp::SetDefaultModel(choice.clone()));
                    let sent = self.link.send_control(&session, op);
                    if !sent {
                        tracing::warn!("the drawing replay's model wasn't sent");
                    }
                    self.replay_owed = sent.then_some(session.generation());
                }
                self.session = Some(session);
                #[expect(
                    clippy::redundant_closure_for_method_calls,
                    reason = "the method's path fixes the driver's lifetime before the borrow names it"
                )]
                self.drive(|driver| driver.connected());
                open.then_some(Act::Opened)
            }
            LinkEvent::State(state) => {
                self.sample_disconnected();
                self.welcome_name_advance = NameAdvance::default();
                self.session = None;
                self.forget_scenes();
                self.prefs.disconnected();
                self.save_edited_fields(FIELDS);
                match state {
                    // No Retry is offered for a pair an install left mixed: it would start the
                    // same brain again.
                    LinkState::Failed if self.failed == Some(Refusal::MixedPair) => Some(Act::Repair),
                    // A link that can't retry ends the shell on its failure, unless that names a
                    // recovery of its own: the dock shows it with nothing offered, and the user quits.
                    LinkState::Failed if !self.link.retries() && copy::has_recovery(self.failed) => {
                        self.show_recovery()
                    }
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy if !self.link.retries() => {
                        self.ask_quit()
                    }
                    // A placed dock's tray may offer Retry; the shell waits only once it shows.
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy if self.offer_on_page() => None,
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy
                        if matches!(self.placing.shown(), Shown::At(_)) && !self.dock.settled() =>
                    {
                        self.ask_offer();
                        None
                    }
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy
                        if self.place_for_retry() =>
                    {
                        None
                    }
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy | LinkState::OutputUnavailable => {
                        self.ask_quit()
                    }
                    LinkState::Restarting => self.restart(),
                    LinkState::Reconnecting => Some(Act::Reconnecting),
                    LinkState::Connecting | LinkState::Connected => None,
                }
            }
            LinkEvent::Data {
                generation,
                message,
                bytes,
            } if chat::takes(&message) => {
                self.chat_data(generation, message, bytes);
                None
            }
            LinkEvent::Data {
                generation,
                message,
                bytes,
            } => match self.drive(|driver| driver.data(generation, bytes)) {
                Some(()) => None,
                None => self.frame(generation, scene_naming(&message), bytes),
            },
            LinkEvent::SceneData {
                generation,
                frame,
                bytes,
            } => {
                if matches!(self.scenes, Scenes::Drawn(_)) {
                    let current = self.session.as_ref().map(Session::generation);
                    let disposition =
                        policy::scene_disposition(&self.chat.runs(), current, generation, &frame);
                    self.drive(|driver| driver.scene(generation, frame, bytes, disposition));
                    None
                } else {
                    self.frame(generation, scene_naming(&frame), bytes)
                }
            }
            // Control lists owe no credit; the drawing owner learns the connection's scenes.
            LinkEvent::ScenesV1 { generation, scenes } => {
                self.drive(|driver| driver.described(generation, &scenes));
                None
            }
            LinkEvent::Scenes(_) => {
                if let Some(generation) = self.session.as_ref().map(Session::generation) {
                    self.drive(|driver| driver.described(generation, &Bounded::default()));
                }
                None
            }
            LinkEvent::Settings {
                generation,
                view,
                answer,
            } => {
                let update = if answer {
                    Update::Answer
                } else {
                    Update::Unsolicited
                };
                self.receive_settings(generation, view, update);
                None
            }
            LinkEvent::Update { generation, view } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.prefs.set_update(view);
                None
            }
            LinkEvent::Ollama { generation, reply } => {
                if let Some(session) = self.session.as_ref().filter(|s| s.generation() == generation && s.open()) {
                    self.prefs.ollama_reply(reply, |op| self.link.send_control(session, ControlToBrain::Settings(op)));
                }
                None
            }
            LinkEvent::LocalModels {
                generation,
                address,
                result,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.prefs.set_local_models(address, result);
                None
            }
            LinkEvent::MainChatCleared {
                generation,
                request,
                thread,
                outcome,
            } => {
                self.main_chat_cleared(generation, request, thread, outcome);
                None
            }
            // The store's physical cleanup debt, on reconnect and on change: Privacy says the
            // old copies stay until it can run.
            LinkEvent::HistoryCleanupPending {
                generation,
                pending,
            } => {
                self.chat
                    .runs_mut()
                    .receive_history_cleanup_pending(generation, pending);
                None
            }
            LinkEvent::SpokenRepliesDefaulted { generation, view } => {
                self.receive_settings(generation, view, Update::SpokenRepliesDefaulted);
                self.offer_deferred_talk_back(generation);
                None
            }
            // A refused save on this connection puts the dock back where the brain holds it.
            LinkEvent::Error { generation, error }
                if self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.generation() == generation) =>
            {
                let (_, restore) = self.prefs.link_error(&error, Source::Account);
                self.want_saved(restore);
                None
            }
            LinkEvent::Voice { generation, view } => {
                if self.prefs.receive_voice(
                    self.session.as_ref().filter(|s| s.open()).map(Session::generation),
                    generation,
                    view,
                ) && self.prefs.finish_talk_back_setup() {
                    self.offer_deferred_talk_back(generation);
                }
                self.ask_fixture();
                None
            }
            // A refused capture, or an answer without the screen's picture, has nothing to mark.
            LinkEvent::CaptureFailed {
                generation,
                capture_for: CaptureFor::Gesture(gesture),
                ..
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.drive(|driver| driver.marks_dropped(gesture));
                None
            }
            LinkEvent::CaptureFailed {
                generation,
                capture_for: CaptureFor::Turn(turn),
                ..
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.drive(|driver| driver.marks_dropped_for(RunOrigin::Typed { turn }));
                None
            }
            LinkEvent::HoldScreen {
                generation,
                gesture,
                outcome,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.generation() == generation) =>
            {
                self.chat.runs_mut().hold_screen(gesture, outcome);
                if outcome != HeldScreen::Screen {
                    self.drive(|driver| driver.marks_dropped(gesture));
                }
                None
            }
            LinkEvent::VoicePreview {
                generation,
                request,
                state,
            } if self
                .session
                .as_ref()
                .is_some_and(|session| session.open() && session.generation() == generation) => {
                self.sample_heard(request, state);
                None
            }
            LinkEvent::NarrationReady(wake) => {
                self.drive(|driver| driver.narration_ready(wake));
                None
            }
            // The capture pass above settled these.
            LinkEvent::CaptureDone { .. }
            | LinkEvent::CaptureFailed { .. }
            // Stale: an error from another connection, or with none open, has no save to undo.
            | LinkEvent::Error { .. }
            // Another connection's.
            | LinkEvent::LocalServer { .. }
            | LinkEvent::LocalModels { .. }
            | LinkEvent::Update { .. }
            // These control events were offered to their mounted owners above.
            | LinkEvent::Account { .. }
            | LinkEvent::Connections { .. }
            | LinkEvent::GitHub { .. }
            | LinkEvent::ActionState { .. }
            | LinkEvent::IssueRefused { .. }
            | LinkEvent::IssueUnavailable { .. }
            | LinkEvent::ScreenHolds { .. }
            | LinkEvent::ScreenOfferAnswered { .. }
            | LinkEvent::RunState { .. }
            | LinkEvent::VoiceHold { .. }
            | LinkEvent::ThreadsChanged
            | LinkEvent::TaskAttention { .. }
            | LinkEvent::TaskCounts { .. }
            | LinkEvent::TurnRefused { .. }
            | LinkEvent::TurnKept { .. }
            | LinkEvent::TextReady { .. }
            // Nothing asks for this yet: no model is offered `focus` or `create_task` (tools.md), and
            // this shell never sends `AskAbout`.
            | LinkEvent::Focus { .. }
            | LinkEvent::DrawingNotice { .. }
            // The rest answer flows this shell never starts: holds, queued audio, requests.
            | LinkEvent::HoldScreen { .. }
            | LinkEvent::VoicePreview { .. }
            | LinkEvent::VoicePreviewReady { .. }
            | LinkEvent::KeyStage { .. }
            | LinkEvent::GitHubError { .. }
            // `erase_heard` took it.
            | LinkEvent::ProfileErase { .. }
            // `chat_heard` took it.
            | LinkEvent::ModelChoice { .. }
            | LinkEvent::LinkPreview { .. }
            | LinkEvent::MovedToLocal { .. }
            | LinkEvent::LocalSlow { .. }
            // `edits_heard` took it.
            | LinkEvent::ThreadDeleted { .. } => None,
            // A debug brain's fixture-engine notice comes unasked on connect and owes no reply.
            #[cfg(debug_assertions)]
            LinkEvent::FixtureEngineActive { .. } => None,
        };
        let now = Instant::now();
        let ended = self.chat.runs_mut().take_ended();
        if let Some(run) = ended {
            self.drive(|driver| driver.marks_ended(run, now));
        }
        self.publish_shortcut();
        self.screen_moved();
        self.excluding(now);
        self.hold_settle(now);
        let before = self.kumo.at(now).run;
        self.tell_kumo(now);
        if let Run::Failed(at) = self.kumo.facts.run
            && (stopped_link || before != Run::Failed(at))
        {
            self.surface(
                SurfaceEvent::Peek(PeekEvent::Failed(if stopped_link { now } else { at })),
                now,
            );
        }
        act
    }

    /// The event channel ended, so the link is gone: quit, unless a failure already asked.
    pub(crate) fn closed(&mut self) -> Option<Act> {
        self.ask_quit()
    }
}

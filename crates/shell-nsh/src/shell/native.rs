//! What each event from the UI thread changes.

use std::time::Instant;

use kumochi_protocol::message::CaptureFor;
use kumochi_shell_core::input::shortcut::binding::Listener;
use kumochi_shell_core::platform::screen_watch::Unstarted;
use kumochi_shell_core::presence::dock::Shown;
use kumochi_shell_core::presence::exclusion::machine::Slot;
use kumochi_shell_core::presence::surface::{Failure, Outcome};
use kumochi_shell_core::presence::wanted::{Event as SurfaceEvent, PeekEvent};
use kumochi_shell_core::presenter::owner;
use kumochi_shell_core::voice::FailureReason;

use super::{
    Act, KeyEffect, KeysState, NativeEvent, Next, Offer, Owed, Pick, Post, Recovery, Reopen,
    Scenes, Shell, TypingEvent, Verdict, WatchPhase, answer_kind,
};
use crate::platform::EscapeSource;
use crate::platform::capture::{Op as CaptureOp, Reply};
use crate::platform::erase::Page;

impl Shell {
    /// Applies one native event at `now`, and says what to ask the UI thread next. A quit stops
    /// the placing, so a placement out ends and nothing more is asked, and retires the binding at
    /// once, behind whatever is already posted; the retire hides the dock and drops its proxy. Its
    /// wait ends once nothing is bound, out or owed. The event that ends the bind still out decides
    /// its outcome: `done` only as it binds, `late` once it is due, else the failure it answered or
    /// `gone` for its window's destruction; a bind the quit retires first decides none.
    #[expect(clippy::too_many_lines, reason = "one arm per native event")]
    pub(crate) fn native(&mut self, event: NativeEvent, now: Instant) -> Option<Post> {
        let out = self.dock.due();
        let decides = !matches!(
            event,
            NativeEvent::Quitting(_) | NativeEvent::QuitBegun(_) | NativeEvent::Anchored(_)
        );
        let mut answered = None;
        if (self.inert() || matches!(self.page, Page::Welcome(_)))
            && matches!(
                event,
                NativeEvent::OpenTyping
                    | NativeEvent::TrayClicked
                    | NativeEvent::PeekClicked
                    | NativeEvent::Pointer(PeekEvent::HoverEntered | PeekEvent::BarTapped)
                    | NativeEvent::Keys {
                        effect: KeyEffect::OpenInput
                            | KeyEffect::CheckedOpen(_)
                            | KeyEffect::Recognized(_)
                            | KeyEffect::CheckedHold(..)
                            | KeyEffect::HoldUnheard,
                        ..
                    }
            )
        {
            return None;
        }
        if matches!(
            event,
            NativeEvent::PlaceReady(_) | NativeEvent::Receipt(_) | NativeEvent::Due
        ) && self.quitting_or_restarting()
        {
            self.placing.stop();
        }
        let next = match event {
            NativeEvent::Chat(visit, input) => {
                self.chat_input(visit, input);
                None
            }
            NativeEvent::Tasks(visit, input) => {
                self.tasks_input(visit, input, now);
                None
            }
            NativeEvent::Compose(visit, input) => {
                self.compose(&visit, input, now);
                None
            }
            NativeEvent::ImagePicked(id, answer) => {
                self.image_picked(id, answer);
                None
            }
            NativeEvent::ImageSealed(id, sealed) => {
                self.image_sealed(id, sealed);
                None
            }
            NativeEvent::Erase(press) => {
                self.erase_pressed(press, now);
                None
            }
            NativeEvent::Connections(host, input) => {
                self.connections_input(host, input, now);
                None
            }
            NativeEvent::KeyClipboard(at, result) => {
                self.key_clipboard(at, result, now);
                None
            }
            NativeEvent::KeyWritten(result) => {
                self.key_written(&result, now);
                None
            }
            NativeEvent::MicrophoneObserved(ticket, observation) => {
                self.microphone_observed(ticket, observation);
                None
            }
            NativeEvent::MicrophonePrivacy(ticket, result) => {
                self.microphone_privacy_result(ticket, result);
                None
            }
            NativeEvent::Documents(shipped) => {
                self.about.shipped = shipped;
                None
            }
            NativeEvent::DocumentFailed => {
                self.about.failed = true;
                None
            }
            NativeEvent::Login(state, refused) => {
                self.login.state = state;
                self.login.busy = None;
                self.login.refused = refused;
                self.login.unread = state.is_none();
                None
            }
            NativeEvent::Monitors(gesture, monitors) => {
                self.hold.listed(gesture, monitors);
                None
            }
            NativeEvent::ProfileFolderFailed => {
                self.folder_failed = true;
                None
            }
            NativeEvent::Taskbar(attempt, result) => {
                self.taskbar_answered(attempt, result);
                None
            }
            NativeEvent::TaskbarRefreshed(attempt, refresh) => {
                self.taskbar_refreshed(attempt, refresh);
                None
            }
            NativeEvent::PreviewSubmitted(receipt) => {
                self.preview_submitted(receipt);
                None
            }
            NativeEvent::Shortcut(event) => {
                self.shortcut_heard(event);
                None
            }
            NativeEvent::Grant(report) => {
                self.grant_told(report);
                None
            }
            NativeEvent::GrantNotNow(id) => {
                self.grant_helper_dismissed(id);
                None
            }
            NativeEvent::VoiceOver(running) => {
                self.voice_over = running;
                None
            }
            NativeEvent::Welcome {
                window,
                generation,
                step,
                input,
            } => {
                self.welcome_pressed(window, generation, step, input);
                None
            }
            NativeEvent::DockPlaced(geometry) => {
                self.recovery_placed(geometry, now);
                self.pulls.placed(geometry, now);
                // On the way out nothing is asked: the quit retires the dock.
                if self.quitting_or_restarting() {
                    self.placing.stop();
                }
                // A dock the system dropped is asked back to its place: nobody chose to hide it.
                let back = geometry
                    .is_none_or(|g| g.preview.is_none())
                    .then(|| {
                        let shown = geometry.map_or(Shown::Uncertain, |g| Shown::At(g.position));
                        self.placing.refreshed(shown, &mut self.dock, now)
                    })
                    .flatten();
                let paintable = geometry.is_none_or(|g| {
                    g.panel
                        .is_none_or(|id| self.panel().is_some_and(|panel| panel.opening.id() == id))
                });
                if geometry.is_none() || (paintable && !self.quit && !self.dock.settled()) {
                    self.owed.push(Owed::Next(Next::DockPlaced(geometry)));
                    self.voice.placed(geometry.as_ref());
                }
                if let Some(peek) = &mut self.peek {
                    let event = peek.placed(geometry);
                    self.surface(event, now);
                }
                if let Some(g) = geometry {
                    self.drive(|driver| driver.docked(g));
                } else {
                    if let Some(opening) = self.waiting_panel() {
                        self.typed(TypingEvent::Refused(opening), now);
                    }
                    self.cancel_panel_placement();
                    self.drive(|driver| driver.anchored(None));
                }
                back
            }
            NativeEvent::Anchored(anchor) => {
                self.drive(|driver| driver.anchored(Some(anchor)));
                None
            }
            NativeEvent::QuitBegun(proved) => {
                let released = self.grants_quit();
                self.owed.extend(
                    released
                        .into_iter()
                        .map(|effect| Owed::Next(Next::Grant(effect))),
                );
                self.voice.quit();
                self.quit_pull(now);
                self.drive(|driver| driver.quit(proved));
                None
            }
            NativeEvent::Receipt(receipt) => {
                answered = Some(receipt.outcome);
                if matches!(
                    receipt.outcome,
                    Outcome::Failed(Failure::Refused | Failure::Gone)
                ) {
                    self.lose_offer();
                }
                let bound = self.dock.receipt(receipt, now);
                let next = bound.or_else(|| self.placing.receipt(receipt, &mut self.dock, now));
                self.offer_where_placed();
                next
            }
            NativeEvent::PlaceReady(request) => {
                let next = self.placing.resume(request, &mut self.dock, now);
                self.offer_where_placed();
                next
            }
            NativeEvent::Due => {
                let next =
                    (self.dock.overdue(now)).or_else(|| self.placing.overdue(&mut self.dock, now));
                self.offer_where_placed();
                next
            }
            NativeEvent::Destroyed(surface) => {
                self.capture.revoke();
                answered = Some(Outcome::Failed(Failure::Gone));
                let settled = self.dock.destroyed(surface);
                if settled {
                    self.placing.stop();
                    self.voice.placed(None);
                }
                self.ended |= settled && out.is_none();
                self.lose_offer();
                if settled {
                    self.lose_recovery();
                }
                None
            }
            NativeEvent::Quitting(told) => {
                self.quitting = Some(told);
                if self.recovery.held() {
                    self.recovery = Recovery::Ended;
                }
                self.voice.quit();
                self.offer = Offer::None;
                self.placing.stop();
                self.capture.revoke();
                // Its hide goes right behind the retire, both ahead of the quit's barrier.
                let hides = self.close_surfaces();
                self.owed
                    .extend(hides.into_iter().flatten().map(Owed::Next));
                self.dock.retire()
            }
            NativeEvent::Picked(pick) => self.picked(pick, now),
            NativeEvent::BarReleased {
                from,
                position,
                stamp,
            } => {
                let current = self.peek.is_some()
                    && self.panel().is_none()
                    && !self.dock.settled()
                    && self.placing.accepts_release(from);
                let place = current
                    .then(|| self.picked(Pick::Position(position), now))
                    .flatten();
                if place.is_none() {
                    self.owed.push(Owed::Next(Next::SettleBar(stamp)));
                }
                place
            }
            NativeEvent::Offered { id, shown } => {
                if self.offer == Offer::Asked(id) {
                    if shown {
                        self.offer = Offer::Shown(id);
                        self.owed.push(Owed::Act(Act::Waiting));
                    } else {
                        self.lose_offer();
                    }
                }
                None
            }
            NativeEvent::TrayLost(note) => {
                self.owed.push(Owed::Next(Next::Note(note)));
                self.lose_offer();
                None
            }
            NativeEvent::Noted(note) => {
                self.owed.push(Owed::Next(Next::Note(note)));
                None
            }
            NativeEvent::Pointer(event) => {
                self.surface(SurfaceEvent::Peek(event), now);
                None
            }
            NativeEvent::GrabKumo(press, origin, at) => press
                .upgrade()
                .and_then(|press| self.grab_kumo(*press, origin, at, now)),
            NativeEvent::Pull(stamp, input) => self.pulled(stamp, input, now),
            NativeEvent::KumoOffer(stamp, offer) => {
                self.pulls.offered(stamp, offer);
                None
            }
            NativeEvent::Perched(seat) => {
                self.pulls.perched(seat, now);
                None
            }
            NativeEvent::KumoApp(seat, app) => {
                self.pulls.named(seat, app);
                None
            }
            NativeEvent::PeekClicked => {
                self.surface(SurfaceEvent::PeekClicked, now);
                None
            }
            NativeEvent::Fullscreen(primary) => {
                self.surface(SurfaceEvent::Fullscreen(primary), now);
                None
            }
            NativeEvent::Front(process, at) => {
                if self.over.front(process) {
                    let chat = self.chat.clone();
                    self.drive(|driver| owner::app_switched(driver, &mut chat.runs_mut(), at, now));
                    self.clear_left_over(now);
                }
                None
            }
            NativeEvent::OpenTyping => {
                self.surface(SurfaceEvent::DoubleTap, now);
                None
            }
            NativeEvent::ReopenWindow => {
                if let Some(peek) = &mut self.peek
                    && peek.reopen == Reopen::Asked
                {
                    peek.reopen = Reopen::Owed;
                }
                None
            }
            NativeEvent::TrayClicked => {
                self.surface(SurfaceEvent::TrayClicked, now);
                None
            }
            NativeEvent::TrayMenu(at) => {
                self.ask_tray_menu(at);
                None
            }
            NativeEvent::Tray(reply) => self.tray_reply(reply, now),
            NativeEvent::Typing(event) => self.typed(event, now),
            NativeEvent::Window(event) => self.window_event(event, now),
            NativeEvent::Keys { stamp, effect } => {
                self.keyed(stamp, effect, now);
                None
            }
            NativeEvent::ArmDismissal { opening, serial } => {
                let offer = self.dismissal_connection(opening).and_then(|connection| {
                    self.drive(|driver| driver.drawings.offer_dismissal(connection))
                        .flatten()
                });
                self.owed
                    .push(Owed::Next(Next::DismissOffer(serial, offer)));
                None
            }
            NativeEvent::ConfirmDismissal {
                opening,
                serial,
                offer,
                choice,
            } => {
                let refused = self.dismissal_connection(opening).and_then(|connection| {
                    self.drive(|driver| {
                        let refused = driver.dismiss(&offer, choice, now).err()?;
                        let offer = driver.drawings.offer_dismissal(connection);
                        Some(offer.map(|offer| offer.after(refused)))
                    })
                    .flatten()
                });
                if let Some(offer) = refused {
                    self.owed.push(Owed::Next(Next::DismissAgain {
                        opening,
                        serial,
                        offer,
                    }));
                }
                None
            }
            NativeEvent::DismissEscape(serial) => {
                self.owed.push(Owed::Next(Next::DismissEscape(serial)));
                None
            }
            NativeEvent::PlainEscape(effect) => {
                self.plain_escaped(effect, now);
                None
            }
            NativeEvent::Hold { stamp, key } => {
                self.hold_key(stamp, key, now);
                None
            }
            NativeEvent::Mic(event) => {
                self.hold_mic(event, now);
                None
            }
            NativeEvent::Check(event) => {
                self.check_heard(event);
                None
            }
            NativeEvent::KeysLost(loss) => {
                self.screen_publish = true;
                self.keys.state = KeysState::Lost(loss);
                self.plain_escape.failed |= self.plain_escape.source == EscapeSource::Keys;
                let serial = self.prefs.shortcut.route().serial;
                self.prefs
                    .check_shortcut(serial, Listener::Unavailable, |_, _| false);
                self.keys.current = None;
                self.hold_cancel();
                self.capture.revoke();
                None
            }
            NativeEvent::Display(display) => {
                self.screen_publish = true;
                self.capture.revoke();
                // A display placed again changed the screen under any marks, whatever it reads now.
                if self.display.replace(display).is_some() {
                    self.stop_line();
                    #[expect(
                        clippy::redundant_closure_for_method_calls,
                        reason = "the method's path fixes the driver's lifetime before the borrow names it"
                    )]
                    self.drive(|driver| driver.marks_changed());
                }
                self.drive(|driver| {
                    driver.drawings.display_generation =
                        driver.drawings.display_generation.wrapping_add(1);
                    driver.marks_display();
                });
                None
            }
            NativeEvent::WatchStarted { lease, started } => {
                if let Some(watch) = &mut self.watch
                    && watch.lease == lease
                    && let WatchPhase::Starting(ticket) = &mut watch.phase
                {
                    let (ticket, input) = (ticket.take(), watch.input);
                    watch.phase = WatchPhase::Listening;
                    // Only sources gone for good take the screen from later holds.
                    self.watch_failed |= started == Err(Unstarted::Gone);
                    self.screen_publish |= self.watch_failed;
                    let ready = started
                        .map_err(|unstarted| match unstarted {
                            Unstarted::NotNow => FailureReason::ScreenWatchNotReady,
                            Unstarted::Gone => FailureReason::ScreenWatchNotStarted,
                        })
                        .and_then(|()| {
                            (self.watch.as_ref())
                                .map_or(Err(FailureReason::ScreenWatchNotStarted), |watch| {
                                    self.watch_current(watch, now)
                                })
                        });
                    if ready.is_err() {
                        self.capture.revoke();
                    }
                    if let Some(ticket) = ticket {
                        self.hold_watched(ticket, ready, now);
                    }
                    if let CaptureFor::Turn(turn) = input {
                        self.typed_watched(turn, lease, ready.is_ok(), now);
                    }
                }
                None
            }
            NativeEvent::ScreenWoke => {
                #[expect(
                    clippy::redundant_closure_for_method_calls,
                    reason = "the method's path fixes the driver's lifetime before the borrow names it"
                )]
                self.drive(|driver| driver.source_woke());
                None
            }
            NativeEvent::Drawable(drawable) => {
                // From the first accepted quit the dock draws nothing new; its watch can still be heard.
                let quit = self.quit || self.link.is_quitting() || self.quitting.is_some();
                if !quit && !self.dock.settled() && self.drawable != drawable {
                    self.drawable = drawable;
                    self.owed.push(Owed::Next(Next::Drawable(drawable)));
                }
                None
            }
            NativeEvent::Palette(theme) => {
                if let Scenes::Drawn(drawings) = &mut self.scenes {
                    drawings.palette(theme);
                }
                None
            }
            NativeEvent::Motion(motion) => {
                self.drive(|driver| driver.motion(motion));
                None
            }
            NativeEvent::Exclusion(mut answer) => {
                // Refusing a show or hiding a pop-out does not prove the native window is gone.
                if answer.reply == Reply::Read(None)
                    && match answer.ask.slot {
                        Slot::Text => self.panel().is_some_and(|panel| panel.shown),
                        Slot::Threads => self.expects_window_binding(),
                        Slot::Kumo => self.pulls.away(),
                        _ => false,
                    }
                {
                    answer.reply = Reply::Failed;
                }
                // His window's end frees its slot, but he still shows in one: another, uncovered.
                let uncovered = (answer.ask.slot, answer.ask.op)
                    == (Slot::Kumo, CaptureOp::Exclude)
                    && answer.reply == Reply::Gone
                    && self.pulls.away();
                self.capture.answered(answer, now);
                if uncovered {
                    self.capture.revoke();
                }
                None
            }
            NativeEvent::Tick => {
                self.ticked(now, None);
                None
            }
            NativeEvent::Woke(at) => {
                self.ticked(now, Some(at));
                None
            }
            NativeEvent::Prepared(done) => {
                self.drive(|driver| driver.prepared(*done));
                None
            }
            NativeEvent::NarrationRetried(waiting) => {
                self.drive(|driver| driver.narration_retried(&waiting));
                None
            }
        };
        if decides
            && let (Some(due), Some(asked)) = (out, self.asked)
            && self.dock.due().is_none()
        {
            let kind = match answered {
                Some(outcome) if now < due => answer_kind(outcome),
                _ => "late",
            };
            let ms = now.saturating_duration_since(asked).as_millis();
            self.decided = Some(Verdict {
                kind,
                ms: u64::try_from(ms).unwrap_or(u64::MAX),
            });
        }
        if self.dock.settled() {
            self.quitting = None;
        }
        self.reopen_window(now);
        let post = next.map(|request| self.post(request));
        self.publish_shortcut();
        self.screen_moved();
        self.settle_picture(now);
        self.excluding(now);
        self.hold_settle(now);
        self.tell_kumo(now);
        post
    }

    /// One tick at `now`, from the timer armed for `woke` if it is that timer: the hold's gates,
    /// the capture's deadlines, the drawing's, and a held recovery's bound.
    fn ticked(&mut self, now: Instant, woke: Option<Instant>) {
        self.hold.poke();
        self.capture.tick(now, woke);
        self.surface(SurfaceEvent::Tick, now);
        self.recovery_ticked(now, woke);
        self.welcome_ticked(now, woke);
    }
}

use std::time::Duration;

use kumochi_protocol::message::ControlToBrain;
use kumochi_shell_core::link::output::Denied;
use kumochi_shell_core::voice::Collection;
use kumochi_shell_core::voice::source::{Forward, SourceEvent, forward};

use super::inhibit::RECHECK;
use super::{Context, Ctx, FailureReason, FailureStage, Owner, Presence};
use crate::platform::microphone::{MicOwner, Mode, Reserved, StopReason};

impl Presence {
    #[expect(
        clippy::too_many_lines,
        reason = "one source keeps acceptance, forwarding and physical completion together"
    )]
    /// Starts the admitted hold's microphone on the start its waiter reserved and checked.
    pub(super) fn open_microphone(&mut self, reserved: Reserved, cx: &mut Context<'_, Self>) {
        let hold = self.voice.state.pending.as_ref().expect("admitted hold");
        let (token, session, stamp) = (hold.token().clone(), hold.session().clone(), hold.stamp());
        let level = hold.level().clone();
        #[cfg(test)]
        let source = if let Some(start) = self.voice.start.take() {
            start(reserved, session.alive())
        } else {
            assert!(
                !cx.has_global::<super::super::test_fixture::WithoutDesktop>(),
                "this test must inject its microphone source"
            );
            MicOwner::start_reserved(reserved, session.alive())
        };
        #[cfg(not(test))]
        let source = MicOwner::start_reserved(reserved, session.alive());
        let mut mic = match source {
            Ok(mic) => mic,
            Err(reason) => {
                #[cfg(any(test, feature = "gate-recorder"))]
                crate::platform::rearm_note("voice failed reason=microphone");
                self.voice_source(SourceEvent::Started(Err(reason)), cx);
                return;
            }
        };
        self.voice_source(SourceEvent::Started(Ok(())), cx);
        let (link, gates) = (self.link.clone(), self.voice.gates.clone());
        let (watch, alive) = (token.clone(), session.alive());
        let drain = session.shell_tuning().drain();
        let warning = cx.spawn({
            let (watch, alive) = (watch.clone(), session.alive());
            async move |this, cx| {
                let clock = cx.background_executor();
                let limit = watch.hold_deadline();
                let remaining = limit.saturating_duration_since(clock.now());
                clock
                    .timer(remaining.saturating_sub(Duration::from_secs(5)))
                    .await;
                let _applied = this.update(cx, |this, cx| {
                    let (watch, alive) = (&watch, &*alive);
                    this.voice_source(
                        SourceEvent::NearLimit {
                            watch,
                            alive,
                            stamp,
                        },
                        cx,
                    );
                });
            }
        });
        cx.spawn(async move |this, cx| {
            while !watch.retired() {
                cx.background_executor()
                    .timer(crate::platform::microphone::POLL)
                    .await;
                if !matches!(
                    watch.mode(&alive, cx.background_executor().now()),
                    Ok(Mode::Preparing | Mode::Collecting)
                ) {
                    cx.background_executor().timer(drain).await;
                    let _applied = this.update(cx, |this, cx| {
                        this.voice_source(SourceEvent::Unavailable(&watch), cx);
                    });
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let _warning = warning;
            let refused = if let Ok(running) = mic.running.recv().await {
                #[cfg(any(test, feature = "gate-recorder"))]
                let _noted = this.update(cx, |_, cx| {
                    crate::presence::diagnostics::record(cx, format_args!("microphone running"));
                });
                // The same receipt and worker through every recheck: collected, or drained.
                loop {
                    let collected = this.update(cx, |this, cx| {
                        let (gates, owner) = (this.voice.gates.clone(), this.link.clone());
                        let (output, gesture) = (owner.output(), token.gesture());
                        let accept = || gates.claimed(gesture, |claim| output.accept(claim, &mic, running));
                        let (mut voice, ctx) = owner!(this);
                        if let Some(notice) = voice.collecting(&ctx, stamp, gesture, accept)? {
                            #[cfg(test)]
                            if let Some(publish) = this.voice.publish.as_mut() {
                                publish();
                            }
                            this.voice_notice(notice, cx);
                        }
                        // Copies open only once Listening is up, under the same claim.
                        gates.claimed(gesture, |claim| output.collect(claim, &mic, running))
                    });
                    match Collection::after(collected.unwrap_or(Err(Denied::Stale))) {
                        Collection::Complete => break false,
                        Collection::Cancel => break true,
                        Collection::Retry => cx.background_executor().timer(RECHECK).await,
                    }
                }
            } else {
                false
            };
            if refused {
                tracing::debug!(stage = ?FailureStage::CaptureStart, reason = ?FailureReason::RunningRejected, "held speech input refused");
                mic.stop(StopReason::Cancel);
                let _applied = this.update(cx, |this, cx| {
                    this.voice_source(SourceEvent::Refused(token.gesture()), cx);
                });
            }
            let gesture = token.gesture();
            let route = Forward {
                link: link.clone(),
                session: session.clone(),
                alive: session.alive(),
                gate: link.microphone_gate(),
                gesture,
                choice: stamp.choice,
                level,
            };
            let forwarded = cx
                .background_executor()
                .spawn(forward(mic.pcm.clone(), route));
            let receipt = mic.receipt().await;
            // The physical proof reaches the gate first, even once the hold is gone.
            gates.received(&token);
            let count = if receipt.is_ok() {
                forwarded.await
            } else {
                drop(forwarded);
                0
            };
            if receipt.is_ok()
                && !link.is_quitting()
                && !link.send_control(&session, ControlToBrain::VoiceHoldStopped { gesture })
            {
                tracing::warn!(stage = ?FailureStage::CaptureReceipt, reason = ?FailureReason::StopSend, "held speech input failed");
                link.end(&session);
            }
            let receipt = receipt.map(|receipt| receipt.finalization);
            let _applied = this.update(cx, |this, cx| {
                let event = SourceEvent::Receipt {
                    gesture,
                    receipt,
                    count,
                };
                this.voice_source(event, cx);
            });
        })
        .detach();
    }

    fn voice_source(&mut self, event: SourceEvent<'_>, cx: &mut Context<'_, Self>) {
        let now = cx.background_executor().now();
        let (mut owner, mut ctx) = owner!(self);
        let steps = owner.source(&mut ctx, now, event);
        self.apply_voice(steps, cx);
    }
}

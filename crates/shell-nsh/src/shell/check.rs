//! Welcome's microphone check in the pump: shell-core's [`MicCheck`] on the link's gate, its
//! microphone until the running receipt is decided, and what the Voice rows show of it. Every way
//! off the step ends it (voice.md).

use kumochi_protocol::message::GestureId;
use kumochi_shell_core::link::Session;
use kumochi_shell_core::platform::microphone::{
    Finalization, MicError, MicOwner, Running, StopReceipt,
};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::voice::check::{MicCheck, OnRunning, Opened};
use kumochi_shell_core::voice::level::VoiceLevel;

use super::{Next, Owed, Shell};
use crate::platform::check_source::CheckAsk;

#[derive(Default)]
pub(super) struct CheckOwner {
    check: MicCheck,
    /// Its microphone, until the running receipt is decided.
    mic: Option<(GestureId, MicOwner)>,
    /// Whether it listened, so a start that timed out isn't taken for the 60-second end.
    listened: bool,
    view: CheckView,
    /// A test's microphone, started in place of the device's.
    #[cfg(test)]
    pub(super) start: Option<super::hold::Start>,
}

/// What the Voice step shows of the check.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CheckView {
    pub(crate) listening: bool,
    pub(crate) heard: bool,
    pub(crate) notice: Option<Text>,
}

/// What the root tells the pump of the check's microphone.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CheckEvent {
    Running(GestureId, Option<Running>),
    /// A chunk reached `HEARD`.
    Heard(GestureId),
    Receipt(GestureId, Result<StopReceipt, MicError>),
}

impl std::fmt::Debug for CheckOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckOwner")
            .field("check", &self.check)
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl CheckOwner {
    /// The check's gesture and level while it holds the gate.
    pub(super) fn heard(&self) -> Option<(GestureId, &VoiceLevel)> {
        Some((self.check.gesture()?, self.check.level()))
    }
}

impl Shell {
    /// Check microphone: opens the check on the gate, which a live hold or check refuses.
    pub(super) fn check_pressed(&mut self) {
        let Some(session) = self.session.clone().filter(Session::open) else {
            return;
        };
        if self.check.check.gesture().is_some() {
            return;
        }
        self.stop_sample();
        self.check.view = CheckView::default();
        let (reserved, alive) = match self
            .check
            .check
            .open(&self.link.microphone_gate(), &session)
        {
            Opened::Start(reserved, alive) => (reserved, alive),
            Opened::Refused(text) => {
                self.check.view.notice = Some(text);
                return;
            }
        };
        let reserved = reserved.on(self.saved_microphone());
        #[cfg(test)]
        let started = match self.check.start.take() {
            Some(start) => start(reserved, alive),
            None => MicOwner::start_reserved(reserved, alive),
        };
        #[cfg(not(test))]
        let started = MicOwner::start_reserved(reserved, alive);
        self.microphone_opened();
        self.check.view.notice = self
            .check
            .check
            .started(started.as_ref().map(|_| ()).map_err(|e| *e));
        if let (Ok(mic), Some(gesture)) = (started, self.check.check.gesture()) {
            let running = mic.running.clone();
            self.owed
                .push(Owed::Next(Next::Check(CheckAsk::Listen(gesture, running))));
            self.check.mic = Some((gesture, mic));
        }
    }

    /// Stop, the sample, and every way off the step: cancels the check, never releases it.
    pub(super) fn check_end(&mut self) {
        self.check.check.end(&self.link.microphone_gate());
        self.check.view = CheckView::default();
    }

    pub(super) fn check_heard(&mut self, event: CheckEvent) {
        match event {
            CheckEvent::Running(gesture, running) => {
                let Some((_, mic)) = self.check.mic.take_if(|(mine, _)| *mine == gesture) else {
                    return;
                };
                if running.is_none() {
                    self.microphone_opened();
                }
                if let (OnRunning::Accept, Some(running)) =
                    (self.check.check.running(gesture, running), running)
                {
                    self.check.view.listening = true;
                    self.erase_screen();
                    self.check.listened = mic.accept_running(running).is_ok();
                    if !self.check.listened {
                        self.check_end();
                    }
                }
                let level = self.check.check.level().clone();
                self.owed
                    .push(Owed::Next(Next::Check(CheckAsk::Join(gesture, mic, level))));
            }
            CheckEvent::Heard(gesture) => {
                if self.check.check.listening() && self.check.check.gesture() == Some(gesture) {
                    self.check.view.heard = true;
                }
            }
            CheckEvent::Receipt(gesture, receipt) => {
                if self.check.check.gesture() != Some(gesture) {
                    return;
                }
                let never_started = !std::mem::take(&mut self.check.listened)
                    && matches!(
                        receipt,
                        Ok(StopReceipt {
                            finalization: Finalization::Discarded(MicError::Deadline),
                            ..
                        })
                    );
                let notice = self.check.check.receipt(gesture, receipt);
                self.check.view = CheckView {
                    notice: notice.or(never_started.then_some(Text::HoldMicrophoneUnavailable)),
                    ..CheckView::default()
                };
            }
        }
    }

    pub(super) fn check_view(&self) -> CheckView {
        self.check.view
    }
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;

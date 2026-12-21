//! Kumo's marks on the screen, as the pump drives the presenter's watch. The presenter is the
//! watch's one owner; its sources here are asks for the UI thread, which owns the native ones.
//! How it fits: docs/development/shell-nsh.md, "Screen marks".

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use kumochi_protocol::message::{GestureId, LeaseGeneration, RunId, RunOrigin};
use kumochi_scene::record::ScreenDisplay;
use kumochi_shell_core::input::TalkHeld;
use kumochi_shell_core::platform::screen_watch::{Changed, Sources, Unstarted};
use kumochi_shell_core::presenter::owner;

use super::Driver;
use crate::platform::shell::WatchAsk;

/// The presenter's sources as the pump sees them: each start and stop is an ask for the UI
/// thread, under the lease of the release that started them.
#[derive(Clone, Default)]
pub(super) struct Relay(Rc<RefCell<Relayed>>);

#[derive(Default)]
struct Relayed {
    /// The release whose start answers under it.
    lease: Option<LeaseGeneration>,
    asks: Vec<WatchAsk>,
}

impl Relay {
    pub(super) fn take_asks(&self) -> Vec<WatchAsk> {
        std::mem::take(&mut self.0.borrow_mut().asks)
    }
}

impl Sources for Relay {
    /// Asks the UI thread to start; whether it did comes back as `WatchStarted`.
    fn start(&mut self, changed: Changed, held: TalkHeld) -> Result<(), Unstarted> {
        let mut relayed = self.0.borrow_mut();
        let Some(lease) = relayed.lease else {
            return Err(Unstarted::NotNow);
        };
        relayed.asks.push(WatchAsk::Start {
            lease,
            held,
            changed,
        });
        Ok(())
    }

    fn stop(&mut self) {
        self.0.borrow_mut().asks.push(WatchAsk::Stop);
    }
}

/// The hold or typed send whose release the watch was told of, until it drops or the next release
/// replaces it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Watched {
    origin: RunOrigin,
    /// Later run states carry no origin, so they match by the run the first one named.
    run: Option<RunId>,
}

impl Driver<'_> {
    /// The release of `origin`'s hold or typed send under `lease` is about to start its watch;
    /// `after` is the newest run named so far and `held` the talk keys still down at `now`. The
    /// presenter starts the sources through the relay.
    pub(crate) fn marks_released(
        &mut self,
        origin: Option<RunOrigin>,
        lease: LeaseGeneration,
        after: RunId,
        held: TalkHeld,
        now: Instant,
    ) {
        self.drawings.relay.0.borrow_mut().lease = Some(lease);
        let effects = self.drawings.presenter.screen_released(after, held, now);
        self.drawings.watched = origin.map(|origin| Watched { origin, run: None });
        owner::scene_effects(self, effects);
    }

    /// The next hold was recognized: marks that are up go, and expected ones will be skipped.
    pub(crate) fn marks_changed(&mut self) {
        let effects = self.drawings.presenter.screen_changed(Instant::now());
        owner::scene_effects(self, effects);
    }

    /// `gesture`'s release or its screenshot wasn't sent, or its hold ended with no run. Only the
    /// watched hold drops it, once.
    pub(crate) fn marks_dropped(&mut self, gesture: GestureId) {
        self.marks_dropped_for(RunOrigin::Hold { gesture });
    }

    /// [`Self::marks_dropped`] for `origin`'s hold or typed send.
    pub(crate) fn marks_dropped_for(&mut self, origin: RunOrigin) {
        let watched = &mut self.drawings.watched;
        if watched
            .take_if(|watched| watched.origin == origin)
            .is_some()
        {
            self.drawings.presenter.screen_dropped();
        }
    }

    /// A `RunState` of `run` was applied. The watched input's first names its run to the watch,
    /// and a state of that run that Esc or a delete fenced off drops the watch.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the run state's visibility, as applied"
    )]
    pub(crate) fn marks_run(&mut self, run: RunId, origin: Option<RunOrigin>, visible: bool) {
        let Some(watched) = &mut self.drawings.watched else {
            return;
        };
        let first = watched.run.is_none() && origin == Some(watched.origin);
        if !visible && (first || watched.run == Some(run)) {
            let origin = watched.origin;
            self.marks_dropped_for(origin);
        } else if first {
            watched.run = Some(run);
            self.drawings.presenter.screen_run(run, Instant::now());
        }
    }

    /// The host's display was placed again, or a hold is about to be released: the presenter places
    /// every screen scene on the primary display as it reads now.
    pub(crate) fn marks_display(&mut self) {
        let display = (self.drawings.primary)().map(|(rect, scale)| ScreenDisplay {
            origin: rect.origin,
            size: rect.size,
            dpi: dpi(scale),
        });
        let effects = self.drawings.presenter.set_display(display, Instant::now());
        owner::scene_effects(self, effects);
    }

    /// `run`'s terminal state and `RunEnd` are both in: its shown marks go 60 seconds from `now`,
    /// and the watchdog is armed for that limit.
    pub(crate) fn marks_ended(&mut self, run: RunId, now: Instant) {
        if self.drawings.presenter.run_ended(run, now) {
            owner::draw_changed_at(self, now);
        } else {
            let moving = self.drawings.presenter.animating(now);
            owner::watchdog(self, now, moving);
        }
    }

    /// Screen holds were switched off: marks that are up go, and none shows for a hold already
    /// released.
    pub(crate) fn marks_off(&mut self) {
        let effects = self.drawings.presenter.screen_off(Instant::now());
        owner::scene_effects(self, effects);
    }

    /// A source set the presenter's bit and woke the pump, which has it read.
    pub(crate) fn source_woke(&mut self) {
        let effects = self.drawings.presenter.source_woke(Instant::now());
        owner::scene_effects(self, effects);
    }
}

impl super::Drawings {
    /// Whether the marks of `shown`, the answer on screen, were skipped because the screen changed.
    pub(crate) fn marks_skipped(&self, shown: Option<RunId>) -> bool {
        self.presenter
            .marks_skipped()
            .is_some_and(|run| shown == Some(run))
    }
}

/// The effective DPI at `scale`, where 96 is 100%.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::as_conversions,
    reason = "a display's scale is positive and small, rounded to a whole DPI"
)]
fn dpi(scale: f32) -> u32 {
    (96.0 * scale).round() as u32
}

//! The pump holds Chat before the dock admits its glass, while the drawing takes the new stage.

use kumochi_shell_core::presence::stage::admission::{Permit, Site, Wait};

use super::{Instant, Next, Owed, Scenes, Shell, TypingAsk, TypingEvent};

#[derive(Debug)]
pub(super) struct PendingPanel {
    ask: TypingAsk,
    wait: Wait,
}

impl PendingPanel {
    fn offer(
        &mut self,
        now: Instant,
        site: Site,
        clear: Option<Site>,
    ) -> Option<(TypingAsk, Permit)> {
        self.wait
            .offer(now, site, clear)
            .map(|permit| (self.ask.clone(), permit))
    }
}

impl Shell {
    pub(super) fn waiting_panel(&self) -> Option<u64> {
        self.panel_placement
            .as_ref()
            .filter(|panel| panel.wait.held())
            .map(|panel| panel.wait.opening())
    }

    pub(super) fn place_panel_before_open(&mut self, ask: TypingAsk, at: usize, now: Instant) {
        let (opening, position) = match &ask {
            TypingAsk::Open { opening, position }
            | TypingAsk::Reopen { opening, position }
            | TypingAsk::Back {
                opening, position, ..
            }
            | TypingAsk::OpenShortcut {
                opening, position, ..
            }
            | TypingAsk::NewTask {
                opening, position, ..
            } => (*opening, *position),
            TypingAsk::Hide { .. } => unreachable!("only an opening asks for placement"),
        };
        self.cancel_panel_placement();
        let placed = match &self.scenes {
            Scenes::Drawn(drawings) => drawings
                .panel_site()
                .filter(|site| site.position == position)
                .map(|site| (site, drawings.clear_panel_site())),
            Scenes::Refused(_) => None,
        };
        let Some((site, clear)) = placed else {
            self.owed.insert(at, Owed::Next(Next::Typing(ask)));
            return;
        };
        let mut pending = PendingPanel {
            ask,
            wait: Wait::new(opening, now),
        };
        if let Some((ask, permit)) = pending.offer(now, site, clear) {
            self.owed
                .insert(at, Owed::Next(Next::TypingPlaced(ask, permit)));
        } else {
            self.drive(|driver| driver.reserve_panel(Some(opening)));
        }
        self.panel_placement = Some(pending);
    }

    pub(super) fn cancel_panel_placement(&mut self) {
        self.panel_placement = None;
        self.drive(|driver| driver.reserve_panel(None));
    }

    pub(super) fn forget_panel_placement(&mut self, opening: u64) {
        self.panel_placement
            .take_if(|panel| panel.wait.opening() == opening);
    }

    pub(super) fn panel_placement_rejected(&mut self, opening: u64, now: Instant) {
        if self
            .panel()
            .is_some_and(|panel| panel.opening.id() == opening)
            && let Some(panel) = self
                .panel_placement
                .as_mut()
                .filter(|panel| panel.wait.opening() == opening)
        {
            if !panel.wait.held() {
                panel.wait.rejected();
                self.drive(|driver| driver.reserve_panel(Some(opening)));
            }
        } else {
            self.typed(TypingEvent::Unstarted(opening), now);
        }
    }

    pub(super) fn follow_panel_placement(&mut self, now: Instant) -> Option<Instant> {
        let opening = self.panel_placement.as_ref()?.wait.opening();
        if self.quitting_or_restarting()
            || self
                .panel()
                .is_none_or(|panel| panel.opening.id() != opening)
        {
            self.cancel_panel_placement();
            return None;
        }
        let pending = self.panel_placement.as_mut()?;
        if !pending.wait.held() {
            return None;
        }
        if matches!(
            &pending.ask,
            TypingAsk::OpenShortcut { shortcut, .. }
            | TypingAsk::NewTask { shortcut: Some(shortcut), .. } if !shortcut.current()
        ) {
            self.typed(TypingEvent::Refused(opening), now);
            return None;
        }
        let Scenes::Drawn(drawings) = &self.scenes else {
            return None;
        };
        let site = drawings.panel_site()?;
        let Some((ask, permit)) = pending.offer(now, site, drawings.clear_panel_site()) else {
            return Some(pending.wait.due());
        };
        self.owed.push(Owed::Next(Next::TypingPlaced(ask, permit)));
        None
    }
}

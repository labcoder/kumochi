//! The pump holds Chat before the dock admits its glass, while the drawing takes the new stage.

use kumochi_shell_core::presence::stage::admission::Wait;

use super::{Instant, Next, Owed, Scenes, Shell, TypingAsk};

#[derive(Debug)]
pub(super) struct PendingPanel {
    ask: TypingAsk,
    wait: Wait,
}

impl Shell {
    pub(super) fn waiting_panel(&self) -> Option<u64> {
        self.panel_placement
            .as_ref()
            .map(|panel| panel.wait.opening())
    }

    pub(super) fn place_panel_before_open(&mut self, ask: TypingAsk, at: usize, now: Instant) {
        let (opening, position) = match &ask {
            TypingAsk::Open { opening, position }
            | TypingAsk::Back {
                opening, position, ..
            }
            | TypingAsk::OpenShortcut {
                opening, position, ..
            } => (*opening, *position),
            TypingAsk::Hide { .. } => unreachable!("only an opening asks for placement"),
        };
        self.cancel_panel_placement();
        let delayed = match &self.scenes {
            Scenes::Drawn(drawings) => drawings.panel_site().is_some_and(|site| {
                site.position == position && drawings.overlaps_panel(site.bounds())
            }),
            Scenes::Refused(_) => false,
        };
        if !delayed {
            self.owed.insert(at, Owed::Next(Next::Typing(ask)));
            return;
        }
        let Scenes::Drawn(drawings) = &self.scenes else {
            unreachable!("an overlapping drawing owns the stage");
        };
        let before = drawings.presenter().frames().borrow().placements();
        self.panel_placement = Some(PendingPanel {
            ask,
            wait: Wait::new(opening, now, before),
        });
        self.drive(|driver| driver.reserve_panel(Some(opening)));
    }

    pub(super) fn cancel_panel_placement(&mut self) {
        self.panel_placement = None;
        self.drive(|driver| driver.reserve_panel(None));
    }

    pub(super) fn follow_panel_placement(
        &mut self,
        now: Instant,
        presented: Option<u64>,
    ) -> Option<Instant> {
        let Scenes::Drawn(drawings) = &self.scenes else {
            return None;
        };
        let opening = drawings.reserved_panel()?;
        if self.quitting_or_restarting()
            || self
                .panel()
                .is_none_or(|panel| panel.opening.id() != opening)
        {
            self.cancel_panel_placement();
            return None;
        }
        let pending = self.panel_placement.as_ref()?;
        let site = drawings.panel_site()?;
        let current = drawings.presenter().frames().borrow().placements();
        let presented_clear = presented.filter(|_| drawings.panel_clear(site.bounds()));
        let Some(permit) = pending.wait.allow(now, site, current, presented_clear) else {
            return Some(pending.wait.due());
        };
        let pending = self.panel_placement.take().expect("the opening waited");
        self.owed
            .push(Owed::Next(Next::TypingPlaced(pending.ask, permit)));
        None
    }
}

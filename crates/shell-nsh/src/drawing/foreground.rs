//! A hook follows one uninterrupted stretch of shown overlays on one connection.

use kumochi_shell_core::app_switch::{AppSwitch, Hook};

use super::Drawings;
use crate::platform::shell::Next;

pub(super) struct Observation {
    epoch: u64,
    session: Option<u64>,
    rule: AppSwitch,
}

impl Default for Observation {
    fn default() -> Self {
        Self {
            epoch: 0,
            session: None,
            rule: AppSwitch::new(std::process::id()),
        }
    }
}

impl Drawings {
    pub(crate) fn follow_foreground(&mut self, session: Option<u64>) -> Option<Next> {
        let watch = &mut self.foreground;
        let replaced = watch.session.is_some() && watch.session != session;
        if replaced {
            watch.session = None;
            watch.rule = AppSwitch::new(std::process::id());
        }
        match session.and_then(|_| watch.rule.update(&self.presenter)) {
            Some(Hook::Start) => {
                watch.epoch += 1;
                watch.session = session;
                Some(Next::Foreground(Some(watch.epoch)))
            }
            Some(Hook::Stop) => {
                watch.session = None;
                Some(Next::Foreground(None))
            }
            None => replaced.then_some(Next::Foreground(None)),
        }
    }

    pub(crate) fn switched(
        &mut self,
        session: u64,
        epoch: u64,
        process: u32,
        previous: Option<u32>,
    ) -> bool {
        let watch = &mut self.foreground;
        if epoch != watch.epoch || watch.session != Some(session) {
            return false;
        }
        if let Some(previous) = previous {
            watch.rule.panel_took_front(previous);
        }
        watch.rule.front(process)
    }
}

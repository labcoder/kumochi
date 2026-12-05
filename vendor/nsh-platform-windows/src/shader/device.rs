// Modified for Kumochi: Windows shader recovery (docs/development/shell-nsh.md).
//! A surface may open one replacement. While either open is pending no view gets a renderer.

pub(crate) fn after_fallback<T>(
    proof: Option<T>,
    applied: &crossbeam_channel::Receiver<()>,
    timeout: std::time::Duration,
) -> Option<T> {
    proof.filter(|_| applied.recv_timeout(timeout).is_ok())
}

#[derive(Default)]
pub(crate) enum Device<T> {
    #[default]
    Cold,
    Opening,
    Recovering,
    Ready(T),
    Unavailable,
}

impl<T> Device<T> {
    pub(crate) fn refuse_initial(&mut self, allowed: bool) -> bool {
        if !allowed && matches!(self, Self::Cold) {
            *self = Self::Unavailable;
            return true;
        }
        false
    }

    pub(crate) fn begin(&mut self) -> bool {
        if !matches!(self, Self::Cold) {
            return false;
        }
        *self = Self::Opening;
        true
    }

    pub(crate) fn opened(&mut self, renderer: Option<T>, admissible: impl FnOnce(&T) -> bool) {
        if matches!(self, Self::Opening | Self::Recovering) {
            *self = renderer
                .filter(admissible)
                .map_or(Self::Unavailable, Self::Ready);
        }
    }

    pub(crate) fn renderer(&self) -> Option<&T> {
        match self {
            Self::Ready(renderer) => Some(renderer),
            _ => None,
        }
    }

    pub(crate) fn shaders_available(&self, platform: bool) -> bool {
        platform && !matches!(self, Self::Recovering | Self::Unavailable)
    }

    pub(crate) fn lost(&mut self, replace: impl FnOnce(T) -> bool) {
        if let Self::Ready(old) = std::mem::replace(self, Self::Unavailable)
            && replace(old)
        {
            *self = Self::Recovering;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_surface_starts_plain_after_admission_closes_but_a_live_device_stays_live() {
        let mut cold = Device::<u8>::default();
        assert!(cold.refuse_initial(false));
        assert!(!cold.shaders_available(true));
        assert!(!cold.begin());
        let mut live = Device::Ready(3);
        assert!(!live.refuse_initial(false));
        assert_eq!(live.renderer(), Some(&3));
    }

    #[test]
    fn a_fast_proof_is_not_permission_to_skip_the_applied_fallback() {
        let (done, applied) = crossbeam_channel::bounded(1);
        let now = std::time::Duration::ZERO;
        assert_eq!(after_fallback(Some(1), &applied, now), None);
        done.send(()).unwrap();
        assert_eq!(after_fallback(Some(2), &applied, now), Some(2));
        drop(done);
        assert_eq!(after_fallback(Some(3), &applied, now), None);
    }

    #[test]
    fn an_admitted_open_detaches_the_old_generation_and_refusal_is_terminal() {
        let mut owner = Device::default();
        assert!(owner.begin());
        assert!(
            owner.shaders_available(true),
            "initial open keeps the host's preference"
        );
        assert!(!owner.begin());
        owner.opened(Some(1), |_| true);
        assert_eq!(owner.renderer(), Some(&1));
        owner.lost(|old| old == 1);
        assert!(!owner.shaders_available(true));
        assert_eq!(owner.renderer(), None);
        assert!(!owner.begin());
        owner.opened(Some(2), |_| true);
        assert_eq!(owner.renderer(), Some(&2));
        assert!(owner.shaders_available(true));
        assert!(
            !owner.shaders_available(false),
            "proof cannot enable an unsupported platform"
        );
        owner.lost(|_| false);
        assert!(matches!(owner, Device::Unavailable));
        owner.opened(Some(3), |_| true);
        assert_eq!(owner.renderer(), None);
        assert!(!owner.begin());
    }

    #[test]
    fn refusal_consumes_the_replacement_even_if_a_late_success_arrives() {
        let mut owner = Device::default();
        assert!(owner.begin());
        owner.opened(Some(1), |_| true);
        owner.lost(|_| true);
        owner.opened(None, |_| true);
        owner.opened(Some(2), |_| true);
        assert!(matches!(owner, Device::Unavailable));
        assert!(!owner.begin());
    }

    #[test]
    fn loss_after_worker_proof_but_before_receipt_is_terminal() {
        let mut owner = Device::Recovering;
        let lost = std::cell::Cell::new(false);
        let proved = Some(&lost);
        lost.set(true);
        owner.opened(proved, |generation| !generation.get());
        assert!(matches!(owner, Device::Unavailable));
        owner.opened(Some(&lost), |_| true);
        assert!(!owner.shaders_available(true));
    }
}

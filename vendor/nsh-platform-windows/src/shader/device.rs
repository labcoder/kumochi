// Modified for Kumochi: Windows shader recovery (docs/development/shell-nsh.md).
//! A removed DX12 device's replacement reaches the views only after the plain fallback applied.

pub(crate) fn after_fallback<T>(
    proof: Option<T>,
    applied: &crossbeam_channel::Receiver<()>,
    timeout: std::time::Duration,
) -> Option<T> {
    proof.filter(|_| applied.recv_timeout(timeout).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

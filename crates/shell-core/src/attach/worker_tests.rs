#![cfg(not(windows))]

use std::path::Path;
use std::time::{Duration, Instant};

use super::{Fit, WorkerError, seal_in_worker};

#[test]
fn sealing_fails_closed_without_a_contained_worker() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let sealed = seal_in_worker(Path::new("kumochid"), Fit::Default, b"\x89PNG", deadline);
    assert_eq!(sealed.map(drop), Err(WorkerError::Unavailable));
}

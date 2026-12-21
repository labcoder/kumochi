use std::io;
use std::time::{Duration, Instant};

use super::{SETTLE, settle};

/// `ERROR_INSUFFICIENT_BUFFER`, the sixth code CI saw from a half-made profile.
const SIXTH: i32 = 0x8007_007A_u32.cast_signed();

fn failing(step: &'static str) -> (&'static str, io::Error) {
    (step, io::Error::from_raw_os_error(SIXTH))
}

#[test]
fn a_create_failure_is_tried_again_until_the_bound_and_then_returned() {
    let mut tries = 0_u32;
    let mut retried = Vec::new();
    let started = Instant::now();
    let error = settle(
        || -> Result<(), _> {
            tries += 1;
            Err(failing("create"))
        },
        &mut |step, code| retried.push((step.to_owned(), code)),
    )
    .expect_err("never settles");
    let took = started.elapsed();
    assert_eq!(error.raw_os_error(), Some(SIXTH));
    assert!(took >= SETTLE, "gave up after {took:?}");
    assert!(took < SETTLE + Duration::from_secs(1), "overran: {took:?}");
    assert_eq!(retried.len() + 1, usize::try_from(tries).expect("small"));
    assert!(
        retried
            .iter()
            .all(|(step, code)| step == "create" && *code == SIXTH)
    );
}

#[test]
fn a_folder_failure_is_tried_again_until_it_opens() {
    let mut tries = 0_u32;
    let mut retried = Vec::new();
    let opened = settle(
        || {
            tries += 1;
            if tries < 3 {
                Err(failing("folder"))
            } else {
                Ok(tries)
            }
        },
        &mut |step, _| retried.push(step.to_owned()),
    );
    assert_eq!(opened.expect("opened"), 3);
    assert_eq!(retried, ["folder", "folder"]);
}

#[test]
fn a_failure_at_another_step_returns_at_once() {
    for step in ["derive", "copy"] {
        let mut tries = 0_u32;
        let error = settle(
            || -> Result<(), _> {
                tries += 1;
                Err(failing(step))
            },
            &mut |_, _| panic!("{step} is never tried again"),
        )
        .expect_err("refused");
        assert_eq!((tries, error.raw_os_error()), (1, Some(SIXTH)));
    }
}

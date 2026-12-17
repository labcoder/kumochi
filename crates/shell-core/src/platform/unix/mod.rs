#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "Darwin exact-child observation and group signals"
)]
pub(super) mod brain_group;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Mac capture fills the ring from its own pull request"
    )
)]
#[expect(
    unsafe_code,
    reason = "the ring's slots are shared with the audio IO thread"
)]
pub(super) mod ring;

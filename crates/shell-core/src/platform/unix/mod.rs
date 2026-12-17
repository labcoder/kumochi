#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "Darwin exact-child observation and group signals"
)]
pub(super) mod brain_group;
#[cfg_attr(
    all(not(target_os = "macos"), not(test)),
    expect(dead_code, reason = "only the Mac's capture fills the ring for now")
)]
#[expect(
    unsafe_code,
    reason = "the ring's slots are shared with the audio IO thread"
)]
pub(super) mod ring;

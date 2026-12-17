#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "Darwin exact-child observation and group signals"
)]
pub(super) mod brain_group;
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "Darwin process calls are isolated to this platform adapter"
)]
pub(super) mod child;
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the Mac's pair path hardens the shell")
)]
#[expect(
    unsafe_code,
    reason = "the resource-limit calls are isolated to this platform adapter"
)]
pub(super) mod core_dumps;
#[cfg(target_os = "macos")]
pub(super) mod instance;
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "the pair's descriptors and Darwin socket options are raw"
)]
pub(super) mod leg;
#[cfg(all(target_os = "macos", test))]
mod link_tests;
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the Mac starts a brain on a pair")
)]
#[expect(
    unsafe_code,
    reason = "the pair's descriptors and socket options are raw"
)]
pub(super) mod pair;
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
#[cfg(all(any(test, feature = "test-support"), target_os = "macos"))]
pub(super) mod wipes;

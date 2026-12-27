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
#[cfg(target_os = "macos")]
pub(crate) mod contained;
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
pub(super) mod leg;
#[cfg_attr(
    not(target_os = "macos"),
    expect(dead_code, reason = "only the Mac starts a brain on a pair")
)]
#[expect(
    unsafe_code,
    reason = "the pair's descriptors and socket options are raw"
)]
pub(super) mod pair;
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "the ring's slots are shared with the audio IO thread"
)]
pub(super) mod ring;
#[cfg(all(test, not(target_os = "macos")))]
#[expect(unsafe_code, reason = "tests share the audio ring's raw slots")]
mod ring;

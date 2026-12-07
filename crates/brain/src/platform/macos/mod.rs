#[expect(
    unsafe_code,
    reason = "loads ScreenCaptureKit, reads the OS version and calls the capture APIs"
)]
pub(super) mod capture;
pub(super) mod clock;
#[expect(
    unsafe_code,
    reason = "the Keychain store calls Security and LocalAuthentication"
)]
pub(super) mod credential;
pub(super) mod entry;
#[expect(unsafe_code, reason = "the instance item's writes call Security")]
pub(super) mod instance;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the macOS speech worker loop arms it before serving (OSC-1159)"
    )
)]
#[expect(unsafe_code, reason = "a worker whose brain is gone ends with _exit")]
pub(super) mod leaf;
#[expect(unsafe_code, reason = "reads the inherited sockets' options")]
pub(super) mod pair;
#[expect(
    unsafe_code,
    reason = "the parent watch owns Darwin process and kqueue calls"
)]
pub(super) mod parent;
pub(super) mod settings;
pub(super) mod stream;

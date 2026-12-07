//! The fixed words a held speech input's log lines use: never content.

/// Where a held speech input failed or was refused, for its log line.
#[derive(Debug)]
pub enum FailureStage {
    Input,
    Inhibit,
    Admission,
    CaptureStart,
    CaptureReceipt,
    Release,
    Run,
    Brain,
    Notice,
}

/// Why it did, where the stage alone doesn't say.
#[derive(Debug)]
pub enum FailureReason {
    GestureUnavailable,
    DismissPanels,
    CancelDrain,
    RecognitionSend,
    FenceSend,
    PacketCountMismatch,
    RunBeforeStop,
    NoSession,
    NoInhibit,
    RunningRejected,
    WarmSend,
    StopSend,
    ReleaseSend,
    StaleReceipt,
    CaptureClockUnavailable,
    ScreenReleaseSend,
}

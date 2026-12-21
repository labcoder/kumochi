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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    /// A screen release's control message couldn't be written.
    ScreenReleaseSend,
    /// The runs owner holds no due screen release for the hold: its notice isn't `On`, or the
    /// offer it was due under was lost.
    ScreenReleaseNotDue,
    /// The keys read the release discontinuous, or the link tracks another hold's input.
    ScreenInputMoved,
    /// The hold isn't pending any more, or ended.
    ScreenHoldEnded,
    /// The target, its model choice or the connection moved since the hold was stamped.
    ScreenTargetMoved,
    /// The capture lease stopped protecting capture.
    ScreenLeaseLapsed,
    /// The offer the hold was seen under isn't the one published now.
    ScreenOfferChanged,
    /// The host's screen watch can't start for the rest of the run: its sources are gone.
    ScreenWatchNotStarted,
    /// The host's screen watch couldn't start this time; the next release tries again.
    ScreenWatchNotReady,
    /// The screen watch saw the screen change.
    ScreenWatchChanged,
    /// The keys can't be heard any more.
    ScreenKeysLost,
    /// The display was placed again.
    ScreenDisplayChanged,
    /// The connection closed.
    ScreenSessionClosed,
    /// The app is quitting.
    ScreenQuit,
}

//! The shell's compiled Fluent catalogs. English is the fallback and the only one shipped.

use fluent_bundle::{FluentArgs, FluentBundle, FluentResource};
use kumochi_protocol::message::{
    ConnectionKind, DockPosition, ErrorArg, ErrorKey, HeldScreen, HelpError, MAX_HELP_CHARS,
    ScreenClass, ScreenHolds, ShortcutChord, UserError,
};

const ENGLISH: &str = include_str!("../../../locales/en/shell.ftl");
mod catalog;
pub use catalog::Catalog;
mod claude;
#[cfg(test)]
mod comparison;
mod issues;
pub use issues::IssueRowText;
mod work;

/// Declares [`Text`] from one table. Each line names a string and its ID in
/// `locales/en/shell.ftl`. The enum, the ID lookup and the test's list of every string all come
/// from it, so a new string is one line here and one message in the catalog.
macro_rules! texts {
    ($($key:ident => $id:literal),* $(,)?) => {
        /// Every string the shell shows. A unit test checks each one is in the catalog.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Text {
            $($key),*
        }

        impl Text {
            #[cfg(test)]
            const ALL: [Self; [$(Self::$key),*].len()] = [$(Self::$key),*];

            const fn id(self) -> &'static str {
                match self {
                    $(Self::$key => $id),*
                }
            }
        }
    };
}

texts! {
    // Shell
    Connecting => "status-connecting",
    Connected => "status-connected",
    Reconnecting => "status-reconnecting",
    Failed => "status-failed",
    OutputUnavailable => "status-output-unavailable",
    StoreFull => "status-store-full",
    Busy => "status-busy",
    CredentialStoreWindows => "credential-store-windows",
    CredentialStoreMacos => "credential-store-macos",
    CredentialStoreOther => "credential-store-other",
    TrayMenuWindows => "tray-menu-windows",
    TrayMenuMacos => "tray-menu-macos",
    TrayMenuOther => "tray-menu-other",
    Retry => "action-retry",
    Stop => "action-stop",
    Clear => "action-clear",
    Quit => "action-quit",
    QuitApp => "action-quit-app",
    QuitQuestion => "quit-question",
    QuitWorking => "quit-working",
    QuitSuppress => "quit-suppress",
    QuitCancel => "quit-cancel",
    QuitSaveFailed => "quit-save-failed",
    UpdateQuestion => "update-question",
    UpdateWorking => "update-working",
    UpdateUnsent => "update-unsent",
    UpdateLater => "update-later",
    UpdateRestart => "update-restart",
    OpenApp => "action-open-app",
    Chat => "action-chat",

    // Dock
    DockPosition => "dock-position",
    DockTooltip => "dock-tooltip",
    TopLeft => "position-top-left",
    TopCenter => "position-top-center",
    TopRight => "position-top-right",
    MiddleLeft => "position-middle-left",
    Center => "position-center",
    MiddleRight => "position-middle-right",
    BottomLeft => "position-bottom-left",
    BottomCenter => "position-bottom-center",
    BottomRight => "position-bottom-right",
    DockError => "dock-error",
    DockBrainError => "dock-brain-error",
    KumoReady => "kumo-ready",
    KumoListening => "kumo-listening",
    KumoSpeaking => "kumo-speaking",
    KumoThinking => "kumo-thinking",
    KumoWorking => "kumo-working",
    KumoDone => "kumo-done",
    KumoNeedsYou => "kumo-needs-you",
    KumoFailed => "kumo-failed",
    KumoNoSpeech => "kumo-no-speech",
    KumoOffline => "kumo-offline",
    KumoQuiet => "kumo-quiet",
    PeekVoiceOff => "peek-voice-off",
    PeekVoiceConfigured => "peek-voice-configured",
    PeekVoiceNotInstalled => "peek-voice-not-installed",
    PeekVoiceUnavailable => "peek-voice-unavailable",
    PeekHint => "peek-hint",
    PeekHintHold => "peek-hint-hold",
    PeekHintWrite => "peek-hint-write",
    KeycapCtrl => "keycap-ctrl",
    KeycapRightCtrl => "keycap-right-ctrl",
    KeycapAlt => "keycap-alt",
    KeycapShift => "keycap-shift",
    KeycapRightShift => "keycap-right-shift",
    KeycapWin => "keycap-win",
    KeycapRightWin => "keycap-right-win",
    KeycapControl => "keycap-control",
    KeycapRightControl => "keycap-right-control",
    KeycapOption => "keycap-option",
    KeycapCommand => "keycap-command",
    KeycapRightCommand => "keycap-right-command",
    KeycapJoin => "keycap-join",
    PeekShortcutFailed => "peek-shortcut-failed",
    PeekShortcutNotGranted => "peek-shortcut-not-granted",
    PeekCheckShortcut => "peek-check-shortcut",
    PeekCheckConnections => "peek-check-connections",
    PeekKeyboardOpen => "peek-keyboard-open",
    PeekMenuOpen => "peek-menu-open",
    PeekKeyboardRetry => "peek-keyboard-retry",
    PeekKeyboardEscape => "peek-keyboard-escape",
    PeekSpeakingEscape => "peek-speaking-escape",
    PeekStoreFull => "peek-store-full",
    PeekBusy => "peek-busy",
    PeekFailedFolder => "peek-failed-folder",
    PeekFailedFolderRights => "peek-failed-folder-rights",
    PeekFailedFolderLink => "peek-failed-folder-link",
    PeekFailedStoreRetired => "peek-failed-store-retired",
    PeekFailedEraseOwed => "peek-failed-erase-owed",
    PeekReplyFailed => "peek-reply-failed",
    PeekReplyEmpty => "peek-reply-empty",
    PeekReplyMore => "peek-reply-more",
    PeekChatGptSignedOut => "peek-chatgpt-signed-out",
    PeekChatGptLimit => "peek-chatgpt-limit",
    PeekAnthropicKeyRejected => "peek-anthropic-key-rejected",
    PeekAnthropicCredit => "error-anthropic-credit",
    PeekAnthropicRetention => "peek-anthropic-retention",
    PeekClaudeSignedOut => "peek-claude-signed-out",
    PeekModelUnavailable => "peek-model-unavailable",
    PeekConnectionNeeded => "peek-connection-needed",
    PeekTaskRunning => "peek-task-running",
    PeekHoldStops => "peek-hold-stops",
    PeekHoldStopsUnnamed => "peek-hold-stops-unnamed",
    PeekExampleTask => "peek-example-task",
    PeekExampleModel => "peek-example-model",
    PerchOn => "carry-perch-on",
    PerchUntitled => "carry-perch-untitled",

    // Turns
    RecoverySignIn => "recovery-sign-in",
    DismissNotice => "dismiss-notice",
    ChatLiveCut => "chat-live-cut",
    ChatEmpty => "chat-empty",
    ChatFixtureEngine => "chat-fixture-engine",
    ChatGreetingHowto => "chat-greeting-howto",
    ChatGreetingTyping => "chat-greeting-typing",
    ChatLoading => "chat-loading",
    ChatHistoryFailed => "chat-history-failed",
    ChatLoadingOlder => "chat-loading-older",
    ChatLoadingNewer => "chat-loading-newer",
    ChatPageFailed => "chat-page-failed",
    ChatOlderFailed => "chat-older-failed",
    ChatNewerFailed => "chat-newer-failed",
    ChatTryAgain => "chat-try-again",
    ChatTryAgainWithoutImage => "chat-try-again-without-image",
    ChatAskAgain => "chat-ask-again",
    ChatAskAgainWithoutImage => "chat-ask-again-without-image",
    ChatSending => "chat-sending",
    ChatAskedAgainBelow => "chat-asked-again-below",
    ChatRepeatBusy => "chat-repeat-busy",
    ChatRepeatSuperseded => "chat-repeat-superseded",
    ChatRepeatRefused => "chat-repeat-refused",
    ChatRepeatModelUnavailable => "chat-repeat-model-unavailable",
    ChatUnavailable => "chat-unavailable",
    ChatLatest => "chat-latest",
    ChatAnsweringLatest => "chat-answering-latest",
    ChatConversation => "chat-conversation",
    ChatAiNotice => "chat-ai-notice",
    ChatToday => "chat-today",
    ChatYesterday => "chat-yesterday",
    ChatNotSent => "chat-not-sent",
    ChatNotDelivered => "chat-not-delivered",
    ChatUnknownDelivery => "chat-unknown-delivery",
    ChatBrokeOff => "chat-broke-off",
    ChatStopped => "chat-stopped",
    ChatIssue => "chat-issue",
    ChatScreen => "chat-screen",
    WorkSteps => "work-steps",
    WorkStepsUnfinished => "work-steps-unfinished",
    WorkCalls => "work-calls",
    WorkErrors => "work-errors",
    WorkStopped => "work-stopped",
    WorkNotes => "work-notes",
    WorkSeparator => "work-separator",
    WorkDraw => "work-draw",
    WorkDraftIssue => "work-draft-issue",
    WorkSearchHistory => "work-search-history",
    WorkReadHistory => "work-read-history",
    WorkListTasks => "work-list-tasks",
    WorkOther => "work-other",
    WorkCall => "work-call",
    WorkRunning => "work-running",
    WorkDone => "work-done",
    WorkError => "work-error",
    WorkCallStopped => "work-call-stopped",
    ChatCopy => "chat-copy",
    ChatCopyCode => "chat-copy-code",
    ChatDiagram => "chat-diagram",
    ChatShowCode => "chat-show-code",
    ChatShowPicture => "chat-show-picture",
    ChatExpand => "chat-expand",
    ChatCollapse => "chat-collapse",
    ChatVideoPlay => "chat-video-play",
    ChatVideoPause => "chat-video-pause",
    ChatVideoPosition => "chat-video-position",
    ChatVideoMissing => "chat-video-missing",
    ChatVideoNotAFile => "chat-video-not-a-file",
    ChatVideoCantPlay => "chat-video-cant-play",
    ChatCopied => "chat-copied",
    ChatCopyFailed => "chat-copy-failed",
    ChatCopiedMark => "chat-copied-mark",
    ChatCopyMine => "chat-copy-mine",
    ChatCopyAssistant => "chat-copy-assistant",
    ChatCauseChatGptSignedOut => "chat-cause-chatgpt-signed-out",
    ChatCauseChatGptUnreachable => "chat-cause-chatgpt-unreachable",
    ChatCauseAnthropicUnreachable => "chat-cause-anthropic-unreachable",
    PeekChatGptPlanOffline => "error-chatgpt-plan-offline",
    PeekChatGptUnsupported => "error-chatgpt-unsupported",
    PeekChatGptInvalid => "error-chatgpt-invalid",
    PeekAnthropicSpendLimit => "error-anthropic-spend-limit",
    PeekAnthropicBilling => "error-anthropic-billing",
    PeekAnthropicPermission => "error-anthropic-permission",
    PeekAnthropicTooLarge => "error-anthropic-too-large",
    PeekAnthropicInvalid => "error-anthropic-invalid",
    PeekAnthropicBusy => "error-anthropic-busy",
    PeekClaudeCodeBilling => "error-claude-billing",
    PeekClaudeCodeAuth => "error-claude-auth",
    PeekClaudeCodeAccess => "error-claude-access",
    PeekClaudeCodeRateLimited => "error-claude-rate-limited",
    PeekClaudeCodeInvalid => "error-claude-invalid",
    PeekClaudeCodeOverloaded => "error-claude-overloaded",
    PeekPlanUnavailable => "error-plan-unavailable",
    PeekAccountMisconfigured => "error-account-misconfigured",
    PeekAnthropicRateLimited => "error-anthropic-rate-limited",
    ChatCauseAnthropicRetention => "error-anthropic-retention",
    ChatCauseClaudeSignedOut => "chat-cause-claude-signed-out",
    ChatCauseLiveBudgetSpent => "chat-cause-live-budget-spent",
    ChatOpenConnections => "chat-open-connections",
    ChatNoModelTitle => "chat-no-model-title",
    ChatNoModelBody => "chat-no-model-body",
    ChatPlanUsedUpTitle => "chat-plan-used-up-title",
    ChatPlanUsedUpBody => "chat-plan-used-up-body",
    ChatPickAnotherModel => "chat-pick-another-model",
    ChatOpenLink => "chat-open-link",
    ChatCopyLink => "chat-copy-link",
    ChatLoadPreview => "chat-load-preview",
    ChatLoadingPreview => "chat-loading-preview",
    ChatPreviewUnavailable => "chat-preview-unavailable",
    ChatLinkRefused => "chat-link-refused",
    ChatOpenFailed => "chat-open-failed",
    ChatPicture => "chat-picture",
    TurnBusy => "turn-busy",
    TurnNotSent => "turn-not-sent",
    TurnNotSentPictured => "turn-not-sent-pictured",
    TurnUnsentKept => "turn-unsent-kept",
    TurnDeliveryUnknown => "turn-delivery-unknown",
    TurnUnsentRestore => "turn-unsent-restore",
    TurnUnsentHeld => "turn-unsent-held",
    TurnAlreadySent => "turn-already-sent",
    TurnWrittenForLocal => "turn-written-for-local",
    ChatTryAgainWrittenForLocal => "chat-try-again-written-for-local",
    ChatAskAgainWrittenForLocal => "chat-ask-again-written-for-local",
    ChatTryAgainFellBack => "chat-try-again-fell-back",
    ChatAskAgainFellBack => "chat-ask-again-fell-back",
    AnotherTaskWorking => "another-task-working",
    TurnOffline => "turn-offline",
    TurnTooLong => "turn-too-long",
    TypedScreenFailed => "typed-screen-failed",
    TypedScreenWorking => "typed-screen-working",
    TypedScreenModel => "typed-screen-model",
    TypedScreenSetting => "typed-screen-setting",
    TypedScreenNotReady => "typed-screen-not-ready",
    TypedScreenWindow => "typed-screen-window",
    TypedScreenImage => "typed-screen-image",
    TypedScreenImages => "typed-screen-images",
    TypedScreenRecording => "typed-screen-recording",
    TypedScreenKeys => "typed-screen-keys",
    TypedScreenReopen => "typed-screen-reopen",
    TypedScreenOther => "typed-screen-other",
    TypedScreenRemoved => "typed-screen-removed",
    TypedScreenInclude => "typed-screen-include",
    TypedScreenIncludeRefused => "typed-screen-include-refused",
    TypedScreenChip => "typed-screen-chip",
    TypedScreenRemove => "typed-screen-remove",
    TypedScreenReady => "typed-screen-ready",
    TypedScreenReadyUnsure => "typed-screen-ready-unsure",
    AttachNotReady => "attach-not-ready",
    AttachPicking => "attach-picking",
    AttachChoose => "attach-choose",
    AttachOther => "attach-other",
    AttachInTask => "attach-in-task",
    AttachWorking => "attach-working",
    AttachTooLarge => "attach-too-large",
    AttachNotAnImage => "attach-not-an-image",
    AttachTooManyPixels => "attach-too-many-pixels",
    AttachDamaged => "attach-damaged",
    AttachMissing => "attach-missing",
    AttachNotHere => "attach-not-here",
    AttachInUse => "attach-in-use",
    AttachDenied => "attach-denied",
    AttachBusy => "attach-busy",
    AttachFailed => "attach-failed",
    AttachRemovedChanged => "attach-removed-changed",
    AttachRemovedReconnected => "attach-removed-reconnected",
    AttachRemovedCameBack => "attach-removed-came-back",
    AttachSeveralRemovedChanged => "attach-several-removed-changed",
    AttachSeveralRemovedReconnected => "attach-several-removed-reconnected",
    AttachSeveralRemovedCameBack => "attach-several-removed-came-back",
    AttachFileWhy => "attach-file-why",
    AttachOthersKept => "attach-others-kept",
    AttachOpen => "attach-open",
    AttachAnother => "attach-another",
    AttachOffOffline => "attach-off-offline",
    AttachOffModelUnknown => "attach-off-model-unknown",
    AttachOffNoModel => "attach-off-no-model",
    AttachOffTextOnly => "attach-off-text-only",
    AttachOffPreparing => "attach-off-preparing",
    AttachOffCapturing => "attach-off-capturing",
    AttachOffPicking => "attach-off-picking",
    AttachOffScreen => "attach-off-screen",
    AttachOffFull => "attach-off-full",
    AttachCut => "attach-cut",
    AttachWindowTitle => "attach-window-title",
    AttachWindowTitleSeveral => "attach-window-title-several",
    AttachWindowTypes => "attach-window-types",
    AttachPreparing => "attach-preparing",
    AttachRemove => "attach-remove",
    AttachStop => "attach-stop",
    AttachChooseAgain => "attach-choose-again",
    AttachContinue => "attach-continue",
    AttachContinueSeveral => "attach-continue-several",
    AttachHint => "attach-hint",
    AttachImages => "attach-images",
    AttachReady => "attach-ready",
    AttachReadyUnsure => "attach-ready-unsure",
    AttachReadySeveral => "attach-ready-several",
    AttachReadySeveralUnsure => "attach-ready-several-unsure",
    MessageSend => "message-send",
    MessageSendAsking => "message-send-asking",
    MessageSendPicking => "message-send-picking",
    MessageSendPreparing => "message-send-preparing",
    MessageSendChoose => "message-send-choose",
    MessageSendModelUnknown => "message-send-model-unknown",
    MessageSendNoWords => "message-send-no-words",
    MessageSendOffline => "message-send-offline",
    MessageStop => "message-stop",
    MessageOffline => "message-offline",
    MessageHint => "message-hint",
    MessageTalkKeys => "message-talk-keys",
    TaskReplaceAsk => "task-replace-ask",
    TaskReplaceAskUnnamed => "task-replace-ask-unnamed",
    TaskReplaceNotNow => "task-replace-not-now",
    TaskReplaceConfirm => "task-replace-confirm",
    TaskCarryOn => "task-carry-on",
    TaskCarryOnWords => "task-carry-on-words",
    TaskStopped => "task-stopped",
    TaskStoppedForChat => "task-stopped-for-chat",
    TaskStoppedForTask => "task-stopped-for-task",
    ChatTaskStopped => "chat-task-stopped",
    ChatTaskStoppedUnnamed => "chat-task-stopped-unnamed",
    ChatTaskStoppedWaiting => "chat-task-stopped-waiting",
    ChatTaskStoppedCarryOn => "chat-task-stopped-carry-on",

    // Tasks
    Threads => "threads-title",
    OpenThreads => "action-threads",
    NewThread => "action-new-thread",
    SearchThreads => "threads-search",
    TasksSearch => "tasks-search",
    EmptyThreads => "threads-empty",
    EmptyThreadSearch => "threads-search-empty",
    ThreadGone => "thread-gone",
    SelectThread => "thread-select",
    ThreadCut => "thread-cut",
    OlderMessages => "thread-older",
    CloseThreads => "threads-close",
    ThreadUser => "thread-user",
    ThreadAssistant => "thread-assistant",
    ThreadNoVisual => "thread-no-visual",
    ThreadDrawingShown => "thread-drawing-shown",
    ThreadDrawingShow => "thread-drawing-show",
    ThreadDrawingAsking => "thread-drawing-asking",
    ThreadDrawingCancel => "thread-drawing-cancel",
    DismissOne => "dismiss-one",
    DismissInstructions => "dismiss-instructions",
    DismissPoint => "dismiss-point",
    DismissCard => "dismiss-card",
    DismissTitled => "dismiss-titled",
    DismissLeft => "dismiss-left",
    DismissMiddle => "dismiss-middle",
    DismissRight => "dismiss-right",
    DismissUpper => "dismiss-upper",
    DismissLower => "dismiss-lower",
    DismissMark => "dismiss-mark",
    DismissCancel => "dismiss-cancel",
    DismissChecking => "dismiss-checking",
    DismissUnavailable => "dismiss-unavailable",
    DismissMoving => "dismiss-moving",
    DismissChanged => "dismiss-changed",
    ThreadDrawingHide => "thread-drawing-hide",
    ThreadDrawingUnavailable => "thread-drawing-unavailable",
    ThreadsOffline => "threads-offline",
    ThreadSearchTooLong => "threads-search-too-long",
    ThreadsFailed => "threads-failed",
    TasksLoading => "tasks-loading",
    TasksMore => "tasks-more",
    TasksPrevious => "tasks-previous",
    TasksPageFailed => "tasks-page-failed",
    TasksNone => "tasks-none",
    TasksNoneLine => "tasks-none-line",
    TasksNoMatch => "tasks-no-match",
    TasksNarrow => "tasks-narrow",
    TasksNeedYou => "tasks-need-you",
    TasksNeedsYou => "tasks-group-needs-you",
    TasksWorking => "tasks-group-working",
    TasksDone => "tasks-group-done",
    TasksEarlier => "tasks-group-earlier",
    TasksSleeping => "tasks-group-sleeping",
    TasksOneAtATime => "tasks-one-at-a-time",
    TasksThinking => "tasks-thinking",
    TasksAnswering => "tasks-answering",
    TasksShowSleeping => "tasks-show-sleeping",
    TasksHideSleeping => "tasks-hide-sleeping",
    TasksHideSleepingAll => "tasks-hide-sleeping-all",
    TasksReply => "tasks-reply",
    TasksAll => "tasks-all",
    TasksNext => "tasks-next",
    TasksOpenTask => "tasks-open-task",
    TasksOpen => "tasks-open",
    TasksOverview => "tasks-overview",
    TasksDelete => "tasks-delete",
    TasksLinked => "tasks-linked",
    TasksUnlink => "tasks-unlink",
    TasksNewAsk => "tasks-new-ask",
    TasksNewLine => "tasks-new-line",
    MessageHintTask => "message-hint-task",
    MessageHintNew => "message-hint-new",
    TasksAgoNow => "tasks-ago-now",
    TasksAgoMinutes => "tasks-ago-minutes",
    TasksAgoHours => "tasks-ago-hours",
    TasksAgoDays => "tasks-ago-days",
    TasksAgoWeeks => "tasks-ago-weeks",
    DeleteThread => "thread-delete",
    DeleteThreadTitle => "thread-delete-title",
    DeleteThreadBody => "thread-delete-body",
    DeleteThreadCancel => "thread-delete-cancel",
    ThreadDeleting => "thread-deleting",
    ThreadDeleteFailed => "thread-delete-failed",
    ThreadDeleteAgain => "thread-delete-again",
    ThreadDeletesFull => "thread-deletes-full",
    ThreadDeleted => "thread-deleted",
    BackToKumo => "action-back-to-kumo",
    SwitchThread => "action-switch-task",
    RenameThread => "action-rename-task",
    SaveRename => "action-save-rename",
    CancelRename => "action-cancel-rename",
    RenameEmpty => "rename-empty",
    RenameTooLong => "rename-task-too-long",
    RenameNameTooLong => "rename-name-too-long",
    RenameOneLine => "rename-one-line",
    TaskFallback => "task-fallback",

    IssueLoading => "issue-loading",
    IssueUnavailable => "issue-unavailable",
    IssueDetailsLoading => "issue-details-loading",
    IssueDetailsUnavailable => "issue-details-unavailable",
    IssueReadOnly => "issue-read-only",
    IssueConsentTitle => "issue-consent-title",
    IssueConsentOpen => "issue-consent-open",
    IssueDismiss => "issue-dismiss",
    IssueCheckAgain => "issue-check-again",
    IssueReplacement => "issue-replacement",
    IssueListRepositories => "issue-list-repositories",
    IssueConnectGitHub => "issue-connect-github",
    IssueSignInGitHub => "issue-sign-in-github",
    IssuePending => "issue-pending",
    IssueQueueFailed => "issue-queue-failed",
    IssueActionUnavailable => "issue-action-unavailable",
    IssueReviewPending => "issue-review-pending",
    IssueReviewNotSaved => "issue-review-not-saved",
    IssueReviewCapacity => "issue-review-capacity",
    IssueAttemptNotSaved => "issue-attempt-not-saved",
    IssueConsentConsequence => "issue-consent-consequence",
    IssueConsentCancel => "issue-consent-cancel",
    IssueConsentConfirm => "issue-consent-confirm",
    IssueDuplicate => "issue-duplicate",

    // The panel's header
    PanelChat => "panel-chat",
    PanelSections => "panel-sections",
    OpenAsWindow => "open-as-window",
    BackToDock => "back-to-dock",

    // Settings
    Settings => "settings-title",
    OpenSettings => "action-settings",
    CloseSettings => "settings-close",
    General => "settings-general",
    Accounts => "settings-accounts",
    Connections => "settings-connections",
    Models => "settings-models",
    ModelsChat => "settings-models-chat",
    ModelsChatHelp => "settings-models-chat-help",
    ModelsNote => "settings-models-note",
    LocalTitle => "settings-local",
    LocalNote => "settings-local-note",
    LocalAddress => "settings-local-address",
    LocalAddressHint => "settings-local-address-hint",
    LocalAddressWrong => "settings-local-address-wrong",
    LocalFind => "settings-local-find",
    LocalFinding => "settings-local-finding",
    OllamaLooking => "ollama-looking",
    OllamaUnknown => "ollama-unknown",
    OllamaInstall => "ollama-install",
    OllamaGet => "ollama-get",
    OllamaUpdate => "ollama-update",
    OllamaUpdateForDownloads => "ollama-update-for-downloads",
    OllamaStores => "ollama-stores",
    OllamaLight => "ollama-light",
    OllamaLicense => "ollama-license",
    OllamaBalanced => "ollama-balanced",
    OllamaUnavailable => "ollama-unavailable",
    OllamaUntried => "ollama-untried",
    OllamaDownload => "ollama-download",
    OllamaDownloaded => "ollama-downloaded",
    OllamaUse => "ollama-use",
    OllamaKeepOpen => "ollama-keep-open",
    OllamaBusy => "ollama-busy",
    OllamaStarting => "ollama-starting",
    OllamaProgress => "ollama-progress",
    OllamaChecking => "ollama-checking",
    OllamaCancel => "ollama-cancel",
    OllamaCancelling => "ollama-cancelling",
    OllamaCancelled => "ollama-cancelled",
    OllamaDisk => "ollama-disk",
    OllamaStopped => "ollama-stopped",
    OllamaOffline => "ollama-offline",
    OllamaInterrupted => "ollama-interrupted",
    OllamaFailed => "ollama-failed",
    OllamaLost => "ollama-lost",
    LocalPick => "settings-local-pick",
    LocalNoModels => "settings-local-no-models",
    LocalChecking => "settings-local-checking",
    LocalReady => "settings-local-ready",
    LocalGone => "settings-local-gone",
    LocalCheck => "settings-local-check",
    LocalRemove => "settings-local-remove",
    LocalRemote => "settings-local-remote",
    LocalUnavailable => "settings-local-unavailable",
    LocalTextOnly => "settings-local-text-only",
    LocalMore => "settings-local-more",
    LocalFits => "settings-local-fits",
    LocalMemoryUnknown => "settings-local-memory-unknown",
    LocalBest => "settings-local-best",
    LocalLighter => "settings-local-lighter",
    LocalLight => "settings-local-light",
    LocalLightUsed => "settings-local-light-used",
    LocalBalanced => "settings-local-balanced",
    LocalBalancedUsed => "settings-local-balanced-used",
    LocalStrong => "settings-local-strong",
    LocalStrongUsed => "settings-local-strong-used",
    LocalUntriedCard => "settings-local-untried-card",
    LocalUntriedMac => "settings-local-untried-mac",
    LocalNotListed => "settings-local-not-listed",
    LocalTooBig => "settings-local-too-big",
    LocalTooBigSaved => "settings-local-too-big-saved",
    LocalUntested => "settings-local-untested",
    LocalAlso => "settings-local-also",
    LocalSwitching => "settings-local-switching",
    LocalUse => "settings-local-use",
    LocalPictures => "settings-local-pictures",
    LocalPicturesHelp => "settings-local-pictures-help",
    LocalPicturesTextOnly => "settings-local-pictures-text-only",
    LocalPicturesUnknown => "settings-local-pictures-unknown",
    LocalTrust => "settings-local-trust",
    ConnectionChatGptPlan => "connection-chatgpt-plan",
    ConnectionClaudePlan => "connection-claude-plan",
    ConnectionEmpty => "connection-empty",
    ConnectionChecking => "connection-checking",
    ConnectionConnected => "connection-connected",
    ConnectionFailed => "connection-failed",
    ConnectionCheck => "connection-check",
    ConnectionDisconnect => "connection-disconnect",
    ConnectionDisconnectTitle => "connection-disconnect-title",
    ConnectionDisconnectHelp => "connection-disconnect-help",
    ConnectionNeedsYou => "connection-needs-you",
    ConnectionCopyFailed => "connection-copy-failed",
    GitHubWaiting => "github-waiting",
    GitHubSignedOut => "github-signed-out",
    GitHubRemoving => "github-removing",
    GitHubRemovalFailed => "github-removal-failed",
    GitHubNotDurable => "github-not-durable",
    GitHubRequesting => "github-requesting",
    GitHubAwaiting => "github-awaiting",
    GitHubConnected => "github-connected",
    GitHubNotInstalled => "github-not-installed",
    GitHubNeedsSignIn => "github-needs-sign-in",
    GitHubNotVerified => "github-not-verified",
    GitHubCheckAgain => "github-check-again",
    GitHubConnect => "github-connect",
    GitHubSignInAgain => "github-sign-in-again",
    GitHubRefresh => "github-refresh",
    GitHubSignOut => "github-sign-out",
    GitHubTimeout => "github-timeout",
    GitHubFailure => "github-failure",
    GitHubOffline => "github-offline",
    GitHubCredentials => "github-credentials",
    GitHubRefused => "github-refused",
    GitHubUnavailable => "github-unavailable",
    GitHubProvider => "github-provider",
    GitHubConfiguration => "github-configuration",
    GitHubSavingDefault => "github-saving-default",
    GitHubDefaultRetained => "github-default-retained",
    GitHubDefaultRepository => "github-default-repository",
    GitHubChooseRepository => "github-choose-repository",
    GitHubEmptyRepositories => "github-empty-repositories",
    GitHubUnlistedRepositories => "github-unlisted-repositories",
    GitHubTruncatedRepositories => "github-truncated-repositories",
    GitHubVerification => "github-verification",
    GitHubCopyCode => "github-copy-code",
    GitHubCodeExpired => "github-code-expired",
    GitHubCanceling => "github-canceling",
    GitHubRefreshing => "github-refreshing",
    Voice => "settings-voice",
    SpeakAnswersAloud => "speak-answers-aloud",
    SpeakAnswersHelp => "speak-answers-help",
    TalkBackBusy => "talk-back-busy",
    Privacy => "settings-privacy",
    PrivacyStays => "privacy-stays",
    PrivacyStaysHelp => "privacy-stays-help",
    PrivacyLeaves => "privacy-leaves",
    PrivacyLeavesHelp => "privacy-leaves-help",
    About => "settings-about",
    AboutVersion => "about-version",
    AboutHelp => "about-help",
    AboutSource => "about-source",
    StoppedUnexpectedly => "stopped-unexpectedly",
    ReportProblem => "report-problem",
    ReportHelp => "report-help",
    ReportCopyAddress => "report-copy-address",
    ReportCopyDetails => "report-copy-details",
    ReportMailFailed => "report-mail-failed",
    ReportAttach => "report-attach",
    ReportSubject => "report-subject",
    ReportDetails => "report-details",
    AboutLicenses => "about-licenses",
    AboutLicense => "about-license",
    AboutNotices => "about-notices",
    AboutParakeet => "about-parakeet",
    AboutPhonon => "about-phonon",
    AboutSupertonic => "about-supertonic",
    AboutLfm3Audio => "about-lfm3-audio",
    AboutOpenFailed => "about-open-failed",
    AboutUpdateSwitch => "about-update-switch",
    AboutUpdateSwitchHelp => "about-update-switch-help",
    AboutUpdateCheck => "about-update-check",
    AboutUpdateRetry => "about-update-retry",
    AboutUpdateToday => "about-update-today",
    AboutUpdateYesterday => "about-update-yesterday",
    AboutUpdateOn => "about-update-on",
    AboutUpdateOff => "about-update-off",
    AboutUpdateGet => "about-update-get",
    UpdateRepair => "update-repair",
    AboutUpdateFailed => "about-update-failed",
    AboutUpdateFailedHelp => "about-update-failed-help",
    AboutUpdateDownloading => "about-update-downloading",
    AboutUpdateReady => "about-update-ready",
    AboutUpdateReadyHelp => "about-update-ready-help",
    AboutUpdateReadyOffHelp => "about-update-ready-off-help",
    AboutUpdateRestart => "about-update-restart",
    AboutUpdateInstallFailed => "about-update-install-failed",
    AboutUpdateInstallAgain => "about-update-install-again",
    AboutUpdateInstallWaits => "about-update-install-waits",
    AboutUpdateCut => "about-update-cut",
    AboutUpdateRefused => "about-update-refused",
    AboutUpdateNoSpace => "about-update-no-space",
    AboutUpdateNoPlace => "about-update-no-place",
    ModelSearch => "model-search",
    ModelChoose => "model-choose",
    ModelPickAnother => "model-pick-another",
    ModelUseDefault => "model-use-default",
    ModelChecking => "model-checking",
    ModelThinking => "model-thinking",
    ModelLocal => "model-local",
    ModelChanged => "model-changed",
    ModelChangedDefault => "model-changed-default",
    ModelChangedLocal => "model-changed-local",
    ChatTurnsLeftOut => "chat-turns-left-out",
    ChatOlderLeftOut => "chat-older-left-out",
    ChatLocalSlow => "chat-local-slow",
    ChatFellBack => "chat-fell-back",
    ChatFellBackNoScreen => "chat-fell-back-no-screen",
    PeekLocalAnswering => "peek-local-answering",
    FellBackSignInUnusable => "fell-back-sign-in-unusable",
    FellBackNoAnthropicKey => "fell-back-no-anthropic-key",
    FellBackPlanUnavailable => "fell-back-plan-unavailable",
    FellBackUnreachable => "fell-back-unreachable",
    FellBackOutage => "fell-back-outage",
    FellBackNotWorking => "fell-back-not-working",
    FellBackUnavailable => "fell-back-unavailable",
    EffortLow => "effort-low",
    EffortMedium => "effort-medium",
    EffortHigh => "effort-high",
    EffortXHigh => "effort-xhigh",
    EffortMax => "effort-max",
    EffortProviderDefault => "effort-provider-default",
    PrivacyTracking => "privacy-tracking",
    PrivacyTrackingHelp => "privacy-tracking-help",
    PrivacyFiles => "privacy-files",
    PrivacyFilesHelp => "privacy-files-help",
    PrivacyOpenFolder => "privacy-open-folder",
    PrivacyFolderFailed => "privacy-folder-failed",
    SpeechInput => "voice-speech-input",
    SpokenReplies => "voice-spoken-replies",
    SpokenRepliesModel => "voice-spoken-replies-model",
    SpokenRepliesInstall => "voice-spoken-replies-install",
    SpokenRepliesInstallHelp => "voice-spoken-replies-install-help",
    SpokenPlaybackUnavailable => "voice-spoken-playback-unavailable",
    SpokenPlaybackFailed => "voice-spoken-playback-failed",
    SpokenRepliesInstallAccessible => "voice-spoken-replies-install-accessible",
    SpokenRepliesRetry => "voice-spoken-replies-retry",
    SpokenRepliesRetryAccessible => "voice-spoken-replies-retry-accessible",
    SpokenRepliesUnknown => "voice-spoken-replies-unknown",
    SpokenRepliesVerifying => "voice-spoken-replies-verifying",
    SpokenRepliesDownloading => "voice-spoken-replies-downloading",
    SpokenRepliesLoading => "voice-spoken-replies-loading",
    SpokenRepliesRestartRequired => "voice-spoken-replies-restart-required",
    SpokenRepliesRestartToHear => "voice-spoken-replies-restart-to-hear",
    SpokenRepliesInstalledFailed => "voice-spoken-replies-installed-failed",
    SpokenRepliesNotInstalledFailed => "voice-spoken-replies-not-installed-failed",
    VoiceIdlePolicy => "voice-idle-policy",
    VoiceUse => "voice-use",
    VoiceUseHelp => "voice-use-help",
    VoiceInputUnsupported => "voice-input-unsupported",
    VoiceRepliesUnsupported => "voice-replies-unsupported",
    VoiceMicrophoneUnsupported => "voice-microphone-unsupported",
    VoiceSavedOnly => "voice-saved-only",
    VoiceHearingYou => "voice-hearing-you",
    VoiceTalkingBack => "voice-talking-back",
    VoiceRemoveModel => "voice-remove-model",
    VoiceInstall => "voice-install",
    VoiceRemove => "voice-remove",
    VoiceDownloadOffline => "voice-download-offline",
    VoiceMicrophone => "voice-microphone",
    VoiceMicrophoneHelp => "voice-microphone-help",
    VoiceMicrophoneDefault => "voice-microphone-default",
    VoiceMicrophoneUnknown => "voice-microphone-unknown",
    VoiceMicrophoneUnavailable => "voice-microphone-unavailable",
    VoiceMicrophoneBlocked => "voice-microphone-blocked",
    VoiceMicrophoneSelectedUnavailable => "voice-microphone-selected-unavailable",
    VoiceMicrophoneActionFailed => "voice-microphone-action-failed",
    VoiceMicrophoneOpenWindowsSettings => "voice-microphone-open-windows-settings",
    VoiceMicrophoneOpenSystemSettings => "voice-microphone-open-system-settings",
    VoiceMicrophoneUnasked => "voice-microphone-unasked",
    VoiceKumo => "voice-kumo",
    VoiceJuniper => "voice-juniper",
    VoiceSupertonic => "voice-supertonic",
    VoiceLanguage => "voice-language",
    VoiceLanguageHelp => "voice-language-help",
    VoiceLanguageMissing => "voice-language-missing",
    VoiceEnglish => "voice-language-english",
    VoiceSpanish => "voice-language-spanish",
    VoiceFrench => "voice-language-french",
    VoiceBrazilianPortuguese => "voice-language-brazilian-portuguese",
    VoiceOtherLanguages => "voice-other-languages",
    VoiceOtherLanguagesSpoken => "voice-other-languages-spoken",
    VoiceSupertonicName => "voice-supertonic-name",
    VoiceGraphicsCard => "voice-graphics-card",
    VoiceGraphicsCardDoes => "voice-graphics-card-does",
    VoiceGraphicsCardName => "voice-graphics-card-name",
    VoiceRuntimePackage => "voice-runtime-package",
    VoiceGraphicsCardWaiting => "voice-graphics-card-waiting",
    VoiceGraphicsCardFailed => "voice-graphics-card-failed",
    VoiceGraphicsCardUnfit => "voice-graphics-card-unfit",
    VoiceGraphicsCardRestart => "voice-graphics-card-restart",
    VoiceLfm3Audio => "voice-lfm3-audio",
    VoicePlay => "voice-play",
    VoiceStopPreview => "voice-stop-preview",
    VoicePreviewFailed => "voice-preview-failed",
    VoiceFreeMemory => "voice-free-memory",
    VoiceFreeMemoryHelp => "voice-free-memory-help",
    VoiceLocalNote => "voice-local-note",
    VoiceKept => "voice-idle-kept",
    Voice15Minutes => "voice-idle-15m",
    Voice1Hour => "voice-idle-1h",
    VoiceIdleHelp => "voice-idle-help",
    VoiceStatusUnknown => "voice-status-unknown",
    VoiceNotInstalled => "voice-not-installed",
    VoiceVerifying => "voice-verifying",
    VoiceDownloading => "voice-downloading",
    VoiceLoading => "voice-loading",
    VoiceReady => "voice-ready",
    VoiceUnloaded => "voice-unloaded",
    HoldPreparing => "hold-preparing",
    HoldToTalk => "hold-to-talk",
    HoldToTalkHelp => "hold-to-talk-help",
    HoldDisabled => "hold-disabled",
    HoldListening => "hold-listening",
    HoldNearLimit => "hold-near-limit",
    HoldStopping => "hold-stopping",
    HoldTranscribing => "hold-transcribing",
    HoldThinking => "hold-thinking",
    HoldEmpty => "hold-empty",
    HoldCancelled => "hold-cancelled",
    HoldUnavailable => "hold-unavailable",
    HoldMicrophoneUnavailable => "hold-microphone-unavailable",
    HoldUnconfirmed => "hold-unconfirmed",
    HoldFailed => "hold-failed",
    HoldNoConnection => "hold-no-connection",
    HoldLocalNotAnswering => "error-local-not-answering",
    HoldLocalUnavailable => "error-local-moved",
    HoldLost => "hold-lost",
    HoldLostRestored => "hold-lost-restored",
    HoldLostPictured => "hold-lost-pictured",
    HoldLostRestoredPictured => "hold-lost-restored-pictured",
    PictureNotKept => "picture-not-kept",
    ScreenNotIncludedModel => "screen-not-included-model",
    ScreenNotIncludedNotReady => "screen-not-included-not-ready",
    ScreenNotIncludedNothingThere => "screen-not-included-nothing-there",
    ScreenNotIncludedCantShare => "screen-not-included-cant-share",
    ScreenNotIncludedUnreadable => "screen-not-included-unreadable",
    ScreenNotIncludedTooLarge => "screen-not-included-too-large",
    ScreenNotIncludedChanged => "screen-not-included-changed",
    ScreenNotIncludedMirrored => "screen-not-included-mirrored",
    ScreenNotIncludedNotPermitted => "screen-not-included-not-permitted",
    ScreenNotIncludedTurnedOff => "screen-not-included-turned-off",
    ScreenHistoryAttached => "screen-history-attached",
    ShowScreenHistory => "show-screen-history",
    ImageHistory => "image-history",
    ShowScreen => "show-screen",
    ShowScreenSaveOnly => "show-screen-save-only",
    NshShowScreenHelp => "nsh-show-screen-help",
    ShowScreenHelp => "show-screen-help",
    ShowScreenHelpClaudeCode => "show-screen-help-claude-code",
    ShowScreenChanged => "show-screen-changed",
    ScreenNotIncludedPictureTooLarge => "screen-not-included-picture-too-large",
    ScreenHistoryChanged => "screen-history-changed",
    ScreenNoteCant => "screen-note-cant",
    ScreenNoteCan => "screen-note-can",
    ScreenAccessTitle => "screen-access-title",
    ScreenAccessExplain => "screen-access-explain",
    ScreenAccessRequest => "screen-access-request",
    ScreenAccessForward => "screen-access-forward",
    ScreenAccessPending => "screen-access-pending",
    ScreenAccessOpenSettings => "screen-access-open-settings",
    ScreenAccessPath => "screen-access-path",
    ScreenAccessGranted => "screen-access-granted",
    MarksSkipped => "marks-skipped",
    DrawingReplacementFailed => "error-drawing-replacement-failed",
    DrawingNotReturned => "error-drawing-not-returned",
    SavedDrawingRejected => "saved-drawing-rejected",
    VoiceRestartRequired => "voice-restart-required",
    VoiceInstalledFailed => "voice-installed-failed",
    VoiceNotInstalledFailed => "voice-not-installed-failed",
    VoiceDefaultModel => "voice-default-model",
    VoiceSpeechToText => "voice-speech-to-text",
    VoiceInstalled => "voice-installed",
    VoiceJuniperVoice => "voice-juniper-voice",
    VoiceSpokenRepliesName => "voice-spoken-replies-name",
    VoiceInstallModel => "voice-install-model",
    VoiceRetryModel => "voice-retry-model",
    VoiceLoadModel => "voice-load-model",
    VoiceCancelSetup => "voice-cancel-setup",
    VoiceCancelHelp => "voice-cancel-help",
    VoiceCancelAccessible => "voice-cancel-accessible",
    VoiceStarting => "voice-starting",
    VoiceReloading => "voice-reloading",
    VoiceCancelling => "voice-cancelling",
    VoiceRemoving => "voice-removing",
    VoiceRequestPending => "voice-request-pending",
    AssistantName => "settings-assistant-name",
    SettingsKumoName => "settings-kumo-name",
    SettingsUserNameHint => "settings-user-name-hint",
    SettingsHelpInstructions => "settings-help-instructions",
    SettingsHelpInstructionsHint => "settings-help-instructions-hint",
    SettingsHelpCount => "settings-help-count",
    SettingsHelpEmpty => "settings-help-empty",
    SettingsHelpTooLong => "settings-help-too-long",
    SettingsHelpControl => "settings-help-control",
    SettingsBarPosition => "settings-bar-position",
    SettingsBarPositionHelp => "settings-bar-position-help",
    SettingsBarPositionCustom => "settings-bar-position-custom",
    SettingsShowInTaskbar => "settings-show-in-taskbar",
    SettingsTaskbarHelp => "settings-taskbar-help",
    SettingsTaskbarUnavailable => "settings-taskbar-unavailable",
    UserName => "settings-user-name",
    UserNameHelp => "settings-user-name-help",
    SettingsSaving => "settings-saving",
    SettingsWorkingQuitWarning => "settings-working-quit-warning",
    SettingsWorkingQuitWarningHelp => "settings-working-quit-warning-help",
    SettingsOpenAtLoginWindows => "settings-open-at-login-windows",
    SettingsOpenAtLoginMacos => "settings-open-at-login-macos",
    SettingsOpenAtLoginHelp => "settings-open-at-login-help",
    SettingsLoginRefusedWindows => "settings-login-refused-windows",
    SettingsLoginRefusedMacos => "settings-login-refused-macos",
    SettingsLoginStartupApps => "settings-login-startup-apps",
    SettingsLoginItems => "settings-login-items",
    SettingsLoginUnreadWindows => "settings-login-unread-windows",
    SettingsLoginUnreadMacos => "settings-login-unread-macos",
    SettingsCancelQuit => "settings-cancel-quit",
    SettingsChoose => "settings-choose",
    SettingsOffline => "settings-offline",
    RenameBusy => "rename-busy",
    SettingsUnavailable => "settings-unavailable",
    SettingsNotSaved => "settings-not-saved",
    SettingsRowNotSaved => "settings-row-not-saved",
    SettingsSaveHelp => "settings-save-help",
    SettingsFieldSaved => "settings-field-saved",
    SettingsFieldUnsaved => "settings-field-unsaved",
    SettingsVersion => "settings-version",
    SettingsCopyBuild => "settings-copy-build",
    Appearance => "appearance",
    AppearanceLook => "appearance-look",
    AppearanceLookHelp => "appearance-look-help",
    AppearanceSystem => "appearance-system",
    AppearanceDusk => "appearance-dusk",
    AppearanceDay => "appearance-day",
    AppearanceBackdrop => "appearance-backdrop",
    AppearanceBackdropHelp => "appearance-backdrop-help",
    AppearanceBackdropNote => "appearance-backdrop-note",
    AppearanceBlurred => "appearance-blurred",
    AppearanceSolid => "appearance-solid",
    AppearanceGlass => "appearance-glass",
    AppearanceWidth => "appearance-width",
    AppearanceWidthHelp => "appearance-width-help",
    AppearanceWidthSmall => "appearance-width-small",
    AppearanceWidthMedium => "appearance-width-medium",
    AppearanceWidthLarge => "appearance-width-large",
    AppearanceKumoStyle => "appearance-kumo-style",
    AppearanceKumoCurrent => "appearance-kumo-current",
    AppearanceKumoRelief => "appearance-kumo-relief",
    AppearanceKumoSolid => "appearance-kumo-solid",
    AppearanceKumoCotton => "appearance-kumo-cotton",
    AppearanceKumoCottonOutline => "appearance-kumo-cotton-outline",
    AppearanceKumoRate => "appearance-kumo-rate",
    AppearanceKumoRateHelp => "appearance-kumo-rate-help",
    AppearanceKumoBalanced => "appearance-kumo-balanced",
    AppearanceKumoUncapped => "appearance-kumo-uncapped",
    AppearanceNotSaved => "appearance-not-saved",
    SettingsPositionUnavailable => "settings-position-unavailable",
    SettingsTaskbar => "settings-taskbar",
    TaskbarAddFailed => "taskbar-add-failed",
    TaskbarRemoveFailed => "taskbar-remove-failed",
    TaskbarUnconfirmed => "taskbar-unconfirmed",
    MaxFrameRate => "settings-max-frame-rate",
    MaxFrameRateHelp => "settings-max-frame-rate-help",
    FrameRateAutomatic => "settings-frame-rate-automatic",
    DefaultModel => "settings-default-model",
    ModelOnConnection => "settings-model-on-connection",
    ModelsNotListed => "settings-models-not-listed",

    // Shortcut
    ShortcutSection => "shortcut-section",
    ShortcutCapture => "shortcut-capture",
    ShortcutTry => "shortcut-try",
    ShortcutSave => "shortcut-save",
    ShortcutUnsaved => "shortcut-unsaved",
    ShortcutSaveReplaces => "shortcut-save-replaces",
    ShortcutRestore => "shortcut-restore",
    ShortcutPassThrough => "shortcut-pass-through",
    ShortcutInstructions => "shortcut-instructions",
    ShortcutPractice => "shortcut-practice",
    ShortcutRefused => "shortcut-refused",
    ShortcutCancelled => "shortcut-cancelled",
    ShortcutUnavailable => "shortcut-unavailable",
    ShortcutUnwired => "shortcut-unwired",
    ShortcutOldValue => "shortcut-old-value",
    ShortcutVoiceOver => "shortcut-voice-over",
    ShortcutEscapeStart => "shortcut-escape-start",
    ShortcutEscapeForceQuit => "shortcut-escape-force-quit",
    ShortcutUnverified => "shortcut-unverified",
    ShortcutSaving => "shortcut-saving",
    ShortcutNotSaved => "shortcut-not-saved",
    ShortcutHeld => "shortcut-held",
    ShortcutDoubleTap => "shortcut-double-tap",
    ShortcutTapToType => "shortcut-tap-to-type",
    ShortcutLeftCtrl => "shortcut-left-ctrl",
    ShortcutRightCtrl => "shortcut-right-ctrl",
    ShortcutLeftAlt => "shortcut-left-alt",
    ShortcutLeftShift => "shortcut-left-shift",
    ShortcutRightShift => "shortcut-right-shift",
    ShortcutLeftWin => "shortcut-left-win",
    ShortcutRightWin => "shortcut-right-win",
    ShortcutLeftControl => "shortcut-left-control",
    ShortcutRightControl => "shortcut-right-control",
    ShortcutLeftOption => "shortcut-left-option",
    ShortcutLeftCommand => "shortcut-left-command",
    ShortcutRightCommand => "shortcut-right-command",
    ShortcutNotGranted => "shortcut-not-granted",
    ShortcutAllow => "shortcut-allow",
    ShortcutShowSettings => "shortcut-show-settings",
    ShortcutNotNow => "shortcut-not-now",
    // Permission rows
    GrantKeys => "grant-keys",
    GrantKeysPurpose => "grant-keys-purpose",
    GrantKeysPath => "grant-keys-path",
    GrantKeysAllowed => "grant-keys-allowed",
    GrantMicrophonePurpose => "grant-microphone-purpose",
    GrantMicrophonePath => "grant-microphone-path",
    GrantMicrophoneAllowed => "grant-microphone-allowed",
    GrantControl => "grant-control",
    GrantControlPurpose => "grant-control-purpose",
    GrantControlPathAccessibility => "grant-control-path-accessibility",
    GrantControlPathDevice => "grant-control-path-device",
    GrantControlPathOverride => "grant-control-path-override",
    GrantControlAllowed => "grant-control-allowed",
    GrantScreen => "grant-screen",
    GrantScreenPurpose => "grant-screen-purpose",
    GrantScreenPath => "grant-screen-path",
    GrantScreenAllowed => "grant-screen-allowed",
    GrantUnchecked => "grant-unchecked",
    GrantOff => "grant-off",
    GrantAsked => "grant-asked",
    GrantLost => "grant-lost",
    GrantLimited => "grant-limited",
    GrantQuestion => "grant-question",
    GrantFinish => "grant-finish",
    GrantAllowed => "grant-allowed",
    GrantReopen => "grant-reopen",
    GrantScreenRefused => "grant-screen-refused",
    GrantAllow => "grant-allow",
    GrantOpenSettings => "grant-open-settings",
    GrantCheckAgain => "grant-check-again",
    GrantAskMacos => "grant-ask-macos",
    GrantHelperList => "grant-helper-list",
    GrantHelperTile => "grant-helper-tile",
    GrantDragApp => "grant-drag-app",
    GrantHelperSwitch => "grant-helper-switch",
    GrantHelperChoose => "grant-helper-choose",
    GrantHelperPassword => "grant-helper-password",
    // Delete everything
    EraseTooOld => "erase-too-old",
    EraseOthersLeft => "erase-others-left",
    EraseGroup => "erase-group",
    EraseTitle => "erase-title",
    EraseRowHelp => "erase-row-help",
    EraseOpen => "erase-open",
    EraseConfirmTitle => "erase-confirm-title",
    EraseScopeHistory => "erase-scope-history",
    EraseScopeConnections => "erase-scope-connections",
    EraseScopeSettings => "erase-scope-settings",
    EraseScopeLogs => "erase-scope-logs",
    EraseOutside => "erase-outside",
    EraseModelsChoice => "erase-models-choice",
    EraseModelsHelp => "erase-models-help",
    EraseModelsRetryHelp => "erase-models-retry-help",
    EraseWarning => "erase-warning",
    EraseCancel => "erase-cancel",
    EraseOffline => "erase-offline",
    EraseInUse => "erase-in-use",
    EraseLocalBusy => "erase-local-busy",
    EraseUnsent => "erase-unsent",
    EraseRequesting => "erase-requesting",
    EraseBusy => "erase-busy",
    EraseFailed => "erase-failed",
    EraseSettingsUnreadable => "erase-settings-unreadable",
    EraseOldHelp => "erase-old-help",
    EraseOldGuide => "erase-old-guide",
    EraseClose => "erase-close",
    EraseErasing => "erase-erasing",
    EraseOwed => "erase-owed",
    EraseIncomplete => "erase-incomplete",
    EraseRemaining => "erase-remaining",
    EraseRemHistory => "erase-rem-history",
    EraseRemConnections => "erase-rem-connections",
    EraseRemClaude => "erase-rem-claude",
    EraseRemSettings => "erase-rem-settings",
    EraseRemLogs => "erase-rem-logs",
    EraseRemModels => "erase-rem-models",
    EraseRemOther => "erase-rem-other",
    EraseConnectionsHelp => "erase-connections-help",
    EraseConnectionsGuide => "erase-connections-guide",
    EraseTryAgain => "erase-try-again",
    EraseRetryPending => "erase-retry-pending",
    EraseMaintBusy => "erase-maint-busy",
    EraseOpening => "erase-opening",
    EraseComplete => "erase-complete",
    ClearChatTitle => "clear-chat-title",
    ClearChatOpen => "clear-chat-open",
    ClearChatHelp => "clear-chat-help",
    ClearChatAsk => "clear-chat-ask",
    ClearChatOutside => "clear-chat-outside",
    ClearChatConfirm => "clear-chat-confirm",
    ClearChatClearing => "clear-chat-clearing",
    ClearChatDone => "clear-chat-done",
    ClearChatRemnantsStay => "clear-chat-remnants-stay",
    HistoryCleanupPending => "history-cleanup-pending",
    ClearChatBusy => "clear-chat-busy",
    ClearChatFailed => "clear-chat-failed",
    ClearChatOffline => "clear-chat-offline",

    // Onboarding
    OnboardingTitle => "onboarding-title",
    OnboardingLanguage => "onboarding-language",
    OnboardingEnglish => "onboarding-english",
    OnboardingBack => "onboarding-back",
    OnboardingGreeting => "onboarding-greeting",
    OnboardingGreetingHelp => "onboarding-greeting-help",
    OnboardingClose => "onboarding-close",
    OnboardingContinue => "onboarding-continue",
    OnboardingFinish => "onboarding-finish",
    OnboardingYourName => "onboarding-your-name",
    OnboardingUserHelp => "onboarding-user-help",
    OnboardingConnect => "onboarding-connect",
    OnboardingConnectHelp => "onboarding-connect-help",
    OnboardingPermissions => "onboarding-permissions",
    OnboardingPermissionsHelp => "onboarding-permissions-help",
    OnboardingShortcut => "onboarding-shortcut-title",
    OnboardingVoice => "onboarding-voice",
    OnboardingVoiceHelp => "onboarding-voice-help",
    OnboardingVoiceUnavailable => "onboarding-voice-unavailable",
    OnboardingVoiceCheck => "onboarding-voice-check",
    OnboardingVoiceCheckHelp => "onboarding-voice-check-help",
    OnboardingVoiceCheckStop => "onboarding-voice-check-stop",
    OnboardingVoiceHeard => "onboarding-voice-heard",
    OnboardingVoiceCheckBusy => "onboarding-voice-check-busy",
    OnboardingReady => "onboarding-ready",
    OnboardingReadyHelp => "onboarding-ready-help",
    OnboardingTour => "onboarding-tour",
    TourHome => "tour-home",
    TourShortcut => "tour-shortcut",
    TourMore => "tour-more",
    OnboardingProgress => "onboarding-progress",
    OnboardingSaveRefused => "onboarding-save-refused",
    OnboardingScreenNotice => "onboarding-screen-notice",
    OnboardingScreenPrivacy => "onboarding-screen-privacy",
    OnboardingNotNow => "onboarding-not-now",
    OnboardingPlan => "onboarding-plan",
    OnboardingWelcomeHelp => "onboarding-welcome-help",
    ShortcutKeys => "shortcut-keys",

    // ChatGPT accounts
    AccountProvider => "accounts-provider",
    AccountWaiting => "accounts-waiting",
    AccountOffline => "accounts-offline",
    UnsupportedPlatform => "error-unsupported-platform",
    AccountUsePlan => "accounts-use-plan",
    AccountContinue => "accounts-continue",
    AccountSignedOut => "accounts-signed-out",
    AccountSigningIn => "accounts-signing-in",
    AccountReplaceHelp => "accounts-replace-help",
    AccountCancel => "accounts-cancel",
    AccountOpenAgain => "accounts-open-again",
    AccountBusy => "accounts-busy",
    AccountBusyHelp => "accounts-busy-help",
    AccountTryAgain => "accounts-try-again",
    AccountCheckAgain => "accounts-check-again",
    AccountSavedSignInRecovered => "accounts-saved-sign-in-recovered",
    AccountLoadModels => "accounts-load-models",
    AccountLoadModelsHelp => "accounts-load-models-help",
    AccountCheckingSavedSignIn => "accounts-checking-saved-sign-in",
    AccountSavedSignInMissing => "accounts-saved-sign-in-missing",
    AccountSavedSignInMissingHelp => "accounts-saved-sign-in-missing-help",
    AccountSavedSignInMissingRestartHelp => "accounts-saved-sign-in-missing-restart-help",
    AccountSavedSignInMalformed => "accounts-saved-sign-in-malformed",
    AccountSavedSignInUnreadable => "accounts-saved-sign-in-unreadable",
    AccountSavedSignInChanged => "accounts-saved-sign-in-changed",
    AccountSavedSignInChangedHelp => "accounts-saved-sign-in-changed-help",
    AccountSavedSignInCheckHelp => "accounts-saved-sign-in-check-help",
    AccountIdentity => "accounts-identity",
    AccountUsingPlan => "accounts-using-plan",
    AccountPlanOff => "accounts-plan-off",
    AccountEnable => "accounts-enable",
    AccountUnavailable => "accounts-unavailable",
    AccountAttention => "accounts-attention",
    AccountRetryHelp => "accounts-retry-help",
    AccountSignInAgain => "accounts-sign-in-again",
    AccountSessionEnded => "accounts-session-ended",
    AccountManageUsage => "accounts-manage-usage",
    AccountSignOut => "accounts-sign-out",
    AccountSignOutTitle => "accounts-sign-out-title",
    AccountSignOutBody => "accounts-sign-out-body",
    AccountSignOutRegistration => "accounts-sign-out-registration",
    AccountSignOutConfirm => "accounts-sign-out-confirm",
    AccountDialogCancel => "accounts-dialog-cancel",
    AccountForget => "accounts-forget",
    AccountForgetTitle => "accounts-forget-title",
    AccountForgetBody => "accounts-forget-body",
    AccountForgetConfirm => "accounts-forget-confirm",
    AccountSigningOut => "accounts-signing-out",
    AccountStopped => "accounts-stopped",
    AccountCleanupRefused => "accounts-cleanup-refused",

    AccountNotDurable => "accounts-not-durable",
    AccountRevocationPending => "accounts-revocation-pending",
    AccountRevocationUnconfirmed => "accounts-revocation-unconfirmed",
    AccountEarlierRevocationUnconfirmed => "accounts-earlier-revocation-unconfirmed",
    AccountSendFailed => "accounts-send-failed",
    AccountLocal => "accounts-local",
    AccountRemote => "accounts-remote",
    AccountSignOutNeedsRetry => "accounts-sign-out-needs-retry",
    AccountSignOutRetryTitle => "accounts-sign-out-retry-title",
    AccountSignOutRetryBody => "accounts-sign-out-retry-body",
    AccountRetryInSettings => "accounts-retry-in-settings",
    AccountCleanupRefusedHelp => "accounts-cleanup-refused-help",
    AccountNotDurableHelp => "accounts-not-durable-help",
    AccountBacklogLead => "accounts-backlog-lead",
    AccountBacklogRetry => "accounts-backlog-retry",
    AccountBacklogExpiry => "accounts-backlog-expiry",
    AccountBacklogRecovery => "accounts-backlog-recovery",

    // Anthropic API key
    AnthropicTitle => "anthropic-title",
    AnthropicProvider => "anthropic-provider",
    AnthropicInlineIntro => "anthropic-inline-intro",
    AnthropicVerifyFirst => "anthropic-verify-first",
    AnthropicCheckingSaved => "anthropic-checking-saved",
    AnthropicEntryUnavailable => "anthropic-entry-unavailable",
    AnthropicPlaceholder => "anthropic-placeholder",
    AnthropicSubmit => "anthropic-submit",
    AnthropicVerified => "anthropic-verified",
    AnthropicShowKey => "anthropic-show-key",
    AnthropicTryAgain => "anthropic-try-again",
    AnthropicIntro => "anthropic-intro",
    AnthropicDisclosure => "anthropic-check-disclosure",
    AnthropicSavedKeyDisclosure => "anthropic-saved-key-check-disclosure",
    AnthropicBilling => "anthropic-billing",
    AnthropicPaste => "anthropic-paste",
    AnthropicPasteUnavailable => "anthropic-paste-unavailable",
    AnthropicReplaceNote => "anthropic-replace-note",
    AnthropicMissing => "anthropic-missing",
    AnthropicSaving => "anthropic-saving",
    AnthropicChecking => "anthropic-checking",
    AnthropicSaved => "anthropic-saved",
    AnthropicReady => "anthropic-ready",
    AnthropicRejected => "anthropic-rejected",
    AnthropicUnconfirmed => "anthropic-unconfirmed",
    AnthropicCheck => "anthropic-check",
    AnthropicRetry => "anthropic-retry",
    AnthropicClipboardInvalid => "anthropic-clipboard-invalid",
    AnthropicClipboardTooLong => "anthropic-clipboard-too-long",
    AnthropicSaveFailed => "anthropic-save-failed",
    AnthropicSaveUnconfirmed => "anthropic-save-unconfirmed",
    AnthropicRemoving => "anthropic-removing",
    AnthropicRemovePending => "anthropic-remove-pending",
    AnthropicDisconnectUnconfirmed => "anthropic-disconnect-unconfirmed",
    AnthropicDisconnectInSettings => "anthropic-disconnect-in-settings",
    AnthropicRemoveChanged => "anthropic-remove-changed",
    AnthropicRemoveOpen => "anthropic-remove-open",
    AnthropicRemove => "anthropic-remove",
    AnthropicRemoveTitle => "anthropic-remove-title",
    AnthropicRemoveBody => "anthropic-remove-body",
    AnthropicFormat => "error-anthropic-key-format",
    AnthropicSubscriptionToken => "error-anthropic-key-subscription-token",
    AnthropicAdminKey => "error-anthropic-key-admin-key",
    AnthropicWorkspaceRequired => "error-anthropic-key-workspace-required",
    AnthropicRefused => "error-anthropic-key-rejected",
    AnthropicSubscriptionTokenReason => "anthropic-subscription-token-reason",
    AnthropicAdminKeyReason => "anthropic-admin-key-reason",
    AnthropicWorkspaceRequiredReason => "anthropic-workspace-required-reason",
    AnthropicRefusedReason => "anthropic-refused-reason",

    // Claude Code
    ClaudeProvider => "claude-provider",
    LocalProvider => "local-provider",
    ClaudeReview => "claude-review",
    ClaudeConnect => "claude-connect",
    ClaudeDisconnect => "claude-disconnect",
    ClaudeFind => "claude-find",
    ClaudePolicyNotice => "claude-policy-notice",
    ClaudeBefore => "claude-before",
    ClaudeDuring => "claude-during",
    ClaudeFallback => "claude-fallback",
    ClaudeDeadline => "claude-deadline",
    ClaudeDisconnectBody => "claude-disconnect-body",
}

impl Text {
    /// Captions for named positions only. An along-edge place checks its nearest named position.
    pub const POSITIONS: [Self; DockPosition::ALL.len()] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::MiddleLeft,
        Self::Center,
        Self::MiddleRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    /// The line saying why a screen hold's picture wasn't included.
    pub const fn screen_not_included(class: ScreenClass) -> Self {
        match class {
            ScreenClass::NotReady => Self::ScreenNotIncludedNotReady,
            ScreenClass::NothingThere => Self::ScreenNotIncludedNothingThere,
            ScreenClass::CantShare => Self::ScreenNotIncludedCantShare,
            ScreenClass::Unreadable => Self::ScreenNotIncludedUnreadable,
            ScreenClass::TooLarge => Self::ScreenNotIncludedTooLarge,
            ScreenClass::Changed => Self::ScreenNotIncludedChanged,
            ScreenClass::ModelCantSee => Self::ScreenNotIncludedModel,
            ScreenClass::Mirrored => Self::ScreenNotIncludedMirrored,
            ScreenClass::NotPermitted => Self::ScreenNotIncludedNotPermitted,
        }
    }

    /// The Privacy tab's help for `offered`. Claude Code, a program running as the user, gets its
    /// own narrower promise while the offer goes to it.
    pub const fn show_screen_help(offered: Option<&ScreenHolds>) -> Self {
        match offered {
            Some(ScreenHolds::On {
                connection: ConnectionKind::ClaudeCode,
                ..
            }) => Self::ShowScreenHelpClaudeCode,
            _ => Self::ShowScreenHelp,
        }
    }

    /// The history line under a held turn saying why its screen hold's picture wasn't included.
    /// None for a turn whose picture was taken, which [`Strings::pictured`] speaks for.
    pub const fn held_screen(screen: HeldScreen) -> Option<Self> {
        Some(match screen {
            // A stored turn doesn't say which flow it came from, so these two read true for both.
            HeldScreen::NotIncluded(ScreenClass::TooLarge) => {
                Self::ScreenNotIncludedPictureTooLarge
            }
            HeldScreen::NotIncluded(ScreenClass::Changed) => Self::ScreenHistoryChanged,
            HeldScreen::NotIncluded(class) => Self::screen_not_included(class),
            HeldScreen::Withdrawn => Self::ScreenNotIncludedTurnedOff,
            HeldScreen::Attached | HeldScreen::Screen | HeldScreen::Unsent | HeldScreen::Image => {
                return None;
            }
        })
    }
}

/// A thread's loaded catalog, including its English fallback when needed.
pub struct Strings {
    bundle: FluentBundle<FluentResource>,
    fallback: Option<Box<Self>>,
    /// The platform's name for its credential store, every message's `$store`.
    store: String,
    /// The platform's name for the app's tray menu, every message's `$tray`.
    tray: String,
}

impl std::fmt::Debug for Strings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Strings").finish_non_exhaustive()
    }
}

impl Strings {
    /// A notice followed by a second sentence explaining the outcome.
    pub fn notice_pair(&self, notice: &str, detail: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("notice", notice);
        args.set("detail", detail);
        self.format("notice-pair", Some(&args))
    }

    /// A screen reader's name for an action in a named row.
    pub fn row_action(&self, row: &str, action: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("row", row);
        args.set("action", action);
        self.format("row-action", Some(&args))
    }

    /// Two pieces of one glanceable line, in the locale's order.
    pub fn peek_pair(&self, lead: &str, detail: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("lead", lead);
        args.set("detail", detail);
        self.format("peek-pair", Some(&args))
    }

    /// A voice model's Settings line: what it does, its status, and its download size in whole
    /// megabytes.
    pub fn voice_model_line(&self, does: Text, status: Text, bytes: u64) -> String {
        let mut args = FluentArgs::new();
        args.set("does", self.get(does));
        args.set("status", self.get(status));
        args.set("megabytes", bytes.saturating_add(500_000) / 1_000_000);
        self.format("voice-model-line", Some(&args))
    }

    /// The tray or menu bar item's tooltip, which names the edition since two can run at once.
    pub fn dock_tooltip(&self, state: Text) -> String {
        let mut args = FluentArgs::new();
        args.set(
            "app",
            kumochi_protocol::constants::ProductIdentity::ACTIVE.display_name,
        );
        args.set("state", self.get(state));
        self.format(Text::DockTooltip.id(), Some(&args))
    }

    pub fn taskbar(&self) -> String {
        let mut args = FluentArgs::new();
        args.set("app", kumochi_protocol::constants::DISPLAY_NAME);
        self.format(Text::SettingsTaskbar.id(), Some(&args))
    }

    /// What the icon under a held turn says: which picture may have been sent with the turn. None for a
    /// turn with no picture. The brain clears a picture no request carried, so this over-reports
    /// only for a request that failed before its upload began, or after a crash before the
    /// clear. The catalog may name the app.
    pub fn pictured(&self, screen: HeldScreen) -> Option<String> {
        let text = match screen {
            HeldScreen::Attached => Text::ScreenHistoryAttached,
            HeldScreen::Screen => Text::ShowScreenHistory,
            HeldScreen::Image => Text::ImageHistory,
            HeldScreen::NotIncluded(_) | HeldScreen::Withdrawn | HeldScreen::Unsent => {
                return None;
            }
        };
        let mut args = FluentArgs::new();
        args.set("app", kumochi_protocol::constants::DISPLAY_NAME);
        Some(self.format(text.id(), Some(&args)))
    }

    /// The Privacy tab's setting, named for the assistant.
    pub fn show_screen(&self, assistant: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("assistant", assistant);
        self.format(Text::ShowScreen.id(), Some(&args))
    }

    /// What that setting sends and where, with the product name: `help` is
    /// [`Text::show_screen_help`] for the offer.
    pub fn show_screen_help(&self, help: Text) -> String {
        let mut args = FluentArgs::new();
        args.set("app", kumochi_protocol::constants::DISPLAY_NAME);
        self.format(help.id(), Some(&args))
    }

    /// Why the help box's text was refused, its bound from the protocol.
    pub fn help_error(&self, error: HelpError) -> String {
        match error {
            HelpError::Empty => self.get(Text::SettingsHelpEmpty),
            HelpError::TooLong => {
                let mut args = FluentArgs::new();
                args.set(
                    "max",
                    u64::try_from(MAX_HELP_CHARS).expect("the help bound fits u64"),
                );
                self.format(Text::SettingsHelpTooLong.id(), Some(&args))
            }
            HelpError::Control => self.get(Text::SettingsHelpControl),
        }
    }

    /// The help box's live count of `count` characters out of `max`.
    pub fn help_count(&self, count: usize, max: usize) -> String {
        let mut args = FluentArgs::new();
        args.set(
            "count",
            u64::try_from(count).expect("a character count fits u64"),
        );
        args.set(
            "max",
            u64::try_from(max).expect("a character count fits u64"),
        );
        self.format(Text::SettingsHelpCount.id(), Some(&args))
    }

    pub fn onboarding_progress(&self, current: u8, total: u8) -> String {
        let mut args = FluentArgs::new();
        args.set("current", current);
        args.set("total", total);
        self.format(Text::OnboardingProgress.id(), Some(&args))
    }

    /// A text that names the product. Every text gets the name from the constants file.
    pub fn with_app(&self, text: Text) -> String {
        self.format(text.id(), None)
    }

    /// About's line with this build's `version`.
    pub fn about_version(&self, version: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("version", version);
        self.format(Text::AboutVersion.id(), Some(&args))
    }

    /// About's line for a copy that is up to date: `text` is the one for the day it last
    /// checked, and `when` is the time that day or, for an older day, its date.
    pub fn update_checked(&self, text: Text, when: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("when", when);
        self.format(text.id(), Some(&args))
    }

    /// About's line about a newer `version`: so many hundredths of it are here, and this copy
    /// is `current`.
    pub fn update_newer(&self, text: Text, version: &str, percent: u8, current: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("version", version);
        args.set("percent", percent);
        args.set("current", current);
        self.format(text.id(), Some(&args))
    }

    /// The complete text offered to the clipboard and the mail app.
    pub fn report_details(&self) -> String {
        let mut args = FluentArgs::new();
        args.set("build", kumochi_protocol::BUILD_ID);
        args.set("system", std::env::consts::OS);
        args.set("version", kumochi_logging::platform::system_version());
        args.set("architecture", std::env::consts::ARCH);
        self.format(Text::ReportDetails.id(), Some(&args))
            .replace('\n', "\r\n")
    }

    /// A text that names the assistant as well as the product.
    pub fn with_names(&self, text: Text, assistant: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("app", kumochi_protocol::constants::DISPLAY_NAME);
        args.set("assistant", assistant);
        self.format(text.id(), Some(&args))
    }

    /// A complete erase's note that `count` credentials other profiles wrote are still in the
    /// credential store.
    pub fn erase_others_left(&self, count: u32) -> String {
        let mut args = FluentArgs::new();
        args.set("app", kumochi_protocol::constants::DISPLAY_NAME);
        args.set("count", count);
        self.format(Text::EraseOthersLeft.id(), Some(&args))
    }

    /// The text for `text`. A missing entry shows its id, which the unit test rules out.
    pub fn get(&self, text: Text) -> String {
        self.format(text.id(), None)
    }

    pub fn assistant(&self, assistant: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("assistant", assistant);
        self.format(Text::ThreadAssistant.id(), Some(&args))
    }

    pub fn chat_message(&self, speaker: &str, body: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("speaker", speaker);
        args.set("body", body);
        self.format("chat-message", Some(&args))
    }

    /// A picture in an answer, drawn as its description instead of being loaded.
    pub fn picture(&self, description: &str) -> String {
        if description.trim().is_empty() {
            return self.get(Text::ChatPicture);
        }
        let mut args = FluentArgs::new();
        args.set("description", description);
        self.format("chat-picture-described", Some(&args))
    }

    /// The model and effort shown in the picker and the conversation.
    pub fn model_effort(&self, model: &str, effort: Text) -> String {
        let mut args = FluentArgs::new();
        args.set("model", model);
        args.set("effort", self.get(effort));
        self.format("model-effort", Some(&args))
    }

    /// A model row whose name another connection's model shares, with its connection's name.
    pub fn model_on(&self, model: &str, connection: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("model", model);
        args.set("connection", connection);
        self.format(Text::ModelOnConnection.id(), Some(&args))
    }

    /// The onboarding window's heading, with the product name.
    pub fn onboarding_title(&self) -> String {
        let mut args = FluentArgs::new();
        args.set("app", kumochi_protocol::constants::DISPLAY_NAME);
        self.format("onboarding-title", Some(&args))
    }

    /// The welcome's words before and after the name input, which may sit anywhere in it. Both
    /// are trimmed, since the row spaces the input itself.
    pub fn onboarding_welcome(&self) -> (String, String) {
        let mut args = FluentArgs::new();
        args.set("name", SPOT);
        around_spot(self.format("onboarding-welcome", Some(&args)))
    }

    /// The shortcut step's words before and after the keys, which may sit anywhere in it, then
    /// its help line, with the assistant's name.
    pub fn onboarding_shortcut(&self, assistant: &str) -> [String; 3] {
        let mut args = FluentArgs::new();
        args.set("assistant", assistant);
        args.set("keys", SPOT);
        let (before, after) = around_spot(self.format("onboarding-shortcut", Some(&args)));
        [
            before,
            after,
            self.format("onboarding-shortcut-help", Some(&args)),
        ]
    }

    /// A function key's keycap.
    pub fn function_key(&self, number: u8) -> String {
        let mut args = FluentArgs::new();
        args.set("number", number);
        self.format("keycap-function", Some(&args))
    }

    /// A chord's keycaps in this platform's key names: a left key by its plain name, a right one by
    /// its side, then the function key.
    pub fn keycaps(&self, chord: ShortcutChord) -> Vec<String> {
        crate::platform::KEY_NAMES
            .into_iter()
            .filter(|(bit, ..)| chord.modifiers() & bit != 0)
            .map(|(_, cap, _)| self.get(cap))
            .chain(chord.function().map(|key| self.function_key(key)))
            .collect()
    }

    /// A chord by every key's sided name in this platform's key names, such as "Left Ctrl + F6".
    pub fn shortcut_name(&self, chord: ShortcutChord) -> String {
        let keys: Vec<_> = crate::platform::KEY_NAMES
            .into_iter()
            .filter(|(bit, ..)| chord.modifiers() & bit != 0)
            .map(|(.., name)| self.get(name))
            .chain(chord.function().map(|key| self.function_key(key)))
            .collect();
        keys.join(&format!(" {} ", self.get(Text::KeycapJoin)))
    }

    /// A shortcut candidate not yet saved.
    pub fn unsaved_shortcut(&self, chord: ShortcutChord) -> String {
        let mut args = FluentArgs::new();
        args.set("keys", self.shortcut_name(chord));
        self.format(Text::ShortcutUnsaved.id(), Some(&args))
    }

    /// A line naming a chord's keys in words, such as "Hold Ctrl + Alt to speak".
    pub fn with_keys(&self, text: Text, chord: ShortcutChord) -> String {
        let join = format!(" {} ", self.get(Text::KeycapJoin));
        let mut args = FluentArgs::new();
        args.set("keys", self.keycaps(chord).join(&join));
        self.format(text.id(), Some(&args))
    }

    /// A peek hint's words before and after the keys, which may sit anywhere in it.
    pub fn around_keys(&self, text: Text) -> (String, String) {
        let mut args = FluentArgs::new();
        args.set("keys", SPOT);
        around_spot(self.format(text.id(), Some(&args)))
    }

    /// The question for the user's name and its help line, with the assistant's name.
    pub fn onboarding_user(&self, assistant: &str) -> [String; 2] {
        let mut args = FluentArgs::new();
        args.set("assistant", assistant);
        ["onboarding-user", "onboarding-user-help"].map(|id| self.format(id, Some(&args)))
    }

    /// The account step's heading and help line, with the assistant's name.
    pub fn onboarding_accounts(&self, assistant: &str) -> [String; 2] {
        let mut args = FluentArgs::new();
        args.set("assistant", assistant);
        ["onboarding-accounts", "onboarding-accounts-help"].map(|id| self.format(id, Some(&args)))
    }

    pub fn issue_title(&self, title: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("title", title);
        self.format("thread-issue-title", Some(&args))
    }

    /// The delete dialog's body, with what Kumo keeps.
    pub fn delete_body(&self, assistant: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("assistant", assistant);
        self.format("thread-delete-confirmation", Some(&args))
    }

    /// The drop label under a carried Kumo: `app` is the window's title, which is screen text.
    pub fn perch_on(&self, app: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("app", app);
        self.format(Text::PerchOn.id(), Some(&args))
    }

    pub fn back_to_kumo(&self, assistant: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("assistant", assistant);
        self.format(Text::BackToKumo.id(), Some(&args))
    }

    /// A task card's accessible name: its title, its state and the line it shows, if any.
    pub fn task_card(&self, title: &str, state: Text, line: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("task", title);
        args.set("state", self.get(state));
        args.set("line", line);
        self.format(
            if line.is_empty() {
                "tasks-card"
            } else {
                "tasks-card-line"
            },
            Some(&args),
        )
    }

    /// A wide overview's count tile, as a screen reader says it: its count, then its state.
    pub fn task_tile(&self, state: Text, count: u32) -> String {
        let mut args = FluentArgs::new();
        args.set("state", self.get(state));
        args.set("count", count);
        self.format("tasks-tile", Some(&args))
    }

    /// Kumo's state word with the task it addresses, as the header shows it.
    pub fn state_with_task(&self, state: Text, task: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("state", self.get(state));
        args.set("task", task);
        self.format("kumo-state-task", Some(&args))
    }

    /// An open task's line for the app it was started from.
    pub fn linked_app(&self, app: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("app", app);
        self.format(Text::TasksLinked.id(), Some(&args))
    }

    /// A peek line that names the `folder` the data folder's chain stops at.
    pub fn with_folder(&self, text: Text, folder: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("folder", folder);
        self.format(text.id(), Some(&args))
    }

    /// A line that names a task by its title.
    pub fn with_task(&self, text: Text, task: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("task", task);
        self.format(text.id(), Some(&args))
    }

    pub fn nearest_dock_preset(&self, position: Text) -> String {
        let mut args = FluentArgs::new();
        args.set("position", self.get(position));
        self.format("settings-bar-position-nearest", Some(&args))
    }

    /// A text that quotes what the user searched for.
    pub fn with_words(&self, text: Text, words: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("words", words);
        self.format(text.id(), Some(&args))
    }

    /// Where a listed target is, then its `side` and its `number` where others read the same.
    pub fn dismiss_place(
        &self,
        position: Option<Text>,
        side: Option<Text>,
        number: Option<usize>,
    ) -> Option<String> {
        let words = [position, side].into_iter().flatten();
        let parts = words
            .map(|text| self.get(text))
            .chain(number.map(|number| number.to_string()));
        let place = parts.reduce(|first, second| {
            let mut args = FluentArgs::new();
            args.set("first", first);
            args.set("second", second);
            self.format("dismiss-place-more", Some(&args))
        })?;
        let mut args = FluentArgs::new();
        args.set("place", place);
        Some(self.format("dismiss-place", Some(&args)))
    }

    /// A listed target's whole name, as a screen reader says it.
    pub fn dismiss_target(&self, choice: &str, position: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("choice", choice);
        args.set("position", position);
        self.format("dismiss-choice-position", Some(&args))
    }

    /// A line that names a model as the picker shows it.
    pub fn with_model(&self, text: Text, model: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("model", model);
        self.format(text.id(), Some(&args))
    }

    /// Where a screenshot shared with the saved model goes, without a path from its id.
    pub fn local_screenshots(&self, server: &kumochi_protocol::message::LocalServer) -> String {
        let mut args = FluentArgs::new();
        let model = server.model.shown();
        args.set("model", model.as_str());
        args.set("address", server.address.to_string());
        self.format("privacy-local-screenshots", Some(&args))
    }

    /// What the chip of the attached image `file` says: which it is of several, and which model
    /// takes it, once that's known.
    pub fn attached(&self, file: &str, [at, count]: [usize; 2], model: Option<&str>) -> String {
        let mut args = FluentArgs::new();
        args.set("file", file);
        args.set("at", at);
        args.set("count", count);
        if let Some(model) = model {
            args.set("model", model);
        }
        let text = match (count > 1, model.is_some()) {
            (false, true) => Text::AttachReady,
            (false, false) => Text::AttachReadyUnsure,
            (true, true) => Text::AttachReadySeveral,
            (true, false) => Text::AttachReadySeveralUnsure,
        };
        self.format(text.id(), Some(&args))
    }

    /// A text that names an attached image's `file`.
    pub fn with_file(&self, text: Text, file: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("file", file);
        self.format(text.id(), Some(&args))
    }

    /// Why `file`, one of several, couldn't be attached.
    pub fn file_why(&self, file: &str, why: Text) -> String {
        let mut args = FluentArgs::new();
        args.set("file", file);
        args.set("why", self.get(why));
        self.format(Text::AttachFileWhy.id(), Some(&args))
    }

    /// That a message has as many images as it may.
    pub fn images_full(&self) -> String {
        let mut args = FluentArgs::new();
        args.set("count", kumochi_protocol::message::MAX_IMAGES);
        self.format(Text::AttachOffFull.id(), Some(&args))
    }

    /// That only the first `added` of the chosen images fitted on the message.
    pub fn images_cut(&self, added: usize) -> String {
        let mut args = FluentArgs::new();
        args.set("max", kumochi_protocol::message::MAX_IMAGES);
        args.set("count", added);
        self.format(Text::AttachCut.id(), Some(&args))
    }

    /// A text that names the service behind a connection.
    pub fn with_provider(&self, text: Text, provider: Text) -> String {
        let mut args = FluentArgs::new();
        args.set("provider", self.get(provider));
        self.format(text.id(), Some(&args))
    }

    /// `why` a cloud model couldn't take a turn and the `model` that did, in `text`'s words.
    pub fn fell_back(&self, text: Text, why: &str, model: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("why", why);
        args.set("model", model);
        self.format(text.id(), Some(&args))
    }

    pub fn frame_rate(&self, fps: f64) -> String {
        let mut args = FluentArgs::new();
        args.set("fps", (fps * 10.0).round() / 10.0);
        self.format("settings-frame-rate-now", Some(&args))
    }

    pub fn focus(&self, task: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("task", task);
        self.format("task-focus", Some(&args))
    }

    /// The text for an error the brain sent, with its typed arguments.
    pub fn error(&self, error: &UserError) -> String {
        let mut args = FluentArgs::new();
        args.set("ollama", kumochi_protocol::constants::OLDEST_OLLAMA);
        for arg in error.args() {
            match *arg {
                ErrorArg::Seconds(seconds) => args.set("seconds", seconds),
                ErrorArg::Count(count) => args.set("count", count),
            }
        }
        self.format(error_id(error.key()), Some(&args))
    }
}

/// Stands in for an element placed inside a sentence, so the words around it can be split off.
const SPOT: &str = "\u{E000}";

/// The words before and after [`SPOT`], trimmed, since the row spaces the element itself.
fn around_spot(text: String) -> (String, String) {
    match text.split_once(SPOT) {
        Some((before, after)) => (before.trim().to_owned(), after.trim().to_owned()),
        None => (text, String::new()),
    }
}

/// Each error's catalog id, grouped by feature.
const fn error_id(key: ErrorKey) -> &'static str {
    match key {
        // Settings
        ErrorKey::SettingsRefused => "error-settings-refused",
        ErrorKey::ConfigUnreadable => "error-config-unreadable",

        // ChatGPT and provider errors
        ErrorKey::SignInTimedOut => "error-sign-in-timed-out",
        ErrorKey::SignInFailed => "error-sign-in-failed",
        ErrorKey::SignInOtherAccount => "error-sign-in-other-account",
        ErrorKey::BrowserUnavailable => "error-browser-unavailable",
        ErrorKey::AccountOffline => "error-account-offline",
        ErrorKey::CredentialsUnavailable => "error-credentials-unavailable",
        ErrorKey::RevocationBacklog => Text::AccountBacklogLead.id(),
        ErrorKey::TrustStoreUnavailable => "error-trust-store-unavailable",
        ErrorKey::UnsupportedPlatform => "error-unsupported-platform",
        ErrorKey::PlanNotEnabled => "error-plan-not-enabled",
        ErrorKey::AccountMisconfigured => "error-account-misconfigured",
        ErrorKey::SignOutNotDurable => "error-sign-out-not-durable",
        ErrorKey::SessionEnded => "error-session-ended",
        ErrorKey::PlanUnavailable => "error-plan-unavailable",
        ErrorKey::UsageLimit => "error-usage-limit",
        ErrorKey::AccountRefused => "error-account-refused",
        ErrorKey::RequestRefused => "error-request-refused",
        ErrorKey::ChatGptPlanOffline => Text::PeekChatGptPlanOffline.id(),
        ErrorKey::ChatGptUnsupported => Text::PeekChatGptUnsupported.id(),
        ErrorKey::ChatGptInvalid => Text::PeekChatGptInvalid.id(),
        ErrorKey::ResponseUnreadable => "error-response-unreadable",
        ErrorKey::SignInNeeded => "error-sign-in-needed",
        ErrorKey::ModelUnavailable => "error-model-unavailable",
        ErrorKey::LocalOff => "error-local-off",
        ErrorKey::LocalUnfinished => "error-local-unfinished",
        ErrorKey::LocalRefused => "error-local-refused",
        ErrorKey::LocalIncomplete => "error-local-incomplete",
        ErrorKey::LocalUnreadable => "error-local-unreadable",
        ErrorKey::LocalMoved => "error-local-moved",
        ErrorKey::LocalNotAnswering => "error-local-not-answering",
        ErrorKey::LocalModelGone => "error-local-model-gone",
        ErrorKey::LocalUnsent => "error-local-unsent",
        ErrorKey::LocalTooLong => "error-local-too-long",
        ErrorKey::LocalRemote => "error-local-remote",
        ErrorKey::LocalOllamaOld => "error-local-ollama-old",
        ErrorKey::ImageUnreadable => "error-image-unreadable",
        ErrorKey::ImageBusy => "error-image-busy",
        ErrorKey::ImageModelChanged => "error-image-model-changed",
        ErrorKey::ImageModelCantSee => "error-image-model-cant-see",
        ErrorKey::ImageUnavailable => "error-image-unavailable",
        ErrorKey::ImageStopped => "error-image-stopped",
        ErrorKey::ImageScreenOff => "error-image-screen-off",
        ErrorKey::NotRepeatable => "error-not-repeatable",
        ErrorKey::RenewalUnconfirmed => "error-renewal-unconfirmed",

        // Anthropic
        ErrorKey::AnthropicKeyRejected => "error-anthropic-key-rejected",
        ErrorKey::AnthropicKeyFormat => "error-anthropic-key-format",
        ErrorKey::AnthropicUnreachable => "error-anthropic-unreachable",
        ErrorKey::AnthropicRateLimited => "error-anthropic-rate-limited",
        ErrorKey::AnthropicCredit => "error-anthropic-credit",
        ErrorKey::AnthropicAnswerLimit => "error-anthropic-answer-limit",
        ErrorKey::AnthropicRetention => "error-anthropic-retention",
        ErrorKey::AnthropicSpendLimit => Text::PeekAnthropicSpendLimit.id(),
        ErrorKey::AnthropicBilling => Text::PeekAnthropicBilling.id(),
        ErrorKey::AnthropicPermission => Text::PeekAnthropicPermission.id(),
        ErrorKey::AnthropicTooLarge => Text::PeekAnthropicTooLarge.id(),
        ErrorKey::AnthropicInvalid => Text::PeekAnthropicInvalid.id(),
        ErrorKey::AnthropicBusy => Text::PeekAnthropicBusy.id(),

        // Claude Code
        ErrorKey::ClaudeCodeNotFound => "error-claude-code-not-found",
        ErrorKey::ClaudeCodeUnsupported => "error-claude-code-unsupported",
        ErrorKey::ClaudeCodeSignedOut => "error-claude-code-signed-out",
        ErrorKey::ClaudeCodeFailed => "error-claude-code-failed",
        ErrorKey::ClaudeCodeBudget => "error-claude-code-budget",
        ErrorKey::ClaudeCodeCleanupPending => "error-claude-code-cleanup-pending",
        ErrorKey::ClaudeCodeUnavailable => "error-claude-code-unavailable",
        ErrorKey::ClaudeCodeBusy => "error-claude-code-busy",
        ErrorKey::ClaudeCodeDrawAsText => "error-claude-code-draw-as-text",
        ErrorKey::ClaudeCodeBilling => Text::PeekClaudeCodeBilling.id(),
        ErrorKey::ClaudeCodeAuth => Text::PeekClaudeCodeAuth.id(),
        ErrorKey::ClaudeCodeAccess => Text::PeekClaudeCodeAccess.id(),
        ErrorKey::ClaudeCodeRateLimited => Text::PeekClaudeCodeRateLimited.id(),
        ErrorKey::ClaudeCodeInvalid => Text::PeekClaudeCodeInvalid.id(),
        ErrorKey::ClaudeCodeOverloaded => Text::PeekClaudeCodeOverloaded.id(),

        // Voice
        ErrorKey::VoiceNoSpace => "error-voice-no-space",
        ErrorKey::VoiceDownload => "error-voice-download",
        ErrorKey::VoiceCorrupt => "error-voice-corrupt",
        ErrorKey::VoiceStorage => "error-voice-storage",
        ErrorKey::VoiceLoad => "error-voice-load",
        ErrorKey::VoiceRuntimeMissing => "error-voice-runtime-missing",
        ErrorKey::VoiceUnavailable => "error-voice-unavailable",
        ErrorKey::VoiceModelPath => "error-voice-model-path",
        ErrorKey::HoldToTalkOff => "hold-disabled",
        ErrorKey::GitHubUnavailable => "github-unavailable",
        ErrorKey::DrawingReplacementFailed => "error-drawing-replacement-failed",
        ErrorKey::DrawingNotReturned => "error-drawing-not-returned",
        ErrorKey::ScreenUnavailable => "error-screen-unavailable",
        ErrorKey::ScreenPictureStopped => "error-screen-picture-stopped",
        ErrorKey::ScreenConnectionChanged => "error-screen-connection-changed",
        ErrorKey::ScreenDisplayChanged => "error-screen-display-changed",
        ErrorKey::ScreenMirrored => "error-screen-mirrored",
        ErrorKey::ScreenNotPermitted => "error-screen-not-permitted",
        ErrorKey::ConnectionNeeded => "error-connection-needed",
        ErrorKey::LiveBudgetSpent => "error-live-budget-spent",
    }
}

#[cfg(test)]
mod tests {
    use super::{Strings, Text, error_id};
    use fluent_bundle::{FluentBundle, FluentResource};
    use kumochi_protocol::message::{
        ConnectionKind, ErrorArg, ErrorKey, HelpError, MAX_HELP_CHARS, ModelName, ModelSlug,
        NoticeRevision, ScreenHolds, ScreenOff, ShortcutChord, UserError,
    };

    /// Every hold notice and speech input status has a peek ending, so a new one can't fall to
    /// Dropped unseen. Mutation: give a hold notice no ending.
    #[test]
    fn every_hold_notice_has_an_ending() {
        let speech = [
            Text::VoiceStatusUnknown,
            Text::VoiceNotInstalled,
            Text::VoiceVerifying,
            Text::VoiceDownloading,
            Text::VoiceLoading,
            Text::VoiceReady,
            Text::VoiceUnloaded,
            Text::VoiceRestartRequired,
            Text::VoiceInstalledFailed,
            Text::VoiceNotInstalledFailed,
        ];
        let notices = Text::ALL.into_iter().filter(|text| {
            text.id().starts_with("hold-") && !text.id().starts_with("hold-to-talk")
        });
        let missing: Vec<_> = notices
            .chain(speech)
            .filter(|&text| crate::voice::owner::ending(text).is_none())
            .collect();
        assert_eq!(missing, []);
    }

    /// Each platform's keyboard: the default chord's keycaps, a three-key chord's keycaps, the
    /// default's words and the three-key chord's sided name.
    const MAC: ([&str; 2], [&str; 3], &str, &str) = (
        ["Control", "Command"],
        ["Right Control", "Command", "F9"],
        "Control + Command",
        "Right Control + Left Command + F9",
    );
    const PC: ([&str; 2], [&str; 3], &str, &str) = (
        ["Ctrl", "Alt"],
        ["Right Ctrl", "Win", "F9"],
        "Ctrl + Alt",
        "Right Ctrl + Left Windows + F9",
    );
    const KEYS: ([&str; 2], [&str; 3], &str, &str) =
        if cfg!(target_os = "macos") { MAC } else { PC };

    #[test]
    fn keycaps_name_each_key_of_a_chord_and_the_talk_line_joins_them() {
        let strings = Strings::english();
        let three = ShortcutChord::new(2 | 64, Some(9)).unwrap();
        let (default, caps, words, name) = KEYS;
        assert_eq!(strings.keycaps(crate::input::shortcut::DEFAULT), default);
        assert_eq!(strings.keycaps(three), caps);
        assert_eq!(
            strings.with_keys(Text::MessageTalkKeys, crate::input::shortcut::DEFAULT),
            format!("Hold {words} to speak")
        );
        assert_eq!(strings.shortcut_name(three), name);
    }

    #[test]
    fn the_greeting_howto_names_the_chord_it_is_given() {
        let strings = Strings::english();
        let three = ShortcutChord::new(2 | 64, Some(9)).unwrap();
        let (_, caps, words, _) = KEYS;
        assert_eq!(
            strings.with_keys(Text::ChatGreetingHowto, crate::input::shortcut::DEFAULT),
            format!("Type below, or hold {words} to speak")
        );
        assert_eq!(
            strings.with_keys(Text::ChatGreetingHowto, three),
            format!("Type below, or hold {} to speak", caps.join(" + "))
        );
    }

    #[test]
    fn model_paths_explain_the_local_folder_requirement_without_a_path() {
        let strings = Strings::english();
        assert_eq!(
            strings.error(&ErrorKey::VoiceModelPath.into()),
            "The speech model folder goes through a link or network location, or has unsafe permissions. Use an ordinary local folder."
        );
    }

    #[test]
    fn a_voice_model_line_rounds_its_size_to_whole_megabytes() {
        let strings = Strings::english();
        let line =
            |bytes| strings.voice_model_line(Text::VoiceSpeechToText, Text::VoiceReady, bytes);
        assert_eq!(
            line(669_500_000),
            "Speech to text · Installed · ready · 670 MB"
        );
        assert_eq!(
            line(669_499_999),
            "Speech to text · Installed · ready · 669 MB"
        );
        assert_eq!(line(0), "Speech to text · Installed · ready · 0 MB");
        assert_eq!(
            strings.voice_model_line(Text::VoiceJuniperVoice, Text::VoiceNotInstalled, 65_000_000),
            "Juniper’s voice · Not installed · 65 MB"
        );
    }

    #[test]
    fn the_taskbar_label_uses_the_product_name() {
        assert_eq!(
            Strings::english().taskbar(),
            format!(
                "Also show {} in the taskbar",
                kumochi_protocol::constants::DISPLAY_NAME
            )
        );
    }

    #[test]
    fn the_screen_access_texts_name_the_product() {
        let strings = Strings::english();
        let app = kumochi_protocol::constants::DISPLAY_NAME;
        assert_eq!(
            strings.with_app(Text::ScreenAccessPending),
            format!(
                "macOS asks only once each time {app} opens, so turn on {app} in Screen Recording settings instead. Screen capture stays off until you do. If access still doesn't show after you allow it, quit and reopen {app}."
            )
        );
    }

    #[test]
    fn unreadable_settings_tell_what_to_tick_on_the_next_try() {
        let app = kumochi_protocol::constants::DISPLAY_NAME;
        assert_eq!(
            Strings::english().with_app(Text::EraseSettingsUnreadable),
            format!(
                "{app} couldn’t read this profile’s settings, so it can’t tell which voice models to keep. Nothing was deleted. Reopen {app}, then delete again with “Also remove downloaded voice models” ticked."
            )
        );
    }

    #[test]
    fn a_too_old_profile_is_told_to_start_fresh() {
        let app = kumochi_protocol::constants::DISPLAY_NAME;
        assert_eq!(
            Strings::english().with_app(Text::EraseTooOld),
            format!(
                "This profile was made by an older version of {app} and can't be erased, so nothing was deleted. Start a fresh profile instead."
            )
        );
    }

    #[test]
    fn the_erase_consent_names_the_assistant_and_the_product() {
        let app = kumochi_protocol::constants::DISPLAY_NAME;
        let strings = Strings::english();
        assert_eq!(
            strings.with_names(Text::EraseScopeHistory, "Mochi"),
            "Mochi’s chat, every task, and all their messages and drawings"
        );
        assert_eq!(
            strings.with_names(Text::ClearChatTitle, "Mochi"),
            "Clear Mochi’s chat"
        );
        assert_eq!(
            strings.with_app(Text::EraseWarning),
            format!(
                "This can’t be undone. Deletion can continue offline. You won’t be able to use this profile again until deletion finishes. {app} will restart. If it doesn’t reopen, open it again."
            )
        );
        assert_eq!(
            strings.get(Text::EraseModelsChoice),
            "Also remove downloaded voice models",
            "no size: installed models vary"
        );
    }

    #[test]
    fn a_complete_erase_counts_the_other_profiles_sign_ins_it_left() {
        let app = kumochi_protocol::constants::DISPLAY_NAME;
        let strings = Strings::english();
        let store = strings.get(crate::platform::credential::STORE_NAME);
        assert_eq!(
            strings.erase_others_left(1),
            format!(
                "1 other {app} sign-in entry was left in {store}. This profile didn't create it, so it wasn't touched. It may belong to another copy of {app} or an earlier install."
            )
        );
        assert_eq!(
            strings.erase_others_left(7),
            format!(
                "7 other {app} sign-in entries were left in {store}. This profile didn't create them, so they weren't touched. They may belong to another copy of {app} or an earlier install."
            )
        );
    }

    #[test]
    fn onboarding_splits_the_shortcut_at_its_keys() {
        assert_eq!(
            Strings::english().onboarding_shortcut("Kumo"),
            [
                "Double-tap".to_owned(),
                "to chat with Kumo".to_owned(),
                "Try it now: two quick presses of both keys open a typing box under the dock."
                    .to_owned()
            ]
        );
    }

    #[test]
    fn onboarding_splits_the_welcome_at_the_name_and_fills_in_the_names() {
        let strings = Strings::english();
        assert_eq!(
            strings.onboarding_welcome(),
            ("Hi, I'm".to_owned(), String::new())
        );
        assert_eq!(
            strings.onboarding_title(),
            format!("Welcome to {}", kumochi_protocol::constants::DISPLAY_NAME)
        );
        assert_eq!(
            strings.onboarding_user("Mochi"),
            [
                "What should Mochi call you?".to_owned(),
                "Optional. It's sent to the model you chat with, so Mochi can use it.".to_owned()
            ]
        );
    }

    /// Both keyboards name the same modifier bits, each with a keycap and a sided name in the
    /// catalog; a PC's names are the ones Windows always showed.
    #[test]
    fn both_keyboards_name_every_chord_modifier() {
        use crate::platform::{KeyNames, MAC_KEYS, PC_KEYS};

        let strings = Strings::english();
        let named = |keys: KeyNames| {
            keys.map(|(bit, keycap, sided)| (bit, strings.get(keycap), strings.get(sided)))
        };
        let expected = |names: [(u8, &str, &str); 7]| {
            names.map(|(bit, keycap, sided)| (bit, keycap.to_owned(), sided.to_owned()))
        };
        assert_eq!(
            named(PC_KEYS),
            expected([
                (1, "Ctrl", "Left Ctrl"),
                (2, "Right Ctrl", "Right Ctrl"),
                (4, "Alt", "Left Alt"),
                (16, "Shift", "Left Shift"),
                (32, "Right Shift", "Right Shift"),
                (64, "Win", "Left Windows"),
                (128, "Right Win", "Right Windows"),
            ])
        );
        assert_eq!(
            named(MAC_KEYS),
            expected([
                (1, "Control", "Left Control"),
                (2, "Right Control", "Right Control"),
                (4, "Option", "Left Option"),
                (16, "Shift", "Left Shift"),
                (32, "Right Shift", "Right Shift"),
                (64, "Command", "Left Command"),
                (128, "Right Command", "Right Command"),
            ])
        );
    }

    #[test]
    fn the_peek_s_keyboard_hints_name_the_platform_s_tray_menu() {
        let app = kumochi_protocol::constants::DISPLAY_NAME;
        let tray = if cfg!(windows) {
            "the notification area menu".to_owned()
        } else if cfg!(target_os = "macos") {
            format!("the {app} menu in the menu bar")
        } else {
            format!("the {app} tray menu")
        };
        let strings = Strings::english();
        assert_eq!(
            strings.with_app(Text::PeekKeyboardOpen),
            format!("Double-tap the shortcut, or choose Open {app} in {tray}.")
        );
        assert_eq!(
            strings.with_app(Text::PeekMenuOpen),
            format!("Choose Open {app} in {tray}.")
        );
        assert_eq!(
            strings.get(Text::PeekKeyboardRetry),
            format!("Choose Retry in {tray}.")
        );
        assert_eq!(
            strings.get(Text::PeekKeyboardEscape),
            format!("Choose Stop or Clear in {tray}.")
        );
        assert_eq!(
            strings.get(Text::PeekSpeakingEscape),
            "Speaking \u{b7} Esc to stop"
        );
    }

    #[test]
    fn a_full_store_says_where_to_make_room_and_to_choose_retry() {
        let strings = Strings::english();
        let store = strings.get(crate::platform::credential::STORE_NAME);
        assert_eq!(
            strings.get(Text::StoreFull),
            format!("No room in {store}. Clear entries, then choose Retry.")
        );
        assert_eq!(
            strings.get(Text::PeekStoreFull),
            format!("No room in {store}.")
        );
        assert_eq!(
            strings.get(Text::AccountCleanupRefusedHelp),
            format!(
                "The app stopped using this account, but {store} refused part of the sign-out. Retry tries again now; the app also retries at each start."
            )
        );
    }

    #[test]
    fn help_strings_name_the_assistant_and_the_bound() {
        let strings = Strings::english();
        assert_eq!(
            strings.with_names(Text::SettingsHelpInstructions, "Momo"),
            "How Momo should help"
        );
        assert_eq!(
            strings.with_names(Text::AppearanceWidthHelp, "Momo"),
            "How wide Momo opens from the bar"
        );
        assert_eq!(
            strings.with_names(Text::SettingsHelpInstructionsHint, "Momo"),
            "Anything you want Momo to keep in mind, like a language or a tone. Chat requests only."
        );
        assert_eq!(
            strings.help_count(3, MAX_HELP_CHARS),
            format!("3 of {MAX_HELP_CHARS} characters")
        );
        assert_eq!(
            strings.help_error(HelpError::TooLong),
            format!("Use {MAX_HELP_CHARS} characters or fewer.")
        );
        assert_eq!(
            strings.help_error(HelpError::Control),
            "Use plain text, without control characters."
        );
    }

    #[test]
    fn each_text_has_a_distinct_catalog_id() {
        let mut entries = std::collections::HashMap::new();
        for text in Text::ALL {
            let id = text.id();
            assert_eq!(entries.insert(id, text), None, "{text:?} shares {id}");
        }
    }

    #[test]
    fn every_text_is_in_the_catalog() {
        let strings = Strings::english();
        for text in Text::ALL {
            let shown = strings.get(text);
            assert_ne!(shown, text.id(), "{text:?} fell back to its id");
            assert!(!shown.trim().is_empty(), "{text:?} has no visible text");
        }
    }

    #[test]
    fn cancellation_scope_is_available_in_the_buttons_accessible_name() {
        let strings = Strings::english();
        assert_eq!(
            strings.error(&ErrorKey::VoiceLoad.into()),
            "Voice couldn't start."
        );
        assert_eq!(
            strings.get(Text::VoiceCancelHelp),
            "Applies to pending setup for all voice features. Some loading or finishing work cannot be stopped. Installed files are kept."
        );
        assert_eq!(
            strings.get(Text::VoiceCancelAccessible),
            "Cancel voice setup. Applies to pending setup for all voice features. Some loading or finishing work cannot be stopped. Installed files are kept."
        );
    }

    #[test]
    fn every_error_is_in_the_catalog() {
        let strings = Strings::english();
        for key in ErrorKey::ALL {
            let shown = strings.error(&key.into());
            assert_ne!(shown, error_id(key), "{key:?} fell back to its id");
            assert!(!shown.trim().is_empty(), "{key:?} has no visible text");
        }
    }

    #[test]
    fn backlog_notices_use_the_short_recovery_lead() {
        assert_eq!(
            Strings::english().error(&UserError::from(ErrorKey::RevocationBacklog)),
            "Still ending earlier ChatGPT sessions. A new sign-in can't start yet."
        );
    }

    #[test]
    fn an_error_fills_in_each_argument_by_name() {
        let id = error_id(ErrorKey::SettingsRefused);
        let ftl = format!("{id} = Wait {{ $seconds }} s for {{ $count }} more\n");
        let resource = FluentResource::try_new(ftl).expect("the test message parses");
        let mut bundle = FluentBundle::new(vec!["en".parse().expect("valid")]);
        bundle.set_use_isolating(false);
        bundle.add_resource(resource).expect("one message");
        let strings = Strings {
            bundle,
            fallback: None,
            store: String::new(),
            tray: String::new(),
        };
        let error = UserError::new(
            ErrorKey::SettingsRefused,
            vec![ErrorArg::Count(3), ErrorArg::Seconds(30)],
            Vec::new(),
        )
        .expect("within the limits");
        assert_eq!(strings.error(&error), "Wait 30 s for 3 more");
    }

    #[test]
    fn a_spent_test_budget_says_so_rather_than_a_refusal() {
        let strings = Strings::english();
        let text = |key: ErrorKey| strings.error(&key.into());
        assert_eq!(
            text(ErrorKey::LiveBudgetSpent),
            "The test request budget for this session is used up. Relaunch to reset it."
        );
        assert_eq!(
            text(ErrorKey::ClaudeCodeBudget),
            "The Claude Code test request limit for this session is used up. Relaunch to reset it."
        );
        assert_eq!(
            text(ErrorKey::RequestRefused),
            "That request couldn't be accepted. Trying again won't help."
        );
    }

    #[test]
    fn the_screen_lines_say_what_happened_without_claiming_more() {
        let strings = Strings::english();
        let text = |key: ErrorKey| strings.error(&key.into());
        assert_eq!(
            text(ErrorKey::ScreenUnavailable),
            "The screen is no longer available, so this turn was stopped."
        );
        assert_eq!(
            text(ErrorKey::ScreenPictureStopped),
            "Kumochi can no longer confirm that this model can receive screenshots, so it stopped this answer. The screenshot may already have reached the model."
        );
        assert_eq!(
            text(ErrorKey::ScreenConnectionChanged),
            "Claude Code's connection changed during this answer, so it was stopped. The screenshot may already have reached the model."
        );
        assert_eq!(
            text(ErrorKey::ScreenDisplayChanged),
            "Your screen couldn't be included: the display changed. Nothing was sent."
        );
        assert_eq!(
            text(ErrorKey::ScreenMirrored),
            "Your screen couldn't be included: screenshots don't work on a mirrored display yet. Nothing was sent."
        );
        assert_eq!(
            text(ErrorKey::ScreenNotPermitted),
            "Your screen couldn't be included: macOS didn't allow the screenshot. Nothing was sent."
        );
    }

    /// The message box's reasons that name a permission; the reopen line names the product.
    #[test]
    fn the_box_says_which_permission_its_screen_waits_on() {
        let strings = Strings::english();
        assert_eq!(
            strings.get(Text::TypedScreenRecording),
            "Your screen can't be included until you allow Screen Recording in Settings."
        );
        assert_eq!(
            strings.get(Text::TypedScreenKeys),
            "Your screen can't be included until you allow Input Monitoring in Settings."
        );
        assert_eq!(
            strings.get(Text::TypedScreenReopen),
            format!(
                "Your screen can't be included until you quit and reopen {}.",
                kumochi_protocol::constants::DISPLAY_NAME
            )
        );
    }

    #[test]
    fn each_screen_class_has_its_line_and_the_model_lines_name_the_model() {
        use kumochi_protocol::message::{HeldScreen, ScreenClass};
        let strings = Strings::english();
        for (class, reason) in [
            (ScreenClass::NotReady, "the screen wasn't ready"),
            (ScreenClass::NothingThere, "nothing under the pointer"),
            (ScreenClass::CantShare, "that window can't be shared"),
            (
                ScreenClass::Unreadable,
                "something is drawn over the window under your pointer, so I couldn't tell which one you meant",
            ),
            (ScreenClass::TooLarge, "the window image was too large"),
            (ScreenClass::Changed, "the window changed"),
            (
                ScreenClass::ModelCantSee,
                "screen sharing isn't available with this model",
            ),
            (
                ScreenClass::Mirrored,
                "screenshots don't work on a mirrored display yet",
            ),
            (
                ScreenClass::NotPermitted,
                &format!(
                    "{} isn't allowed to record the screen",
                    kumochi_protocol::constants::DISPLAY_NAME
                ),
            ),
        ] {
            assert_eq!(
                strings.get(Text::screen_not_included(class)),
                format!("Screen not included: {reason}"),
            );
        }
        assert_eq!(
            strings.get(Text::ScreenNoteCant),
            "Hold to talk can't include a screenshot right now."
        );
        assert_eq!(
            strings.with_model(Text::ScreenNoteCan, "GPT-5.5"),
            "At this point, holding to talk could send a screenshot to GPT-5.5."
        );
        // A hold that sends the screen at release: its own word for a display that changed, and
        // the Privacy tab's row.
        assert_eq!(
            strings.get(Text::ShowScreenChanged),
            "Screen not included: the display changed"
        );
        assert_eq!(
            strings.show_screen("Nuage {青}"),
            "Nuage {青} can see what you see"
        );
        // A held turn's history says one thing: why no picture was included, as a line, or
        // which picture was taken, on its icon.
        let app = kumochi_protocol::constants::DISPLAY_NAME;
        for (screen, line, icon) in [
            (
                HeldScreen::Attached,
                None,
                Some(format!(
                    "A screenshot of the window under your pointer may have been sent with this message. {app} does not save the image in chat history."
                )),
            ),
            (
                HeldScreen::Screen,
                None,
                Some(format!(
                    "A screenshot of your screen may have been sent with this message. {app} does not save the image in chat history."
                )),
            ),
            // A stored turn doesn't say which flow it came from, so these two read true of both.
            (
                HeldScreen::NotIncluded(ScreenClass::Changed),
                Some("Screen not included: it changed while the screenshot was being taken"),
                None,
            ),
            (
                HeldScreen::NotIncluded(ScreenClass::TooLarge),
                Some("Screen not included: the screenshot was too large"),
                None,
            ),
            (
                HeldScreen::NotIncluded(ScreenClass::NotReady),
                Some("Screen not included: the screen wasn't ready"),
                None,
            ),
            (
                HeldScreen::Withdrawn,
                Some("Screen not included: you turned screen sharing off"),
                None,
            ),
            // No request carried it, so there is no picture to speak of.
            (HeldScreen::Unsent, None, None),
        ] {
            let shown = Text::held_screen(screen).map(|text| strings.get(text));
            assert_eq!(shown.as_deref(), line, "{screen:?}");
            assert_eq!(strings.pictured(screen), icon, "{screen:?}");
        }
    }

    /// Claude Code's own words only while the offer goes to it; any other offer, a closed one or
    /// none keeps the general promise.
    #[test]
    fn the_privacy_help_follows_the_offers_route() {
        let strings = Strings::english();
        let app = kumochi_protocol::constants::DISPLAY_NAME;
        let general = format!(
            "When you let go of the shortcut, {app} sends one screenshot of the screen your pointer is on, as it is, with your words to the model you're using. It sends it nowhere else and keeps no copy once the answer is done."
        );
        let offer = |connection| ScreenHolds::On {
            model: ModelName::new("Fixture model").expect("valid"),
            connection,
            slug: ModelSlug::new("fixture").expect("valid"),
            revision: NoticeRevision::FIRST,
        };
        for (offered, help) in [
            (None, &general),
            (Some(offer(ConnectionKind::ChatGpt)), &general),
            (Some(offer(ConnectionKind::AnthropicKey)), &general),
            (Some(ScreenHolds::Off(ScreenOff::TurnedOff)), &general),
            (
                Some(offer(ConnectionKind::ClaudeCode)),
                &format!(
                    "{app} passes the picture to Claude Code on standard input, not on the command line, and does not save the image in chat history. It gives each question a private temporary folder and tries to remove it after the process stops. Cleanup can be delayed or fail. {app} cannot guarantee what copies Claude Code or its provider retains."
                ),
            ),
        ] {
            let text = Text::show_screen_help(offered.as_ref());
            assert_eq!(&strings.show_screen_help(text), help, "{offered:?}");
        }
    }

    #[test]
    fn names_and_task_context_have_no_isolation_marks() {
        let strings = Strings::english();
        let assistant = "Nuage {青}";
        let task = "誕生日 — {plans}";
        assert_eq!(strings.assistant(assistant), assistant);
        for (shown, name) in [
            (strings.back_to_kumo(assistant), assistant),
            (strings.focus(task), task),
        ] {
            assert_eq!(shown.matches(name).count(), 1, "{shown:?}");
            assert!(
                !shown.contains(['\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}']),
                "{shown:?}"
            );
        }
    }

    #[test]
    fn the_deletion_note_never_names_the_task_and_the_dialog_says_names_stay() {
        let strings = Strings::english();
        assert_eq!(strings.get(Text::ThreadDeleted), "You deleted a task.");
        assert_eq!(
            strings.delete_body("Cloud"),
            "This removes the task and its drawings from Kumochi. Old copies may stay on this \
             computer until cleanup can run. It can't remove issues you already filed on GitHub, \
             or what your model provider keeps under its own terms. Cloud keeps a note that a \
             task was deleted. Anything already in Cloud's conversation stays, including names \
             it used."
        );
    }

    #[test]
    fn the_clear_confirmation_says_old_copies_may_stay() {
        assert_eq!(
            Strings::english().with_names(Text::ClearChatHelp, "Kumo"),
            "Deletes every message in Kumo’s chat. Tasks stay. Old copies may stay on this \
             computer until cleanup can run."
        );
    }

    #[test]
    fn issue_history_fills_the_title_without_interpreting_it() {
        let title = "Fix {layout} — 窓";
        let shown = Strings::english().issue_title(title);
        assert_eq!(shown.matches(title).count(), 1, "{shown:?}");
    }

    #[test]
    fn chat_accessible_name_keeps_the_message_literal() {
        assert_eq!(
            Strings::english().chat_message("Mochi", "Hello, { $speaker }.\n**窓**"),
            "Mochi: Hello, { $speaker }.\n**窓**"
        );
    }

    #[test]
    fn the_frame_rate_shows_its_fraction() {
        let strings = Strings::english();
        for (fps, expected) in [(72.0, "72"), (28.8, "28.8"), (170.0 / 3.0, "56.7")] {
            let shown = strings.frame_rate(fps);
            let numbers: Vec<_> = shown
                .split(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '-'))
                .map(|word| word.trim_end_matches('.'))
                .filter(|word| word.bytes().any(|byte| byte.is_ascii_digit()))
                .collect();
            assert_eq!(numbers, [expected], "{shown:?}");
        }
    }
}

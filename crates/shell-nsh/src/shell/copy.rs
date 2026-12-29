//! The two lines on the peek, projected from the same task and session as the character.

use std::borrow::Cow;
use std::fmt;

use kumochi_protocol::message::{ErrorKey, ModelName, PartState, ShortcutChord, WorkingTask};
use kumochi_shell_core::escape::Escape;
use kumochi_shell_core::input::shortcut;
use kumochi_shell_core::link::{Refusal, RefusedFolder};
use kumochi_shell_core::presence::geometry::peek::Action;
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::settings::Error;
use kumochi_shell_core::strings::{Strings, Text};
use kumochi_shell_core::voice::reply::Written;

use super::peek::Peek;
use super::reply::Answered;
use super::{KeysLoss, KeysRole, KeysState, LinkState, Offer, Session, Settings};
use crate::words::with_catalog;

#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of one card, each read by a different part of it"
)]
pub(crate) struct PeekCopy {
    pub status: Text,
    pub first: String,
    /// Line one is a hold's reply, being written over two lines, and how much of it is.
    pub reply: Option<Written>,
    /// While Kumo still has some of the reply to speak: the state, which takes its place on a card
    /// with no room for both.
    pub state: Option<String>,
    pub state_end: Option<usize>,
    /// At rest, the shortcut hint that takes the state's place.
    pub hint: Option<Hint>,
    pub second: String,
    /// The second line is a sentence that takes two lines.
    pub notice: bool,
    /// The second line says Kumo is speaking the reply over it.
    pub speaking: bool,
    /// The glance row's word says voice is on, so it gets its dot.
    pub dot: bool,
    pub model: String,
    /// The second line is this button.
    pub action: Option<Action>,
    pub destructive: bool,
    /// The peek isn't asked to be open: a card still closing keeps the words it had.
    pub closing: bool,
}

/// The shortcut hint's words around its keycaps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hint {
    pub before: String,
    pub keys: Vec<String>,
    /// What stands between two keycaps.
    pub join: String,
    pub after: String,
}

impl Hint {
    /// The line as one sentence, for screen readers.
    pub(crate) fn sentence(&self) -> String {
        let keys = self.keys.join(&format!(" {} ", self.join));
        [self.before.clone(), keys, self.after.clone()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl fmt::Debug for PeekCopy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeekCopy")
            .field("action", &self.action)
            .field("destructive", &self.destructive)
            .finish_non_exhaustive()
    }
}

impl Default for PeekCopy {
    fn default() -> Self {
        Key::mood(Mood::Offline).render()
    }
}

impl PeekCopy {
    /// Whether a failure's sentence has the card to itself, with no second line under it.
    pub(crate) fn failed_alone(&self) -> bool {
        self.destructive && self.second.is_empty()
    }

    /// The card with the state in the place of a reply still being spoken.
    pub(crate) fn state_alone(&self) -> Option<Self> {
        self.state.clone().map(|first| Self {
            first,
            reply: None,
            ..self.clone()
        })
    }

    pub(crate) fn first_parts(&self) -> (&str, &str) {
        self.state_end
            .and_then(|end| self.first.split_at_checked(end))
            .unwrap_or((&self.first, ""))
    }

    /// Whether the second line stands on its own: under a hint, the hint's column carries it.
    pub(crate) fn glance(&self) -> bool {
        self.hint.is_none()
            && (self.reply.is_none() || self.action.is_some())
            && (!self.second.is_empty() || !self.model.is_empty())
    }

    pub(crate) fn preset(mood: Mood) -> Self {
        with_catalog(|words| {
            let task = words.get(Text::PeekExampleTask);
            let model = words.get(Text::PeekExampleModel);
            let glance = if mood == Mood::Offline {
                Glance::default()
            } else {
                Glance {
                    voice: Some(if mood == Mood::Quiet {
                        Text::PeekVoiceOff
                    } else {
                        Text::PeekVoiceConfigured
                    }),
                    model: &model,
                    ..Glance::default()
                }
            };
            Key::project(
                mood,
                Some(&task),
                Some(ErrorKey::AnthropicCredit),
                glance,
                LinkState::Connected,
                None,
                KeysRole::default(),
                Offer::None,
                None,
                None,
            )
            .render()
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Glance<'a> {
    /// The chord the hint names; none while none can be heard.
    chord: Option<ShortcutChord>,
    voice: Option<Text>,
    model: &'a str,
    unsaved: bool,
}

impl Default for Glance<'_> {
    fn default() -> Self {
        Self {
            chord: Some(shortcut::DEFAULT),
            voice: None,
            model: "",
            unsaved: false,
        }
    }
}

impl<'a> Glance<'a> {
    pub(super) fn read(session: Option<&Session>, prefs: &'a Settings) -> Self {
        let unread = Self {
            chord: prefs.shortcut.named(),
            unsaved: prefs.dock_notice() == Some(Text::SettingsNotSaved)
                || matches!(prefs.help_error(), Some(Error::Help(_) | Error::Offline)),
            ..Self::default()
        };
        let Some(generation) = session.filter(|pair| pair.open()).map(Session::generation) else {
            return unread;
        };
        let Some(view) = prefs
            .view()
            .filter(|_| prefs.view_generation() == Some(generation))
        else {
            return unread;
        };
        let voice = if view.hold_to_talk {
            prefs.speech_input(generation).map(|part| match part {
                PartState::NotInstalled => Text::PeekVoiceNotInstalled,
                PartState::Ready | PartState::Unloaded => Text::PeekVoiceConfigured,
                PartState::Verifying => Text::VoiceVerifying,
                PartState::Downloading { .. } => Text::VoiceDownloading,
                PartState::Loading => Text::VoiceLoading,
                PartState::Failed { .. } | PartState::Unavailable => Text::PeekVoiceUnavailable,
            })
        } else {
            Some(Text::PeekVoiceOff)
        };
        Self {
            voice,
            model: prefs.default_model_name().map_or("", ModelName::as_str),
            ..unread
        }
    }

    pub(super) fn voice_off(&self) -> bool {
        self.voice == Some(Text::PeekVoiceOff)
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Key<'a> {
    first: Text,
    /// A hold's unspoken reply, in the state's place.
    reply: Option<(Cow<'a, str>, Written)>,
    /// Kumo still has some of the reply to speak.
    unsaid: bool,
    hint: Option<(Text, ShortcutChord)>,
    second: Option<Text>,
    detail: Cow<'a, str>,
    /// The folder a refused data folder's line names.
    folder: Cow<'a, str>,
    model: Cow<'a, str>,
    action: Option<Action>,
    destructive: bool,
    /// A hold's warning: the working task it stops once sent, empty when unnamed.
    stops: Option<Cow<'a, str>>,
    closing: bool,
}

impl Default for Key<'_> {
    fn default() -> Self {
        Self::mood(Mood::Offline)
    }
}

impl fmt::Debug for Key<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Key")
            .field("first", &self.first)
            .field("second", &self.second)
            .finish_non_exhaustive()
    }
}

impl<'a> Key<'a> {
    fn mood(mood: Mood) -> Self {
        Self {
            first: mood.word(),
            reply: None,
            unsaid: false,
            hint: None,
            second: None,
            detail: Cow::Borrowed(""),
            folder: Cow::Borrowed(""),
            model: Cow::Borrowed(""),
            action: None,
            destructive: mood == Mood::Failed,
            stops: None,
            closing: false,
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "each fact the peek's copy is projected from, read once by the pump"
    )]
    pub(super) fn project(
        mood: Mood,
        notice: Option<&'a str>,
        cause: Option<ErrorKey>,
        glance: Glance<'a>,
        link: LinkState,
        reason: Option<Refusal>,
        keys: KeysRole,
        offer: Offer,
        hold: Option<Text>,
        working: Option<WorkingTask>,
    ) -> Self {
        let mut key = Self::mood(mood);
        if mood == Mood::Failed {
            key.first = match link {
                LinkState::StoreFull => Text::PeekStoreFull,
                LinkState::Busy => Text::PeekBusy,
                LinkState::Failed => failed_text(reason),
                _ => match cause {
                    Some(ErrorKey::SessionEnded | ErrorKey::SignInNeeded) => {
                        Text::PeekChatGptSignedOut
                    }
                    Some(ErrorKey::UsageLimit) => Text::PeekChatGptLimit,
                    Some(ErrorKey::AnthropicKeyRejected) => Text::PeekAnthropicKeyRejected,
                    Some(ErrorKey::AnthropicCredit) => Text::PeekAnthropicCredit,
                    Some(ErrorKey::ChatGptPlanOffline) => Text::PeekChatGptPlanOffline,
                    Some(ErrorKey::ChatGptUnsupported) => Text::PeekChatGptUnsupported,
                    Some(ErrorKey::ChatGptInvalid) => Text::PeekChatGptInvalid,
                    Some(ErrorKey::AnthropicSpendLimit) => Text::PeekAnthropicSpendLimit,
                    Some(ErrorKey::AnthropicBilling) => Text::PeekAnthropicBilling,
                    Some(ErrorKey::AnthropicPermission) => Text::PeekAnthropicPermission,
                    Some(ErrorKey::AnthropicTooLarge) => Text::PeekAnthropicTooLarge,
                    Some(ErrorKey::AnthropicInvalid) => Text::PeekAnthropicInvalid,
                    Some(ErrorKey::AnthropicBusy) => Text::PeekAnthropicBusy,
                    Some(ErrorKey::ClaudeCodeBilling) => Text::PeekClaudeCodeBilling,
                    Some(ErrorKey::ClaudeCodeAuth) => Text::PeekClaudeCodeAuth,
                    Some(ErrorKey::ClaudeCodeAccess) => Text::PeekClaudeCodeAccess,
                    Some(ErrorKey::ClaudeCodeRateLimited) => Text::PeekClaudeCodeRateLimited,
                    Some(ErrorKey::ClaudeCodeInvalid) => Text::PeekClaudeCodeInvalid,
                    Some(ErrorKey::ClaudeCodeOverloaded) => Text::PeekClaudeCodeOverloaded,
                    Some(ErrorKey::PlanUnavailable) => Text::PeekPlanUnavailable,
                    Some(ErrorKey::AccountMisconfigured) => Text::PeekAccountMisconfigured,
                    Some(ErrorKey::AnthropicRateLimited) => Text::PeekAnthropicRateLimited,
                    Some(ErrorKey::AnthropicRetention) => Text::PeekAnthropicRetention,
                    Some(ErrorKey::ClaudeCodeSignedOut) => Text::PeekClaudeSignedOut,
                    Some(ErrorKey::ModelUnavailable) => Text::PeekModelUnavailable,
                    Some(ErrorKey::ConnectionNeeded) => Text::PeekConnectionNeeded,
                    _ => Text::PeekReplyFailed,
                },
            };
            if let Some(text) = hold.filter(|_| {
                !matches!(
                    link,
                    LinkState::Failed | LinkState::StoreFull | LinkState::Busy
                )
            }) {
                key.first = text;
            }
            if matches!(
                key.first,
                Text::PeekChatGptSignedOut
                    | Text::PeekAnthropicKeyRejected
                    | Text::PeekClaudeSignedOut
                    | Text::PeekConnectionNeeded
            ) {
                key.second = Some(Text::PeekCheckConnections);
            } else if link.lead().retry
                && let Offer::Shown(id) = offer
            {
                key.second = Some(Text::Retry);
                key.action = Some(Action::Retry(id));
            }
        } else if let KeysState::Lost(loss) = keys.state {
            key.first = match loss {
                KeysLoss::NotGranted => Text::PeekShortcutNotGranted,
                KeysLoss::Failed => Text::PeekShortcutFailed,
            };
            key.second = Some(Text::PeekCheckShortcut);
            key.destructive = true;
        } else {
            if matches!(mood, Mood::NeedsYou | Mood::Done) {
                key.detail = Cow::Borrowed(notice.unwrap_or_default());
            }
            if working.is_some()
                && matches!(mood, Mood::Thinking | Mood::Working)
                && keys.current.is_some()
            {
                key.second = Some(Text::PeekTaskRunning);
            } else {
                key.second = glance.voice;
                key.model = Cow::Borrowed(glance.model);
            }
            if let Some(chord) = glance.chord
                && keys.heard()
                && matches!(mood, Mood::Ready | Mood::Quiet)
            {
                key.hint = Some((hint_line(glance.voice, chord), chord));
            }
        }
        key.glance_line(glance.unsaved.then_some(Text::SettingsNotSaved), None)
    }

    /// Esc's `control`, Stop or Clear, as the second line's button in place of the glance, a
    /// Retry link or the shortcut's check: plain Esc isn't held while a drawing is shown, so
    /// nothing else on screen can stop or clear it, and Retry stays in the tray. A speaking Kumo's
    /// state line says Esc stops it while plain Esc is `held`.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether plain Esc is held, which the pump reads from its Esc role"
    )]
    pub(super) fn escape(self, control: Option<(Escape, u64)>, held: bool) -> Self {
        if held && self.first == Text::KumoSpeaking {
            let second = (self.second).map(|word| match word {
                Text::KumoSpeaking => Text::PeekSpeakingEscape,
                word => word,
            });
            return Self {
                first: Text::PeekSpeakingEscape,
                second,
                ..self
            };
        }
        let word = match control {
            Some((Escape::Stop, _)) => Text::Stop,
            Some((Escape::Clear, _)) => Text::Clear,
            _ => return self,
        };
        Self {
            hint: None,
            second: Some(word),
            model: Cow::Borrowed(""),
            action: control.map(|(shown, pair)| Action::Escape(shown, pair)),
            ..self
        }
    }

    /// Shows a hold's reply, or the word it came to, in the state's place, and that state under it
    /// while Kumo speaks it. A new hold's warning takes the card back.
    pub(super) fn answer(self, answered: Option<&'a Answered>) -> Self {
        let word = answered.and_then(Answered::word);
        let reply = answered.and_then(Answered::words);
        let warned = self.destructive || self.second == Some(Text::PeekTaskRunning);
        if warned || (word.is_none() && reply.is_none()) {
            return self;
        }
        let speaking = self.first == Text::KumoSpeaking && answered.is_some_and(Answered::spoken);
        Self {
            first: word.unwrap_or(self.first),
            reply,
            unsaid: answered.is_some_and(Answered::unsaid),
            hint: None,
            second: speaking.then_some(self.first),
            detail: Cow::Borrowed(""),
            model: Cow::Borrowed(""),
            ..self
        }
    }

    /// Says which model on this computer answers, in place of the default's name.
    pub(super) fn answered_by(self, local: Option<&'a str>) -> Self {
        match local {
            Some(model) if !self.destructive => Self {
                hint: None,
                second: Some(Text::PeekLocalAnswering),
                model: Cow::Borrowed(model),
                ..self
            },
            _ => self,
        }
    }

    /// Puts `notice` on the second line, over two lines and without the hint, or else `line`.
    pub(super) fn glance_line(self, notice: Option<Text>, line: Option<Text>) -> Self {
        let line = notice.or(line);
        if line.is_none() || self.destructive || self.second == Some(Text::PeekTaskRunning) {
            return self;
        }
        Self {
            hint: if notice.is_some() { None } else { self.hint },
            second: line,
            model: Cow::Borrowed(""),
            ..self
        }
    }

    /// A hold that would stop `task` says so on the second line, in place of what it shows.
    pub(super) fn stops(self, task: Option<&'a str>) -> Self {
        match task {
            Some(task) => Self {
                reply: None,
                hint: None,
                second: None,
                model: Cow::Borrowed(""),
                action: None,
                stops: Some(Cow::Borrowed(task)),
                ..self
            },
            None => self,
        }
    }

    /// Says whether these words come while `peek` isn't asked to be open.
    pub(super) fn on(self, peek: Option<&Peek>) -> Self {
        Self {
            closing: peek.is_some_and(|peek| !peek.asks_open()),
            ..self
        }
    }

    pub(super) fn changed(mut self, previous: &mut Key<'static>) -> Option<PeekCopy> {
        // Words that stay as the peek closes need no telling.
        let closing = self.closing;
        self.closing &= previous.closing;
        if self == *previous {
            return None;
        }
        self.closing = closing;
        let copy = self.render();
        *previous = Key {
            reply: (self.reply).map(|(words, at)| (Cow::Owned(words.into_owned()), at)),
            detail: Cow::Owned(self.detail.into_owned()),
            folder: Cow::Owned(self.folder.into_owned()),
            model: Cow::Owned(self.model.into_owned()),
            stops: self.stops.map(|task| Cow::Owned(task.into_owned())),
            ..self
        };
        Some(copy)
    }

    pub(super) fn status_word(&self) -> Text {
        self.first
    }

    /// Whether the second line is `text`.
    pub(super) fn shows(&self, text: Text) -> bool {
        self.stops.is_none() && self.second == Some(text)
    }

    pub(super) fn is_failure(&self) -> bool {
        self.destructive
    }

    /// The status alone, without the task it may name: what a screen reader hears unasked.
    pub(super) fn status(&self) -> String {
        with_catalog(|words| self.status_in(words))
    }

    fn status_in(&self, words: &Strings) -> String {
        match self.first {
            Text::PeekShortcutFailed | Text::PeekShortcutNotGranted => words.with_app(self.first),
            Text::PeekFailedFolderRights | Text::PeekFailedFolderLink => {
                words.with_folder(self.first, &self.folder)
            }
            _ => words.get(self.first),
        }
    }

    /// A refused data folder's line names the folder its chain stops at, where that's known.
    pub(super) fn naming(mut self, folder: Option<&'a RefusedFolder>) -> Self {
        if self.first == Text::PeekFailedFolder
            && let Some(folder) = folder
        {
            self.first = if folder.link {
                Text::PeekFailedFolderLink
            } else {
                Text::PeekFailedFolderRights
            };
            self.folder = Cow::Borrowed(&folder.path);
        }
        self
    }

    fn render(&self) -> PeekCopy {
        with_catalog(|words| {
            let local = self.second == Some(Text::PeekLocalAnswering);
            let mut first = self.status_in(words);
            let state_end = if self.detail.is_empty() {
                None
            } else {
                let sentence = words.peek_pair(&first, &self.detail);
                let end = sentence.starts_with(&first).then_some(first.len());
                first = sentence;
                end
            };
            if let Some((words, _)) = &self.reply {
                (**words).clone_into(&mut first);
            }
            let hint = self.hint.map(|(line, chord)| {
                let (before, after) = words.around_keys(line);
                Hint {
                    before,
                    keys: words.keycaps(chord),
                    join: words.get(Text::KeycapJoin),
                    after,
                }
            });
            PeekCopy {
                status: self.first,
                first,
                reply: (self.reply.as_ref()).map(|(_, written)| *written),
                state: self.unsaid.then(|| self.status_in(words)),
                state_end,
                hint,
                second: match self.stops.as_deref() {
                    Some("") => words.get(Text::PeekHoldStopsUnnamed),
                    Some(task) => words.with_task(Text::PeekHoldStops, task),
                    None if local => words.with_model(Text::PeekLocalAnswering, &self.model),
                    None => self.second.map_or_else(String::new, |word| words.get(word)),
                },
                notice: matches!(
                    self.second,
                    Some(
                        Text::SettingsNotSaved
                            | Text::DrawingReplacementFailed
                            | Text::DrawingNotReturned
                            | Text::SavedDrawingRejected
                            | Text::ScreenNotIncludedModel
                            | Text::ScreenNotIncludedNotReady
                            | Text::ScreenNotIncludedNothingThere
                            | Text::ScreenNotIncludedCantShare
                            | Text::ScreenNotIncludedPictureTooLarge
                            | Text::ScreenNotIncludedMirrored
                            | Text::ScreenNotIncludedTurnedOff
                            | Text::ShowScreenChanged
                    )
                ),
                speaking: matches!(
                    self.second,
                    Some(Text::KumoSpeaking | Text::PeekSpeakingEscape)
                ),
                dot: self.second == Some(Text::PeekVoiceConfigured),
                model: if local {
                    String::new()
                } else {
                    self.model.clone().into_owned()
                },
                action: self.action,
                destructive: self.destructive,
                closing: self.closing,
            }
        })
    }
}

/// Whether `word` is what the peek says of a link that stopped.
pub(super) fn link_failure(word: Text) -> bool {
    matches!(
        word,
        Text::Failed
            | Text::PeekFailedFolder
            | Text::PeekFailedFolderRights
            | Text::PeekFailedFolderLink
            | Text::PeekFailedStoreRetired
            | Text::PeekFailedEraseOwed
            | Text::PeekStoreFull
    )
}

/// Whether a failed link's `reason` has a recovery of its own to show.
pub(super) fn has_recovery(reason: Option<Refusal>) -> bool {
    failed_text(reason) != Text::Failed
}

/// What the peek says of a failed link, by its latest attempt's reason: a refusal with a recovery
/// of its own names it, and anything else is the plain failure.
fn failed_text(reason: Option<Refusal>) -> Text {
    match reason {
        Some(Refusal::FolderUntrusted) => Text::PeekFailedFolder,
        Some(Refusal::StoreRetired) => Text::PeekFailedStoreRetired,
        Some(Refusal::EraseOwed) => Text::PeekFailedEraseOwed,
        _ => Text::Failed,
    }
}

/// Both halves when voice is on and the keys are few; a longer shortcut drops the second half.
fn hint_line(voice: Option<Text>, chord: ShortcutChord) -> Text {
    let keys = chord.modifiers().count_ones() + u32::from(chord.function().is_some());
    match (voice == Some(Text::PeekVoiceConfigured), keys) {
        (false, _) => Text::PeekHintWrite,
        (true, ..=2) => Text::PeekHint,
        (true, _) => Text::PeekHintHold,
    }
}

#[cfg(test)]
mod tests {
    use crate::words::catalog;
    use std::time::{Instant, UNIX_EPOCH};

    use kumochi_protocol::message::{
        ConnectionKind, DataToShell, DockPosition, Effort, GestureId, Incarnation, ModelChoice,
        ModelInfo, ModelName, ModelSlug, Phase, RunId, TaskFact, TaskRun, TaskRunOutcome,
        TaskState, ThreadId, ThreadKind, ThreadRow, VoiceView,
    };

    use super::*;
    use crate::platform::shell::{
        KeyEffect, LinkEvent, LinkHandle, NativeEvent, Next, Owed, Pick, Shell,
        chat::pick::ModelShown, tests::settings_at,
    };
    use crate::platform::shortcut::names::{CTRL, SECOND, TALK};

    impl PeekCopy {
        /// What the peek shows for a hold refused with `text`, with everything a glance could add.
        pub(crate) fn refused_for_tests(text: Text) -> Self {
            Key::project(
                Mood::Failed,
                None,
                None,
                Glance {
                    voice: Some(Text::PeekVoiceConfigured),
                    model: "Example model",
                    ..Glance::default()
                },
                LinkState::Connected,
                None,
                KeysRole::default(),
                Offer::None,
                Some(text),
                None,
            )
            .render()
        }

        /// What the peek shows in `mood` with `notice` on its second line.
        pub(crate) fn notice_for_tests(mood: Mood, notice: Text) -> Self {
            Key::mood(mood).glance_line(Some(notice), None).render()
        }

        #[cfg(windows)]
        pub(crate) fn escape_for_tests(control: Escape) -> Self {
            Key::mood(Mood::Ready)
                .escape(Some((control, 1)), false)
                .render()
        }
    }

    /// A warned hold says what it stops on the second line, in place of Esc's control, and an
    /// unnamed task still warns. Mutation: render `second` without `stops`.
    #[test]
    fn a_warned_hold_names_the_task_it_stops_in_place_of_the_control() {
        let key = |task| {
            Key::mood(Mood::Listening)
                .escape(Some((Escape::Stop, 1)), false)
                .stops(task)
                .render()
        };
        let warned = key(Some("Pricing notes"));
        assert_eq!(
            (warned.second.as_str(), warned.action),
            ("Asking now stops Pricing notes · Esc cancels", None)
        );
        assert_eq!(
            key(Some("")).second,
            "Asking now stops the working task · Esc cancels"
        );
        let plain = key(None);
        assert_eq!(
            (plain.second.as_str(), plain.action),
            ("Stop", Some(Action::Escape(Escape::Stop, 1)))
        );
    }

    fn shell() -> Shell {
        let mut shell = Shell::new(LinkHandle::detached());
        shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        assert_lines(
            &mut shell,
            &format!("Double tap {TALK} to write"),
            "",
            None,
            false,
        );
        shell
    }

    fn lines(shell: &mut Shell) -> Option<PeekCopy> {
        let mut rows = shell.owed.drain(..).filter_map(|owed| match owed {
            Owed::Next(Next::PeekCopy(row)) => Some(row),
            _ => None,
        });
        let row = rows.next();
        assert_eq!(rows.next(), None);
        row
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the fixture checks the posted destructive flag"
    )]
    fn assert_lines(
        shell: &mut Shell,
        first: &str,
        second: &str,
        retry: Option<u64>,
        destructive: bool,
    ) -> PeekCopy {
        let row = lines(shell).expect("changed copy");
        let shown = row
            .hint
            .as_ref()
            .map_or_else(|| row.first.clone(), Hint::sentence);
        let voice = if row.dot {
            format!("● {}", row.second)
        } else {
            row.second.clone()
        };
        let glance = [voice.as_str(), row.model.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" | ");
        assert_eq!(
            (shown.as_str(), glance.as_str(), row.action, row.destructive),
            (first, second, retry.map(Action::Retry), destructive)
        );
        row
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the fixture sets the saved hold-to-talk flag"
    )]
    fn settings(generation: u64, model: &str, hold: bool) -> LinkEvent {
        let mut event = settings_at(generation, DockPosition::Center);
        let LinkEvent::Settings { view, .. } = &mut event else {
            unreachable!()
        };
        view.default_model = Some(ModelChoice {
            model: ModelSlug::new(model).unwrap(),
            effort: Effort::Low,
            connection: ConnectionKind::ChatGpt,
        });
        view.hold_to_talk = hold;
        event
    }

    /// A catalog on `generation` that lists each `[slug, name]`.
    fn listed(generation: u64, connection: ConnectionKind, models: &[[&str; 2]]) -> LinkEvent {
        let models = models.iter().map(|[slug, name]| ModelInfo {
            slug: ModelSlug::new(slug).unwrap(),
            display_name: ModelName::new(name).unwrap(),
            supported_efforts: kumochi_protocol::message::EffortSet::new([Effort::Low])
                .filter(|_| connection == ConnectionKind::ChatGpt),
        });
        LinkEvent::Data {
            generation,
            message: DataToShell::Models {
                connection,
                models: models.collect(),
                images: None,
            },
            bytes: 1,
        }
    }

    /// The glance names the default as Chat's button does, by its catalog's name, and says nothing
    /// until one lists it: a local model's slug is a tag of ours, not a name.
    /// Mutation: show the saved choice's slug.
    #[test]
    fn the_glance_names_the_model_as_chat_does_and_never_by_its_slug() {
        for (connection, slug, name) in [
            (
                ConnectionKind::LocalChat,
                "local-392cfd2d48d0aba4",
                "slow-model",
            ),
            (ConnectionKind::ChatGpt, "gpt-6-luna", "GPT-6 Luna"),
        ] {
            let mut shell = shell();
            let mut settings = settings(1, slug, true);
            let LinkEvent::Settings { view, .. } = &mut settings else {
                unreachable!()
            };
            view.default_model.as_mut().unwrap().connection = connection;
            shell.apply(settings);
            let model = |shell: &mut Shell| lines(shell).map(|copy| copy.model);
            assert_eq!(model(&mut shell), None, "nothing lists {slug} yet");
            shell.apply(listed(1, connection, &[[slug, name]]));
            assert_eq!(model(&mut shell).as_deref(), Some(name));
            let ModelShown::Model { name: chip, .. } = shell.settings_chip().model else {
                panic!("the chip names {slug}")
            };
            assert_eq!(chip, name);
            shell.apply(listed(1, connection, &[]));
            assert_eq!(model(&mut shell).as_deref(), Some(""));
        }
    }

    /// Mutation: say it whatever Kumo shows, or whether Esc is held or not.
    #[test]
    fn only_a_speaking_kumo_with_esc_held_says_esc_stops_it() {
        let line = |mood, held| Key::mood(mood).escape(None, held).render().first;
        let moods = [
            (Mood::Ready, "Ready"),
            (Mood::Listening, "Listening"),
            (Mood::Thinking, "Thinking"),
            (Mood::Working, "Working"),
            (Mood::Done, "Done"),
            (Mood::NeedsYou, "Needs you"),
            (Mood::Failed, "Something failed"),
            (Mood::Offline, "Offline"),
            (Mood::Quiet, "Quiet"),
        ];
        for (mood, word) in moods {
            assert_eq!(line(mood, true), word, "{mood:?}");
        }
        assert_eq!(line(Mood::Speaking, true), "Speaking · Esc to stop");
        assert_eq!(line(Mood::Speaking, false), "Speaking");
    }

    #[test]
    fn voice_and_default_are_shown_only_for_their_open_pair() {
        let mut shell = shell();
        let voice = |generation, speech_input| LinkEvent::Voice {
            generation,
            view: VoiceView {
                speech_input,
                spoken_replies: PartState::Ready,
                multilingual: None,
                gpu: None,
            },
        };
        shell.apply(voice(1, PartState::Ready));
        assert_eq!(lines(&mut shell), None);
        shell.apply(listed(1, ConnectionKind::ChatGpt, &[["first"; 2]]));
        shell.apply(settings(1, "first", true));
        assert_lines(
            &mut shell,
            &format!("Hold {TALK} to speak, double tap to write"),
            "● Voice on | first",
            None,
            false,
        );
        shell.apply(LinkEvent::Connected(Session::detached(2, Incarnation(1))));
        assert_lines(
            &mut shell,
            &format!("Double tap {TALK} to write"),
            "",
            None,
            false,
        );
        shell.apply(settings(1, "stale", true));
        shell.apply(voice(1, PartState::Ready));
        assert_eq!(lines(&mut shell), None);
        shell.apply(listed(2, ConnectionKind::ChatGpt, &[["current"; 2]]));
        shell.apply(settings(2, "current", true));
        assert_lines(
            &mut shell,
            &format!("Double tap {TALK} to write"),
            "current",
            None,
            false,
        );
        shell.apply(voice(2, PartState::NotInstalled));
        assert_lines(
            &mut shell,
            &format!("Double tap {TALK} to write"),
            "Voice not installed | current",
            None,
            false,
        );
        shell.apply(settings(2, "current", false));
        let quiet = assert_lines(
            &mut shell,
            &format!("Double tap {TALK} to write"),
            "Voice off | current",
            None,
            false,
        );
        assert_eq!(quiet.first, "Quiet", "the hint stands in for Quiet's word");
        shell.apply(voice(2, PartState::Ready));
        shell.native(NativeEvent::Tick, Instant::now());
        assert_eq!(lines(&mut shell), None);
    }

    fn phase(phase: Phase) -> LinkEvent {
        LinkEvent::RunState {
            generation: 1,
            run: RunId(7),
            thread: ThreadId(2),
            phase,
            error: None,
            origin: None,
        }
    }

    #[test]
    fn a_recognized_hold_does_not_collect_or_interrupt_a_working_task() {
        let mut shell = shell();
        shell.apply(settings_at(1, DockPosition::Center));
        shell.apply(phase(Phase::Thinking));
        assert_lines(&mut shell, "Thinking", "", None, false);
        let now = Instant::now();
        let key = |effect| NativeEvent::Keys { stamp: 1, effect };
        shell.native(key(KeyEffect::Recognized(GestureId(7))), now);
        assert_lines(&mut shell, "Thinking", "Task still running", None, false);
        shell.apply(phase(Phase::Answering));
        assert_lines(&mut shell, "Working", "Task still running", None, false);
        shell.native(key(KeyEffect::Ended(GestureId(8))), now);
        assert_eq!(lines(&mut shell), None);
        shell.native(key(KeyEffect::Ended(GestureId(7))), now);
        assert_lines(&mut shell, "Working", "", None, false);
        shell.native(NativeEvent::KeysLost(KeysLoss::Failed), now);
        assert_lines(
            &mut shell,
            "Kumochi can’t hear your shortcut.",
            "Check your shortcut settings.",
            None,
            true,
        );
    }

    /// A message that moved to the model on this computer is answered by that one, not the default the
    /// glance names, until its run ends. Mutation: keep the default's name.
    #[test]
    fn a_run_that_moved_names_the_model_on_this_computer_until_it_ends() {
        let mut shell = shell();
        shell.apply(listed(1, ConnectionKind::ChatGpt, &[["first"; 2]]));
        shell.apply(settings(1, "first", true));
        lines(&mut shell);
        let phase = |phase| LinkEvent::RunState {
            generation: 1,
            run: RunId(7),
            thread: ThreadId(1),
            phase,
            error: None,
            origin: None,
        };
        shell.apply(phase(Phase::Thinking));
        let before = lines(&mut shell).expect("thinking");
        assert_eq!(before.model, "first");
        shell.apply(LinkEvent::MovedToLocal {
            generation: 1,
            run: RunId(7),
            model: ModelName::new("Qwen3 8B").unwrap(),
        });
        let local = "Qwen3 8B on this computer is answering.";
        assert_lines(&mut shell, "Thinking", local, None, false);
        shell.apply(phase(Phase::Answering));
        lines(&mut shell);
        shell.apply(phase(Phase::Done));
        let after = lines(&mut shell).expect("done");
        assert_eq!((after.model, after.second), (before.model, before.second));
    }

    /// Mutation: warn whenever Kumo thinks, not only while a task runs.
    #[test]
    fn a_hold_while_kumo_s_chat_thinks_warns_of_no_task() {
        let mut shell = shell();
        shell.apply(settings_at(1, DockPosition::Center));
        shell.apply(LinkEvent::RunState {
            generation: 1,
            run: RunId(7),
            thread: ThreadId(1),
            phase: Phase::Thinking,
            error: None,
            origin: None,
        });
        assert_lines(&mut shell, "Thinking", "", None, false);
        let key = NativeEvent::Keys {
            stamp: 1,
            effect: KeyEffect::Recognized(GestureId(7)),
        };
        shell.native(key, Instant::now());
        assert_eq!(
            lines(&mut shell),
            None,
            "the peek still says Thinking alone"
        );
    }

    #[test]
    fn a_hop_labels_its_own_task_until_the_standing_notice_returns() {
        let mut shell = shell();
        let marker = "private-sentinel";
        shell.apply(listed(1, ConnectionKind::ChatGpt, &[[marker; 2]]));
        shell.apply(settings(1, marker, true));
        shell.apply(phase(Phase::Thinking));
        shell.apply(phase(Phase::Done));
        shell.owed.clear();
        let ms = i64::try_from(UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap();
        let row = |id, title: &str, state| {
            Box::new(ThreadRow {
                id: ThreadId(id),
                title: title.into(),
                updated_ms: ms,
                kind: ThreadKind::Thread,
                choice: None,
                task: Some(TaskFact {
                    latest_run: Some(TaskRun {
                        id: RunId(7),
                        outcome: TaskRunOutcome::Done,
                    }),
                    last_activity_ms: ms,
                    state,
                }),
                last_line: String::new(),
                app: None,
            })
        };
        shell.apply(LinkEvent::TaskAttention {
            generation: 1,
            completed: Some(row(2, marker, TaskState::Done)),
            task: Some(row(3, "Other task", TaskState::NeedsYou)),
        });
        let diagnostic = format!("{shell:?}");
        assert!(!diagnostic.contains(marker));
        assert!(!diagnostic.contains(&format!("{:?}", marker.as_bytes())));
        assert_lines(
            &mut shell,
            "Done · private-sentinel",
            "private-sentinel",
            None,
            false,
        );
        let end = shell.kumo.then.unwrap().0;
        shell.native(NativeEvent::Tick, end);
        assert_lines(
            &mut shell,
            "Needs you · Other task",
            "private-sentinel",
            None,
            false,
        );
        shell.native(NativeEvent::Tick, end);
        assert_eq!(lines(&mut shell), None);
    }

    #[test]
    fn only_the_confirmed_offer_gets_a_recovery_link_and_it_is_withdrawn_on_pick() {
        let mut shell = shell();
        shell.linked = LinkState::StoreFull;
        shell.offer = Offer::Asked(9);
        let full = catalog().get(Text::PeekStoreFull);
        let now = Instant::now();
        shell.native(NativeEvent::Offered { id: 8, shown: true }, now);
        assert_lines(&mut shell, &full, "", None, true);
        shell.native(NativeEvent::Offered { id: 9, shown: true }, now);
        assert_lines(&mut shell, &full, "Retry", Some(9), true);
        shell.native(NativeEvent::Picked(Pick::Retry(9)), now);
        assert_lines(&mut shell, &full, "", None, true);
    }

    #[test]
    fn the_cause_of_the_accepted_chat_failure_is_not_a_retry_grant() {
        let mut shell = shell();
        shell.apply(settings_at(1, DockPosition::Center));
        let fail = |generation, id, key: ErrorKey| LinkEvent::RunState {
            generation,
            run: RunId(id),
            thread: ThreadId(1),
            phase: Phase::Failed,
            error: Some(key.into()),
            origin: None,
        };
        shell.apply(fail(2, 8, ErrorKey::UsageLimit));
        assert_eq!(lines(&mut shell), None);
        shell.apply(fail(1, 7, ErrorKey::AnthropicCredit));
        assert_lines(
            &mut shell,
            "You're out of API credit. Check Billing in the Claude Console.",
            "",
            None,
            true,
        );
        shell.apply(fail(1, 6, ErrorKey::SessionEnded));
        assert_eq!(lines(&mut shell), None);
        shell.apply(fail(1, 8, ErrorKey::AnthropicRetention));
        assert_eq!(
            lines(&mut shell).map(|copy| copy.first),
            Some("This model needs 30-day data retention on.".into())
        );
        shell.apply(fail(1, 9, ErrorKey::AnthropicSpendLimit));
        assert_lines(
            &mut shell,
            "You've reached your Anthropic spending limit. Check Spend limits in the Claude Console.",
            "",
            None,
            true,
        );
        shell.apply(fail(1, 10, ErrorKey::AnthropicSpendLimit));
        assert_eq!(lines(&mut shell), None, "the same words stay on screen");
    }

    #[test]
    fn gate_examples_use_both_lines_but_not_the_live_defaults_or_recovery_action() {
        let need = PeekCopy::preset(Mood::NeedsYou);
        assert_eq!(need.first, "Needs you · Example task");
        assert_eq!(
            (
                need.hint,
                need.dot,
                need.second.as_str(),
                need.model.as_str()
            ),
            (None, true, "Voice on", "Example model")
        );
        let rest = PeekCopy::preset(Mood::Ready)
            .hint
            .expect("the hint at rest");
        assert_eq!(
            (rest.before.as_str(), rest.keys, rest.after.as_str()),
            (
                "Hold",
                vec![CTRL.to_owned(), SECOND.to_owned()],
                "to speak, double tap to write"
            )
        );
        assert_eq!(PeekCopy::preset(Mood::Failed).action, None);
        assert_eq!(PeekCopy::default().second, "");
    }

    #[test]
    fn a_longer_shortcut_drops_the_hint_s_second_half_and_names_each_side() {
        let words = catalog();
        let three = ShortcutChord::new(2 | 64, Some(9)).unwrap();
        assert_eq!(
            [
                hint_line(Some(Text::PeekVoiceConfigured), shortcut::DEFAULT),
                hint_line(Some(Text::PeekVoiceConfigured), three),
                hint_line(Some(Text::PeekVoiceNotInstalled), shortcut::DEFAULT),
            ],
            [Text::PeekHint, Text::PeekHintHold, Text::PeekHintWrite]
        );
        assert_eq!(
            words.around_keys(Text::PeekHintHold),
            ("Hold".to_owned(), "to speak".to_owned())
        );
    }
}

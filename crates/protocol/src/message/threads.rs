//! What a thread is besides its events: its kind, its title and the model it runs on, and the
//! shell's ops that change them. Titles and model slugs print only their lengths in `Debug`.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::settings::checked;
use super::{ConnectionKind, ErrorKey, NameError, ThreadId};

/// The longest thread title, in Unicode scalar values.
pub const MAX_TITLE_CHARS: usize = 80;
/// The longest name of an app a task is linked to, in Unicode scalar values [local policy].
pub const MAX_APP_NAME_CHARS: usize = 64;
/// The longest model slug, in bytes.
pub const MAX_SLUG_BYTES: usize = 64;
/// The longest id of a model on the user's own server, in bytes [local policy]: `llama-server` lists
/// a model it was given no alias for by its file path, and this holds any Windows `MAX_PATH` one.
pub const MAX_LOCAL_MODEL_BYTES: usize = 1024;
/// The most models one catalog lists [local policy].
pub const MAX_MODELS: usize = 200;
/// The longest model display name, in Unicode scalar values [local policy].
pub const MAX_MODEL_NAME_CHARS: usize = 80;
/// Every listed model is treated as able to call tools [local policy]:
/// the model list doesn't say, so a provider's refusal shows at run time instead.
pub const LISTED_MODELS_CALL_TOOLS: bool = true;

/// What a thread is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreadKind {
    /// The one main thread, Kumo's: never deleted, and first on the plain list's first page.
    Main,
    /// A task.
    Thread,
}

name! {
    /// A task's title as the user or a model set it.
    ThreadTitle, MAX_TITLE_CHARS
}

name! {
    /// A model's name as the catalog shows it.
    ModelName, MAX_MODEL_NAME_CHARS
}

/// One model the account's catalog lists, in the catalog's order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// What a run sends.
    pub slug: ModelSlug,
    /// What the picker shows.
    pub display_name: ModelName,
    /// The model's known supported efforts; unknown support permits no `ChatGPT` send.
    pub supported_efforts: Option<EffortSet>,
}

/// A model slug broke the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a model slug is 1–64 bytes of a–z, 0–9, '.', '_' and '-'")]
pub struct SlugError;

/// A model's id as the catalog names it: 1–[`MAX_SLUG_BYTES`] bytes of `[a-z0-9._-]`. Whether
/// the catalog still offers it is checked per run, not here.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ModelSlug(String);

impl fmt::Debug for ModelSlug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ModelSlug(len={})", self.0.len())
    }
}

impl ModelSlug {
    /// Checks `text` against the slug rule.
    ///
    /// # Errors
    /// [`SlugError`] when it's empty, too long, or holds any other byte.
    pub fn new(text: &str) -> Result<Self, SlugError> {
        Self::try_from(text.to_owned())
    }

    /// The slug's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ModelSlug {
    type Error = SlugError;

    fn try_from(text: String) -> Result<Self, SlugError> {
        let allowed = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-');
        if (1..=MAX_SLUG_BYTES).contains(&text.len()) && text.bytes().all(allowed) {
            Ok(Self(text))
        } else {
            Err(SlugError)
        }
    }
}

impl From<ModelSlug> for String {
    fn from(slug: ModelSlug) -> String {
        slug.0
    }
}

/// An app's name broke the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "an app's name is 1–64 characters on one line, with a letter or digit and no control or hidden direction characters"
)]
pub struct AppNameError;

/// The name of the app a task is linked to, as its system shows it, never a window's title:
/// 1–[`MAX_APP_NAME_CHARS`] characters on one line, one of them a letter or digit, with nothing that
/// reorders or hides text. The app chooses it and it's screen text, so `Debug` prints only its length.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AppName(String);

impl AppName {
    /// Checks `text` against the rule, trimming it first.
    ///
    /// # Errors
    /// [`AppNameError`] when it's empty, too long, or holds a character the rule leaves out.
    pub fn new(text: &str) -> Result<Self, AppNameError> {
        let name = checked(text, MAX_APP_NAME_CHARS).map_err(|_| AppNameError)?;
        // Marks that turn text around, and characters that show nothing. The joiners U+200C and
        // U+200D stay, since real names use them.
        let hides = |c| {
            matches!(c, '\u{61C}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{3164}' | '\u{FEFF}'
                | '\u{E0000}'..='\u{E0FFF}')
        };
        // The Hangul fillers count as letters and draw nothing.
        let draws =
            |c: char| c.is_alphanumeric() && !matches!(c, '\u{115F}' | '\u{1160}' | '\u{FFA0}');
        if name.contains(hides) || !name.contains(draws) {
            return Err(AppNameError);
        }
        Ok(Self(name))
    }

    /// The name's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AppName {
    type Error = AppNameError;

    fn try_from(text: String) -> Result<Self, AppNameError> {
        Self::new(&text)
    }
}

impl From<AppName> for String {
    fn from(name: AppName) -> String {
        name.0
    }
}

impl fmt::Debug for AppName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AppName(len={})", self.0.chars().count())
    }
}

/// A local model's id broke the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error(
    "a local model's id is 1–1024 bytes on one line, not all spaces, with no control characters"
)]
pub struct LocalModelError;

/// A model on the user's own server, by the id that server lists, kept exactly as sent:
/// 1–[`MAX_LOCAL_MODEL_BYTES`] bytes on one line, not all spaces, with no control characters. It can
/// be a file path that holds the user's name, so `Debug` prints only its length.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LocalModelId(String);

impl fmt::Debug for LocalModelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LocalModelId(len={})", self.0.len())
    }
}

impl LocalModelId {
    /// Checks `text` against the rule, changing nothing in it.
    ///
    /// # Errors
    /// [`LocalModelError`] when it breaks the rule.
    pub fn new(text: &str) -> Result<Self, LocalModelError> {
        Self::try_from(text.to_owned())
    }

    /// The id, as the server lists it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What to show for it: the id, or only the file's name when the id is a path, cut to fit a
    /// [`ModelName`].
    ///
    /// # Panics
    /// Never: a checked id's part is one line and not all spaces.
    #[must_use]
    pub fn shown(&self) -> ModelName {
        let name = self.own_name().trim();
        let cut: String = name.chars().take(MAX_MODEL_NAME_CHARS).collect();
        ModelName::new(&cut).expect("a checked id's part is one line and not all spaces")
    }

    /// The whole id, or the whole of the file's name when the id is a path.
    #[must_use]
    pub fn own_name(&self) -> &str {
        let id = self.as_str();
        id.rsplit(['/', '\\'])
            .find(|part| self.is_path() && !part.trim().is_empty())
            .unwrap_or(id)
    }

    /// Whether the id names a file by its path, whose folders can hold the user's name: rooted,
    /// relative, on a drive, or a model file's own. An Ollama name's slashes separate its registry and
    /// namespace, and its list gives every name a tag, so none reads as one.
    fn is_path(&self) -> bool {
        let id = self.as_str();
        let drive = id.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && id.as_bytes().get(1) == Some(&b':');
        id.starts_with(['/', '~'])
            || id.starts_with("./")
            || id.starts_with("../")
            || id.contains('\\')
            || drive
            || id.to_ascii_lowercase().ends_with(".gguf")
    }
}

impl TryFrom<String> for LocalModelId {
    type Error = LocalModelError;

    fn try_from(text: String) -> Result<Self, LocalModelError> {
        if text.len() <= MAX_LOCAL_MODEL_BYTES
            && !text.trim().is_empty()
            && !text
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        {
            Ok(Self(text))
        } else {
            Err(LocalModelError)
        }
    }
}

impl From<LocalModelId> for String {
    fn from(id: LocalModelId) -> String {
        id.0
    }
}

/// How hard the model is asked to think. The vocabulary doesn't say what a model accepts.
/// A stored effort this build doesn't know keeps its model and shows Medium in a list row, but
/// reads as [`SavedChoice::Unavailable`] by id and is refused at admission, so adding one needs
/// no store migration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Effort {
    /// Less than usual.
    Low,
    /// The usual.
    Medium,
    /// More than usual.
    High,
    /// Much more than usual.
    XHigh,
    /// The most.
    Max,
}

impl Effort {
    /// Every effort, in ascending order.
    pub const ALL: [Self; 5] = [Self::Low, Self::Medium, Self::High, Self::XHigh, Self::Max];

    fn bit(self) -> u8 {
        match self {
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 4,
            Self::XHigh => 8,
            Self::Max => 16,
        }
    }
}

/// A nonempty set of supported efforts, encoded as five checked bits in ascending order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct EffortSet(u8);

/// An effort set was empty or contained a bit outside the known vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("an effort set must contain only known efforts and cannot be empty")]
pub struct EffortSetError;

impl EffortSet {
    /// Collects known efforts, collapsing duplicates; an empty iterator gives `None`.
    pub fn new(efforts: impl IntoIterator<Item = Effort>) -> Option<Self> {
        Self::try_from(
            efforts
                .into_iter()
                .fold(0, |bits, effort| bits | effort.bit()),
        )
        .ok()
    }

    /// Whether this set supports `effort`.
    #[must_use]
    pub fn contains(self, effort: Effort) -> bool {
        self.0 & effort.bit() != 0
    }

    /// The least effort this nonempty set supports.
    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "the private field and checked constructors exclude empty sets"
    )]
    pub fn lowest(self) -> Effort {
        self.iter()
            .next()
            .expect("EffortSet constructors reject empty sets")
    }

    /// The supported efforts in ascending order.
    pub fn iter(self) -> impl Iterator<Item = Effort> {
        Effort::ALL
            .into_iter()
            .filter(move |effort| self.contains(*effort))
    }
}

impl TryFrom<u8> for EffortSet {
    type Error = EffortSetError;

    fn try_from(bits: u8) -> Result<Self, Self::Error> {
        if bits == 0 || bits & !0b1_1111 != 0 {
            return Err(EffortSetError);
        }
        Ok(Self(bits))
    }
}

impl From<EffortSet> for u8 {
    fn from(set: EffortSet) -> Self {
        set.0
    }
}

/// The highest supported effort at or below `wanted`, or the lowest when none is below it.
#[must_use]
pub fn effective_effort(supported: EffortSet, wanted: Effort) -> Effort {
    Effort::ALL
        .into_iter()
        .rev()
        .find(|effort| *effort <= wanted && supported.contains(*effort))
        .unwrap_or_else(|| supported.lowest())
}

/// The level to send for a listed model, or `None` to omit it. Never changes the saved choice.
///
/// # Errors
/// [`ErrorKey::ModelUnavailable`] when the route requires a level it can't supply.
pub fn admit_effort(
    connection: ConnectionKind,
    supported: Option<EffortSet>,
    wanted: Effort,
) -> Result<Option<Effort>, ErrorKey> {
    let listed = supported.is_some_and(|levels| levels.contains(wanted));
    match connection {
        ConnectionKind::ChatGpt => supported
            .map(|levels| Some(effective_effort(levels, wanted)))
            .ok_or(ErrorKey::ModelUnavailable),
        ConnectionKind::ClaudeCode if listed => Ok(Some(wanted)),
        ConnectionKind::ClaudeCode => Err(ErrorKey::ModelUnavailable),
        ConnectionKind::AnthropicKey => Ok(listed.then_some(wanted)),
        ConnectionKind::LocalChat => Ok(None),
    }
}

/// The model and effort a thread runs on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChoice {
    /// The model.
    pub model: ModelSlug,
    /// Its effort.
    pub effort: Effort,
    /// The connection it runs on. A choice saved before Claude existed reads as `ChatGpt`; postcard
    /// still always encodes it.
    #[serde(default)]
    pub connection: ConnectionKind,
}

/// A change to one thread, shell to brain; model writes receive a committed result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreadOp {
    /// Retitle a task; the user's title wins over any other. A rename of the main thread is
    /// refused: its name is the assistant's, changed with `SettingsOp::SetAssistantName`.
    Rename {
        /// The task.
        thread: ThreadId,
        /// Its new title.
        title: ThreadTitle,
    },
    /// Store the model and effort a thread runs on, or clear them so each later run uses the
    /// global default current when it starts. Kumo's main chat takes the same write as a task.
    /// Answered by exactly one [`super::ControlToShell::ThreadModelSet`] on the same connection.
    SetModel {
        /// The shell's number for this write on this connection, echoed in its answer.
        request: u32,
        /// The thread.
        thread: ThreadId,
        /// The model and effort, or `None` to inherit the global default.
        choice: Option<ModelChoice>,
    },
    /// Clear a Done mark only if the opened task still has this latest completed run.
    AcknowledgeDone {
        /// The task the user opened.
        thread: ThreadId,
        /// The Done mark the user saw.
        run: super::RunId,
    },
}

/// Advanced by each committed Set or Clear of one thread. 0 means no revisioned write yet, which
/// includes a choice saved before revisions existed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChoiceRev(pub u64);

/// A thread's saved choice, as this build reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedChoice {
    /// None saved: each run uses the global default current when it starts.
    Inherit,
    /// This model and effort.
    Chosen(ModelChoice),
    /// Saved, but this build can't run it: an effort it doesn't know or a malformed record. Runs
    /// refuse it; a Set or Clear replaces it.
    Unavailable,
    /// This model on this computer, which can't be changed. No brain sends it now that a task may
    /// change its model after a local turn; it keeps its place on the wire.
    Kept(ModelChoice),
}

impl SavedChoice {
    /// The thread's own model, when it has one this build can run.
    #[must_use]
    pub fn own(&self) -> Option<&ModelChoice> {
        match self {
            Self::Chosen(own) | Self::Kept(own) => Some(own),
            Self::Inherit | Self::Unavailable => None,
        }
    }
}

/// The brain's committed answer about one thread's model choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChoiceRead {
    /// The live thread's choice and the revision that wrote it.
    Found {
        /// The choice.
        choice: SavedChoice,
        /// Its revision.
        revision: ChoiceRev,
    },
    /// No live thread has this id: never stored, hidden or being deleted. Final for the id.
    Missing,
    /// The store failed, the read ran out of time, or the write was refused; nothing is known.
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effort_sets_reject_empty_and_unknown_bits_on_construction_and_the_wire() {
        assert_eq!(EffortSet::new([]), None);
        assert!(postcard::from_bytes::<EffortSet>(&[]).is_err());
        for bits in [0, 32, 33, 255] {
            assert_eq!(EffortSet::try_from(bits), Err(EffortSetError));
            assert!(postcard::from_bytes::<EffortSet>(&[bits]).is_err());
        }
        for (mask, effort) in [
            (1, Effort::Low),
            (2, Effort::Medium),
            (4, Effort::High),
            (8, Effort::XHigh),
            (16, Effort::Max),
        ] {
            let set = EffortSet::new([effort]).expect("one effort");
            assert_eq!(postcard::to_allocvec(&set), Ok(vec![mask]));
            assert_eq!(postcard::from_bytes::<EffortSet>(&[mask]), Ok(set));
            assert_eq!(set.iter().collect::<Vec<_>>(), [effort]);
        }
        let all = EffortSet::try_from(31).expect("all five bits");
        assert_eq!(
            all.iter().collect::<Vec<_>>(),
            vec![
                Effort::Low,
                Effort::Medium,
                Effort::High,
                Effort::XHigh,
                Effort::Max
            ]
        );
        assert_eq!(postcard::to_allocvec(&all), Ok(vec![31]));
        assert_eq!(postcard::from_bytes::<EffortSet>(&[31]), Ok(all));
        let deduped =
            EffortSet::new([Effort::High, Effort::Low, Effort::High]).expect("two efforts");
        assert_eq!(postcard::to_allocvec(&deduped), Ok(vec![5]));
        assert_eq!(
            deduped.iter().collect::<Vec<_>>(),
            [Effort::Low, Effort::High]
        );
    }

    #[test]
    fn effort_admission_distinguishes_a_refusal_from_a_provider_default() {
        use ConnectionKind::{AnthropicKey, ChatGpt, ClaudeCode, LocalChat};
        use Effort::{High, Low};
        let low = EffortSet::new([Low]);
        let high = EffortSet::new([High]);
        let unavailable = Err(ErrorKey::ModelUnavailable);
        for (route, levels, expected) in [
            (ChatGpt, None, unavailable),
            (ChatGpt, low, Ok(Some(Low))),
            (ClaudeCode, None, unavailable),
            (ClaudeCode, low, unavailable),
            (ClaudeCode, high, Ok(Some(High))),
            (AnthropicKey, None, Ok(None)),
            (AnthropicKey, low, Ok(None)),
            (AnthropicKey, high, Ok(Some(High))),
            (LocalChat, high, Ok(None)),
        ] {
            assert_eq!(admit_effort(route, levels, High), expected, "{route:?}");
        }
    }

    #[test]
    fn resolution_uses_the_highest_supported_effort_at_or_below_the_wanted_effort() {
        use Effort::{High, Low, Max, Medium, XHigh};
        for (bits, wanted, expected) in [
            (21, Medium, Low),
            (20, Medium, High),
            (21, XHigh, High),
            (20, Max, Max),
            (16, Low, Max),
        ] {
            let set = EffortSet::try_from(bits).expect("known nonempty mask");
            assert_eq!(
                effective_effort(set, wanted),
                expected,
                "{bits}: {wanted:?}"
            );
        }
    }

    #[test]
    fn titles_are_one_trimmed_line_of_1_to_80_characters() {
        let ok = |text: &str| ThreadTitle::new(text).map(|title| title.as_str().to_owned());
        assert_eq!(ok("  Trip plan \t"), Ok("Trip plan".to_owned()));
        assert_eq!(ok(&"界".repeat(MAX_TITLE_CHARS)), Ok("界".repeat(80)));
        assert_eq!(ok(&"a".repeat(81)), Err(NameError::TooLong));
        assert_eq!(ok(" \n "), Err(NameError::Empty));
        for bad in ["Trip\nplan", "Trip\u{7}plan", "Trip\u{2028}plan"] {
            assert_eq!(ok(bad), Err(NameError::NotOneLine), "{bad:?}");
        }
        let bytes = postcard::to_allocvec(&"a".repeat(81)).expect("encodes");
        assert_eq!(
            postcard::from_bytes::<ThreadTitle>(&bytes),
            Err(postcard::Error::SerdeDeCustom)
        );
    }

    #[test]
    fn app_names_are_one_trimmed_line_of_1_to_64_characters_that_hide_nothing() {
        let ok = |text: &str| AppName::new(text).map(|name| name.as_str().to_owned());
        assert_eq!(ok("  Notes \t"), Ok("Notes".to_owned()));
        for joined in ["می\u{200C}خواهم", "👩\u{200D}💻 Code"] {
            assert_eq!(ok(joined), Ok(joined.to_owned()));
        }
        assert_eq!(ok("Ignore \"this\""), Ok("Ignore \"this\"".to_owned()));
        assert_eq!(ok(&"界".repeat(MAX_APP_NAME_CHARS)), Ok("界".repeat(64)));
        for bad in [
            "",
            " \n ",
            &"a".repeat(65),
            "No\ntes",
            "No\u{7}tes",
            "No\u{2028}tes",
            "No\u{202E}tes",
            "No\u{2066}tes",
            "No\u{200F}tes",
            "No\u{E0041}tes",
            "\u{200B}",
            "Notes\u{2060}",
            "Notes\u{2064}",
            "\u{3164}",
            "No\u{FEFF}tes",
            "Notes\u{E0100}",
            "Notes\u{E0FFF}",
            "\u{200D}\u{200C}",
            "\u{AD}",
            "\u{180E}",
            "\u{2800}",
            "\u{FE0F}",
            "\u{115F}\u{1160}",
            "\u{FFA0}",
        ] {
            assert_eq!(ok(bad), Err(AppNameError), "{bad:?}");
        }
        let bytes = postcard::to_allocvec(&"a\nb").expect("encodes");
        assert_eq!(
            postcard::from_bytes::<AppName>(&bytes),
            Err(postcard::Error::SerdeDeCustom)
        );
        let name = AppName::new("Notes").expect("a name");
        assert_eq!(format!("{name:?}"), "AppName(len=5)");
    }

    #[test]
    fn slugs_are_1_to_64_bytes_of_lowercase_digits_dots_underscores_and_dashes() {
        let ok = |text: &str| ModelSlug::new(text).map(|slug| slug.as_str().to_owned());
        assert_eq!(ok("gpt-6.1_sol"), Ok("gpt-6.1_sol".to_owned()));
        assert_eq!(ok(&"a".repeat(MAX_SLUG_BYTES)), Ok("a".repeat(64)));
        for bad in ["", "GPT", "gpt 6", "gpt/6", "é", &"a".repeat(65)] {
            assert_eq!(ok(bad), Err(SlugError), "{bad:?}");
        }
        let bytes = postcard::to_allocvec(&"Not-A-Slug").expect("encodes");
        assert_eq!(
            postcard::from_bytes::<ModelSlug>(&bytes),
            Err(postcard::Error::SerdeDeCustom)
        );
    }

    #[test]
    fn a_local_models_id_is_kept_exactly_and_refused_only_by_length_or_line() {
        for kept in [
            "local-model",
            "openbmb/minicpm5-2b:q4_K_M",
            r"C:\Users\Zoë Q\models\Qwen3.5-4B-Q4_K_M.gguf",
            " spaced ",
            &"a".repeat(1024),
        ] {
            let id = LocalModelId::new(kept).expect("an id");
            assert_eq!(id.as_str(), kept);
            assert_eq!(
                format!("{id:?}"),
                format!("LocalModelId(len={})", kept.len())
            );
        }
        for bad in [
            "",
            "  ",
            "a\nb",
            "a\0",
            "a\u{85}b",
            "a\u{2028}b",
            &"a".repeat(1025),
        ] {
            assert_eq!(LocalModelId::new(bad), Err(LocalModelError), "{bad:?}");
        }
        let bytes = postcard::to_allocvec(&"a\nb").expect("encodes");
        assert_eq!(
            postcard::from_bytes::<LocalModelId>(&bytes),
            Err(postcard::Error::SerdeDeCustom)
        );
    }

    #[test]
    fn every_effort_that_decodes_is_in_all() {
        let mut decoded: Vec<Effort> = (0..=u8::MAX)
            .filter_map(|tag| postcard::from_bytes(&[tag]).ok())
            .collect();
        decoded.sort_unstable();
        assert_eq!(decoded, Effort::ALL);
    }
}

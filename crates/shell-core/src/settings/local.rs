//! Settings › Models' own model server: the address typed, what the server there lists, and the
//! server saved (docs/development/settings.md, "The model server on this computer").

use std::fmt;

use kumochi_protocol::constants::LOCAL_PICTURES;
use kumochi_protocol::local_tier::{LocalTier, Memory, fitting};
use kumochi_protocol::message::{
    ErrorKey, LocalModelId, LocalModelList, LocalModelRow, LocalServer, LocalServerState,
    LocalServerView, LoopbackAddress, ModelName, OllamaCatalog, OllamaFile, OllamaModel,
    OllamaReply, OllamaRequest, PullState, UserError,
};

use super::{Pending, Settings, SettingsOp, Slot};
use crate::strings::Text;

/// What the shell knows of the server.
#[derive(Default)]
pub(super) struct Local {
    saved: Option<LocalServerView>,
    keep_switch: bool,
    typed: String,
    entry: Entry,
    /// The address whose list hasn't arrived.
    asked: Option<LoopbackAddress>,
    /// The last list read, and where.
    found: Option<(LoopbackAddress, Result<LocalModelList, UserError>)>,
    /// A save was taken, and the brain hasn't told the server it left yet.
    pub(super) untold: bool,
    ollama: Option<OllamaCatalog>,
    download: Option<Download>,
    starting_chat: bool,
}

#[derive(Default, PartialEq)]
enum Entry {
    #[default]
    Automatic,
    Manual,
    Invalid,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Download {
    pub job: u64,
    pub model: OllamaModel,
    pub state: PullState,
    pub cancelling: bool,
}

impl Download {
    pub fn active(self) -> bool {
        matches!(self.state, PullState::Downloading(_) | PullState::Checking)
    }

    pub fn finished_on(self, suggestion: &LocalSuggestion) -> bool {
        self.state == PullState::Finished
            && suggestion.row.as_ref().is_some_and(|row| {
                !row.missing && !row.blocked && row.model.as_str() == self.model.tag()
            })
    }
}

impl Local {
    /// The address shown: the saved one, or the one typed.
    fn address(&self) -> Option<LoopbackAddress> {
        self.saved.as_ref().map_or_else(
            || LoopbackAddress::new(self.typed.trim()).ok(),
            |saved| Some(saved.server.address),
        )
    }

    /// What was read at the address shown; a list of any other address says nothing here.
    fn found(&self) -> Option<&Result<LocalModelList, UserError>> {
        let address = self.address()?;
        let (at, found) = self.found.as_ref()?;
        (*at == address).then_some(found)
    }

    fn reading(&self) -> bool {
        self.asked.is_some() && self.asked == self.address()
    }

    /// What the list read last says of the saved model.
    fn listed(&self, saved: &LocalServerView) -> Option<&LocalModelRow> {
        let list = self.found()?.as_ref().ok()?;
        let mut rows = list.rows.iter();
        rows.find(|row| row.model == saved.server.model)
    }

    fn offers_switch(&self, saved: &LocalServerView) -> bool {
        LOCAL_PICTURES
            && crate::platform::CAPTURES_DISPLAYS
            && (self.keep_switch || saved.state == LocalServerState::Ready { pictures: true })
            && (self.found().is_none_or(Result::is_err)
                || self
                    .listed(saved)
                    .is_some_and(|row| !row.text_only && !row.remote))
    }

    fn picture_note(&self, saved: &LocalServerView) -> Option<Text> {
        if self.listed(saved).is_some_and(|row| row.text_only) {
            Some(Text::LocalPicturesTextOnly)
        } else if saved.server.pictures && !crate::platform::CAPTURES_DISPLAYS {
            Some(Text::ScreenNoteCant)
        } else if crate::platform::CAPTURES_DISPLAYS
            && !self.reading()
            && saved.state == (LocalServerState::Ready { pictures: false })
        {
            Some(Text::LocalPicturesUnknown)
        } else {
            None
        }
    }
}

/// A press in the server's part of Settings › Models.
#[derive(Clone, PartialEq, Eq)]
pub enum LocalPress {
    Discover,
    Download(OllamaModel),
    Cancel(u64),
    UseForChat(OllamaModel),
    /// The section shows: read the saved server's list if it hasn't been.
    Shown,
    /// The address field's whole new text.
    Address(String),
    /// Read which models the server at the typed address lists.
    Find,
    /// Answer with this model, listed by the server at this address.
    Pick(LoopbackAddress, LocalModelId),
    /// The server shown, with the user's new answer about screenshots.
    Pictures(LocalServer),
    /// Check the saved server, and read its list, again.
    Check,
    Remove,
}

/// Kinds and lengths only: an address is what the user typed, and an id can be a path.
impl fmt::Debug for LocalPress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discover => f.write_str("Discover"),
            Self::Download(_) => f.write_str("Download"),
            Self::Cancel(_) => f.write_str("Cancel"),
            Self::UseForChat(_) => f.write_str("UseForChat"),
            Self::Shown => f.write_str("Shown"),
            Self::Address(text) => write!(f, "Address(len {})", text.len()),
            Self::Find => f.write_str("Find"),
            Self::Pick(_, model) => write!(f, "Pick({model:?})"),
            Self::Pictures(server) => write!(f, "Pictures({})", server.pictures),
            Self::Check => f.write_str("Check"),
            Self::Remove => f.write_str("Remove"),
        }
    }
}

/// What the section shows.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LocalSection {
    pub ollama: Option<OllamaCatalog>,
    pub download: Option<Download>,
    pub use_for_chat: Option<OllamaModel>,
    pub chat_ready: Option<OllamaModel>,
    /// The saved server; the address field shows while there's none.
    pub saved: Option<LocalServer>,
    pub typed: String,
    /// A list is being read or a change saved, so another press waits.
    pub busy: bool,
    pub status: Option<LocalStatus>,
    /// The suggested models this computer's memory holds, best first; none until a list is read.
    pub suggested: Vec<LocalSuggestion>,
    /// The server's other models.
    pub rows: Vec<LocalRow>,
    /// The server lists models that `rows` leaves out.
    pub more: bool,
    /// Keep a confirmed model's switch mounted during a recheck, without accepting a new yes.
    pub pictures: bool,
    /// Why the server isn't offered screenshots, even if a saved yes can still be taken back.
    pub picture_note: Option<Text>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalStatus {
    Text(Text),
    Error(UserError),
}

/// One model to pick.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalRow {
    /// Where its server listens.
    pub address: LoopbackAddress,
    pub model: LocalModelId,
    pub name: ModelName,
    pub chosen: bool,
    /// It can't be picked, for a reason in its notes.
    pub blocked: bool,
    /// It's saved, but the server's list doesn't have it.
    pub missing: bool,
    /// The suggested model it is.
    pub tier: Option<LocalTier>,
    /// What to say under it.
    pub notes: Vec<Text>,
}

/// One of the models Kumochi suggests for this computer.
#[derive(Clone, PartialEq, Eq)]
pub struct LocalSuggestion {
    pub tier: LocalTier,
    /// It's the strongest that fits, so the one to recommend.
    pub best: bool,
    pub memory: Memory,
    /// The server's own row for it, or none when it doesn't list it.
    pub row: Option<LocalRow>,
}

impl LocalSuggestion {
    /// What to say under it: what it used, whether it was tried on a computer like this one, and what
    /// the server says of it.
    pub fn notes(&self) -> impl Iterator<Item = Text> {
        let used = match self.tier {
            LocalTier::Light => Text::LocalLightUsed,
            LocalTier::Balanced => Text::LocalBalancedUsed,
            LocalTier::Strong => Text::LocalStrongUsed,
        };
        let untried = match self.memory {
            Memory::Unified(_) => Text::LocalUntriedMac,
            Memory::Graphics(_) | Memory::Unknown => Text::LocalUntriedCard,
        };
        let listed = self.row.iter().flat_map(|row| row.notes.iter().copied());
        [
            Some(used),
            (!self.tier.tried(self.memory)).then_some(untried),
            self.row.is_none().then_some(Text::LocalNotListed),
        ]
        .into_iter()
        .flatten()
        .chain(listed)
    }
}

/// Whether `tier` is above what `memory` holds. Memory that couldn't be read rules nothing out.
fn above(memory: Memory, tier: Option<LocalTier>) -> bool {
    memory != Memory::Unknown && tier.is_some_and(|tier| !fitting(memory).contains(&tier))
}

impl LocalSection {
    pub fn downloading(&self) -> bool {
        self.download.is_some_and(Download::active)
    }

    pub fn missing(&self, tier: LocalTier) -> Option<OllamaModel> {
        let OllamaCatalog::Ready(files) = self.ollama? else {
            return None;
        };
        OllamaModel::ALL.into_iter().find(|model| {
            model.tier() == tier
                && model.file(files) == OllamaFile::Missing
                && self
                    .suggested
                    .iter()
                    .any(|it| it.tier == tier && it.row.is_none())
        })
    }

    /// The memory couldn't be read, so only the lightest model is suggested.
    #[must_use]
    pub fn memory_unknown(&self) -> bool {
        let first = self.suggested.first();
        first.is_some_and(|it| it.memory == Memory::Unknown)
    }
}

/// Lengths and kinds only, as [`LocalPress`].
impl fmt::Debug for LocalSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalSection")
            .field("ollama", &self.ollama.is_some())
            .field("download", &self.download.map(|d| d.state))
            .field("use_for_chat", &self.use_for_chat.is_some())
            .field("chat_ready", &self.chat_ready.is_some())
            .field("saved", &self.saved.is_some())
            .field("typed_len", &self.typed.len())
            .field("busy", &self.busy)
            .field("status", &self.status)
            .field("suggested", &self.suggested.len())
            .field("rows", &self.rows.len())
            .field("more", &self.more)
            .field("pictures", &self.pictures)
            .field("picture_note", &self.picture_note)
            .finish()
    }
}

/// The models to suggest for `memory`, best first, each taking its row out of `rows`. Of several rows
/// for one model it takes the same one whichever is in use, and a listed one first, so a pick moves
/// nothing.
fn suggest(memory: Memory, rows: &mut Vec<LocalRow>) -> Vec<LocalSuggestion> {
    let offered = fitting(memory);
    let best = offered.last();
    let suggestion = |tier: &LocalTier| {
        let same = rows.iter().enumerate();
        let row = same
            .filter(|(_, row)| row.tier == Some(*tier))
            .min_by_key(|&(_, row)| (row.missing, row.blocked, row.model.as_str()))
            .map(|(place, _)| place);
        LocalSuggestion {
            tier: *tier,
            best: Some(tier) == best,
            memory,
            row: row.map(|place| rows.remove(place)),
        }
    };
    offered.iter().rev().map(suggestion).collect()
}

impl Settings {
    /// Keeps the server the brain has saved. One that's gone takes its address and list with it.
    pub fn set_local_server(&mut self, saved: Option<LocalServerView>) {
        let opened = self.local.download.and_then(|d| self.chat_ready(d));
        self.local.starting_chat &= opened.is_none();
        if saved.is_none() && self.local.saved.is_some() {
            self.local = Local {
                entry: Entry::Manual,
                ..Local::default()
            };
        }
        self.local.keep_switch = saved.as_ref().is_some_and(|next| {
            next.state == LocalServerState::Checking
                && self.local.saved.as_ref().is_some_and(|old| {
                    old.server.address == next.server.address
                        && old.server.model == next.server.model
                        && self.local.offers_switch(old)
                })
        });
        self.local.untold = false;
        self.local.saved = saved;
    }

    /// Whether a model on this computer is saved, whether or not its server answers.
    pub fn saves_local_model(&self) -> bool {
        self.local.saved.is_some()
    }

    /// Keeps the list read at `address`, if it's the one still waited for. The brain answers a request
    /// before it sends its list and then drops any older one, so a list that comes sooner is older.
    pub fn set_local_models(
        &mut self,
        address: LoopbackAddress,
        result: Result<LocalModelList, UserError>,
    ) {
        self.local_list(address, result, None);
    }

    fn local_list(
        &mut self,
        address: LoopbackAddress,
        result: Result<LocalModelList, UserError>,
        ollama: Option<OllamaCatalog>,
    ) {
        let mut pending = self.pending.iter();
        if !pending.any(|pending| pending.slot == Slot::LocalRead)
            && (self.local.asked)
                .take_if(|asked| *asked == address)
                .is_some()
        {
            if let Some(d) = self.local.download.as_mut()
                && d.state == PullState::Finished
                && result.as_ref().is_ok_and(|list| {
                    !list
                        .rows
                        .iter()
                        .any(|row| row.model.as_str() == d.model.tag())
                })
            {
                d.state = PullState::Interrupted;
            }
            self.local.ollama = ollama;
            self.local.found = Some((address, result));
        }
    }

    pub fn ollama_reply(&mut self, reply: OllamaReply, send: impl Fn(SettingsOp) -> bool) {
        match reply {
            OllamaReply::List(list, catalog) => {
                self.local_list(LoopbackAddress::OLLAMA, Ok(list), Some(catalog));
            }
            OllamaReply::Progress(job, state) => {
                let Some(download) = self
                    .local
                    .download
                    .as_mut()
                    .filter(|d| d.job == job && d.active())
                else {
                    return;
                };
                download.state = state;
                if state == PullState::Finished && !self.read_local(LoopbackAddress::OLLAMA, send) {
                    self.local.entry = Entry::Interrupted;
                    self.local.ollama = None;
                    self.local.found = None;
                }
            }
        }
    }

    /// The link is gone: a new one tells the saved server again, and no answer is still coming.
    pub(super) fn local_disconnected(&mut self) {
        (self.local.saved, self.local.asked, self.local.found) = (None, None, None);
        self.local.untold = false;
        self.local.ollama = None;
        if self.local.download.take().is_some_and(Download::active) {
            self.local.entry = Entry::Interrupted;
        }
    }

    /// A list request the brain refused, so none will arrive.
    pub(super) fn local_unread(&mut self, error: UserError) {
        if let Some(address) = self.local.asked.take() {
            self.local.ollama = None;
            self.local.found = Some((address, Err(error)));
        }
    }

    /// A change to the server isn't answered, or the server it left isn't told yet.
    fn local_saving(&self) -> bool {
        let mut pending = self.pending.iter();
        self.local.untold || pending.any(|pending| pending.slot == Slot::LocalServer)
    }

    fn local_status(&self, ollama: Option<OllamaCatalog>) -> Option<LocalStatus> {
        let local = &self.local;
        let usual = local.address() == Some(LoopbackAddress::OLLAMA);
        let automatic = usual && local.entry == Entry::Automatic;
        let refused = self
            .notice
            .as_ref()
            .filter(|_| self.notice_slot == Some(Slot::LocalServer));
        if self.local_saving() {
            Some(LocalStatus::Text(Text::SettingsSaving))
        } else if let Some(error) = refused {
            Some(LocalStatus::Error(error.clone()))
        } else if local.entry == Entry::Interrupted {
            Some(LocalStatus::Text(Text::OllamaLost))
        } else if let Some(saved) = local.saved.as_ref() {
            Some(match &saved.state {
                LocalServerState::Checking => LocalStatus::Text(Text::LocalChecking),
                // The check doesn't ask where a model runs, and one passed on is never answered with.
                LocalServerState::Ready { .. }
                    if local.listed(saved).is_some_and(|row| row.remote) =>
                {
                    LocalStatus::Text(Text::LocalRemote)
                }
                LocalServerState::Ready { .. } => LocalStatus::Text(Text::LocalReady),
                // Its own words speak of a task.
                LocalServerState::Unavailable(error) if error.key() == ErrorKey::LocalModelGone => {
                    LocalStatus::Text(Text::LocalGone)
                }
                LocalServerState::Unavailable(error) => LocalStatus::Error(error.clone()),
            })
        } else if local.reading() {
            Some(LocalStatus::Text(if automatic {
                Text::OllamaLooking
            } else {
                Text::LocalFinding
            }))
        } else if local.entry == Entry::Invalid {
            Some(LocalStatus::Text(Text::LocalAddressWrong))
        } else {
            Some(match local.found()? {
                Ok(_) if automatic && ollama.is_none() => LocalStatus::Text(Text::OllamaUnknown),
                Ok(list) if list.rows.is_empty() && ollama.is_some() => return None,
                Ok(list) if list.rows.is_empty() => LocalStatus::Text(Text::LocalNoModels),
                Ok(_) => LocalStatus::Text(Text::LocalPick),
                Err(error) if automatic && error.key() == ErrorKey::LocalNotAnswering => {
                    LocalStatus::Text(Text::OllamaInstall)
                }
                Err(error) => LocalStatus::Error(error.clone()),
            })
        }
    }

    fn chat_ready(&self, download: Download) -> Option<OllamaModel> {
        let saved = self.local.saved.as_ref()?;
        (matches!(saved.state, LocalServerState::Ready { .. })
            && !saved.server.pictures
            && saved.server.model.as_str() == download.model.tag()
            && self.local.listed(saved).is_some_and(|row| !row.remote)
            && self.default_model_choice()?.connection
                == kumochi_protocol::message::ConnectionKind::LocalChat
            && self.default_model_name().is_some())
        .then_some(download.model)
    }

    fn offers_chat(&self, model: OllamaModel) -> bool {
        let Some(saved) = &self.local.saved else {
            return self.model_choices().next().is_none() && self.default_model_choice().is_none();
        };
        self.local.starting_chat
            && !saved.server.pictures
            && saved.server.model.as_str() == model.tag()
            && self.default_model_choice().is_none_or(|choice| {
                choice.connection == kumochi_protocol::message::ConnectionKind::LocalChat
            })
    }

    /// What the server's part of Settings › Models shows now.
    pub fn local_section(&self) -> LocalSection {
        let local = &self.local;
        let saved = local.saved.as_ref();
        let saving = self.local_saving();
        let list = local.found().and_then(|found| found.as_ref().ok());
        let usual = local.address() == Some(LoopbackAddress::OLLAMA);
        let ollama = local.ollama.filter(|_| usual && list.is_some());
        let chosen = saved.map(|saved| &saved.server.model);
        let memory = list.map(|list| list.memory);
        let too_big = |tier| memory.is_some_and(|memory| above(memory, tier));
        let mut rows: Vec<_> = (local.address().zip(list).into_iter())
            .flat_map(|(address, list)| list.rows.iter().map(move |row| (address, row)))
            .map(|(address, row)| LocalRow {
                address,
                model: row.model.clone(),
                name: row.name.clone(),
                chosen: Some(&row.model) == chosen,
                blocked: row.remote || too_big(row.tier) && Some(&row.model) != chosen,
                missing: false,
                tier: row.tier,
                notes: [
                    too_big(row.tier).then_some(if Some(&row.model) == chosen {
                        Text::LocalTooBigSaved
                    } else {
                        Text::LocalTooBig
                    }),
                    row.remote.then_some(Text::LocalRemote),
                    row.text_only.then_some(Text::LocalTextOnly),
                    matches!(ollama, Some(OllamaCatalog::Ready(files)) if OllamaModel::ALL.iter().any(|m| {
                        m.tag() == row.model.as_str() && m.file(files) == OllamaFile::Untried
                    })).then_some(Text::OllamaUntried),
                ]
                .into_iter()
                .flatten()
                .collect(),
            })
            .collect();
        // The saved model shows even while its server can't be asked, or no longer lists it.
        if let Some(LocalServer { address, model, .. }) = saved.map(|saved| &saved.server)
            && !rows.iter().any(|row| row.chosen)
        {
            let tier = LocalTier::named(model.own_name());
            let row = LocalRow {
                address: *address,
                model: model.clone(),
                name: model.shown(),
                chosen: true,
                blocked: false,
                missing: list.is_some(),
                tier,
                notes: [
                    too_big(tier).then_some(Text::LocalTooBigSaved),
                    list.is_some().then_some(Text::LocalNotListed),
                ]
                .into_iter()
                .flatten()
                .collect(),
            };
            rows.insert(0, row);
        }
        let suggested = memory.map_or_else(Vec::new, |memory| suggest(memory, &mut rows));
        let download = local.download.filter(|_| usual);
        let chat_ready = download.and_then(|d| self.chat_ready(d));
        let use_for_chat = download
            .filter(|d| {
                matches!(ollama, Some(OllamaCatalog::Ready(_)))
                    && chat_ready.is_none()
                    && self.offers_chat(d.model)
                    && suggested.iter().any(|it| d.finished_on(it))
            })
            .map(|d| d.model);
        let status = self.local_status(ollama);
        let waiting = use_for_chat.is_some()
            && matches!(
                status,
                Some(LocalStatus::Text(Text::LocalChecking | Text::LocalReady))
            );
        LocalSection {
            ollama,
            download,
            use_for_chat,
            chat_ready,
            saved: saved.map(|saved| saved.server.clone()),
            typed: local.typed.clone(),
            busy: saving || local.reading() || waiting,
            status,
            suggested,
            rows,
            more: list.is_some_and(|list| list.more),
            pictures: saved.is_some_and(|it| it.server.pictures || local.offers_switch(it)),
            picture_note: saved.and_then(|it| local.picture_note(it)),
        }
    }

    fn start_download(
        &mut self,
        model: OllamaModel,
        transfer: impl Fn(OllamaRequest) -> bool,
    ) -> bool {
        let section = self.local_section();
        if section.busy || section.missing(model.tier()) != Some(model) {
            return false;
        }
        self.next_download += 1;
        let job = self.next_download;
        let state = if transfer(OllamaRequest::Pull(job, model)) {
            PullState::Downloading(0)
        } else {
            PullState::Failed
        };
        self.local.download = Some(Download {
            job,
            model,
            state,
            cancelling: false,
        });
        true
    }

    /// Applies `press`, sending what it asks of the brain; false when it changes nothing.
    pub(super) fn press_local(
        &mut self,
        press: LocalPress,
        send: impl Fn(SettingsOp) -> bool,
        transfer: impl Fn(OllamaRequest) -> bool,
    ) -> bool {
        if matches!(&press, LocalPress::Address(text) if *text == self.local.typed) {
            return false;
        }
        if self.local.download.is_some_and(Download::active)
            && !matches!(press, LocalPress::Pictures(_) | LocalPress::Cancel(_))
        {
            return false;
        }
        let saved = self.local.saved.as_ref().map(|saved| saved.server.clone());
        if !matches!(
            press,
            LocalPress::UseForChat(_) | LocalPress::Shown | LocalPress::Discover
        ) {
            self.local.starting_chat = false;
        }
        // Another press answers a refused save's reason.
        if !matches!(press, LocalPress::Shown | LocalPress::Discover)
            && self.notice_slot == Some(Slot::LocalServer)
        {
            self.clear_primary_notice();
        }
        match press {
            LocalPress::Discover => {
                if self.local.entry != Entry::Automatic
                    || saved.is_some()
                    || !self.local.typed.is_empty()
                    || self.view.is_none()
                {
                    return false;
                }
                self.local.typed = LoopbackAddress::OLLAMA.to_string();
                self.read_local(LoopbackAddress::OLLAMA, send)
            }
            LocalPress::Download(model) => self.start_download(model, transfer),
            LocalPress::Cancel(job) => {
                let Some(download) = self
                    .local
                    .download
                    .as_mut()
                    .filter(|d| d.job == job && d.active() && !d.cancelling)
                else {
                    return false;
                };
                download.cancelling = transfer(OllamaRequest::Cancel(job));
                download.cancelling
            }
            LocalPress::UseForChat(model) => {
                let section = self.local_section();
                if section.busy || section.use_for_chat != Some(model) {
                    return false;
                }
                if saved.is_some() {
                    return self.send_local(SettingsOp::CheckLocalServer, Slot::LocalServer, &send);
                }
                self.local.starting_chat = self.pick_local(
                    LoopbackAddress::OLLAMA,
                    LocalModelId::new(model.tag()).expect("catalog tag"),
                    send,
                );
                self.local.starting_chat
            }
            LocalPress::Address(text) => {
                self.local.entry = Entry::Manual;
                self.local.download = None;
                self.local.typed = text;
                true
            }
            // Another server's list would take the place of the one being saved.
            LocalPress::Find if self.local_saving() => false,
            LocalPress::Find => {
                let address = self.local.address();
                if address.is_none() {
                    self.local.entry = Entry::Invalid;
                }
                address.is_none_or(|address| self.read_local(address, send))
            }
            LocalPress::Shown => {
                let unread = self.local.found().is_none();
                saved.is_some_and(|saved| unread && self.read_local(saved.address, send))
            }
            LocalPress::Check => saved.is_some_and(|saved| {
                !self.local.reading()
                    && self.send_local(SettingsOp::CheckLocalServer, Slot::LocalRead, &send)
                    && self.read_local(saved.address, send)
            }),
            LocalPress::Pick(address, model) => self.pick_local(address, model, send),
            LocalPress::Pictures(server) => {
                // The yes is to the server and model the user saw, so to no other.
                let same = saved.is_some_and(|saved| {
                    let pictures = server.pictures;
                    saved.pictures != pictures && LocalServer { pictures, ..saved } == server
                });
                let allowed = self.local.saved.as_ref().is_some_and(|it| {
                    it.state == LocalServerState::Ready { pictures: true }
                        && self.local.offers_switch(it)
                });
                same && (!server.pictures || allowed) && self.save_local(Some(server), send)
            }
            LocalPress::Remove => saved.is_some() && self.save_local(None, send),
        }
    }

    fn pick_local(
        &mut self,
        address: LoopbackAddress,
        model: LocalModelId,
        send: impl Fn(SettingsOp) -> bool,
    ) -> bool {
        let found = self.local.found().and_then(|found| found.as_ref().ok());
        let listed = found.is_some_and(|list| {
            list.rows
                .iter()
                .any(|row| row.model == model && !row.remote && !above(list.memory, row.tier))
        });
        if self.local.address() != Some(address)
            || !listed
            || self
                .local
                .saved
                .as_ref()
                .is_some_and(|saved| saved.server.model == model)
        {
            return false;
        }
        self.save_local(
            Some(LocalServer {
                address,
                model,
                pictures: false,
            }),
            send,
        )
    }

    fn read_local(&mut self, address: LoopbackAddress, send: impl Fn(SettingsOp) -> bool) -> bool {
        if self.local.asked == Some(address) {
            return false;
        }
        let asked = self.send_local(SettingsOp::ListLocalModels(address), Slot::LocalRead, &send);
        if asked {
            if self.local.entry == Entry::Interrupted {
                self.local.entry = Entry::Manual;
            }
            self.local.asked = Some(address);
        }
        asked
    }

    fn save_local(
        &mut self,
        server: Option<LocalServer>,
        send: impl Fn(SettingsOp) -> bool,
    ) -> bool {
        !self.local_saving()
            && self.send_local(SettingsOp::SetLocalServer(server), Slot::LocalServer, &send)
    }

    fn send_local(
        &mut self,
        op: SettingsOp,
        slot: Slot,
        send: &impl Fn(SettingsOp) -> bool,
    ) -> bool {
        if self.view.is_none() || !send(op) {
            return false;
        }
        self.pending.push_back(Pending {
            slot,
            failed: false,
            reset_draft: false,
        });
        true
    }
}

#[cfg(test)]
mod tests;

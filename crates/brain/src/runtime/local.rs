//! The model server on this computer the local route answers on: its endpoint, model and
//! generation tag, whether its model takes pictures, and the fence every engine built for it
//! holds. A check makes it Ready: a bounded `/v1/models` read that must list the saved model. One
//! starts for the saved server as the brain starts, as its settings change, when the user asks and
//! when a turn comes to one that isn't Ready, and none while [`LOCAL_CHAT`] is off (docs/development/engines.md, "The local server's check").
//!
//! [`LOCAL_CHAT`]: kumochi_protocol::constants::LOCAL_CHAT

use std::cmp::Reverse;

use kumochi_protocol::frame::{self, Pipe};
use kumochi_protocol::local_tier::{LocalTier, Memory, fitting};
use kumochi_protocol::message::{
    ConnectionKind, ControlToShell, ErrorKey, LocalModelId, LocalModelList, LocalModelRow,
    LocalServerState, LocalServerView, LoopbackAddress, ModelInfo, ModelSlug, OllamaCatalog,
    OllamaModel, OllamaReply, OllamaRequest, PullState, UserError,
};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use super::account::Event;
use super::{Brain, Full, Link};
use crate::connections::local::catalog::{self, CATALOG_DEADLINE, Listed};
use crate::connections::local::endpoint::LoopbackEndpoint;
use crate::connections::local::{Failure, Named, named};
use crate::connections::model::budget::Budget;
use crate::connections::model::fence::Fence;
use crate::context::window::Window;
use crate::coordinator::{Availability, BuildKey, Input, LocalArrival, Ready, Served};
use crate::engines::local::LocalEngine;
use crate::engines::{self, Cancel, Engine, RunRequest};

/// The most models Settings is sent to pick from [guess].
const MAX_ROWS: usize = 64;

/// One configured local server. A new endpoint or model is a new server with another name.
#[derive(Debug)]
pub(super) struct LocalServer {
    endpoint: LoopbackEndpoint,
    model: LocalModelId,
    /// The server confirmed image input, independently of the user's permission.
    vision: bool,
    /// Both the server and the user said yes.
    pictures: bool,
    /// Its model's context size, when its list gives one; a run asks for it otherwise.
    context: Option<u32>,
    pub(super) fence: Fence,
}

impl LocalServer {
    fn is(&self, saved: &SavedServer) -> bool {
        self.endpoint == saved.endpoint && self.model == saved.model
    }

    /// Whether this is the server `local` arrived under.
    fn matches(&self, local: &LocalArrival) -> bool {
        self.arrival().same_server(local)
    }

    fn arrival(&self) -> LocalArrival {
        arrival(self.endpoint, &self.model)
    }

    fn name(&self) -> Named {
        named(self.endpoint, &self.model)
    }

    /// Its one model, under its tag, listed as taking pictures only while it does.
    fn ready(&self) -> Ready {
        let Named { slug, tag } = self.name();
        Ready {
            connection: tag,
            models: vec![listing(slug.clone(), &self.model)],
            images: Some(self.pictures.then_some(slug).into_iter().collect()),
            #[cfg(any(test, debug_assertions, feature = "gate-fixture"))]
            trusted_draw: false,
        }
    }
}

/// What a turn that arrives while the server at `endpoint` is saved with `model` carries of it.
fn arrival(endpoint: LoopbackEndpoint, model: &LocalModelId) -> LocalArrival {
    LocalArrival {
        tag: named(endpoint, model).tag.0,
        endpoint,
        model: model.clone(),
        screen: false,
        served: None,
    }
}

/// How the shell lists `model`, by the name its choices use and never its id.
fn listing(slug: ModelSlug, model: &LocalModelId) -> ModelInfo {
    ModelInfo {
        slug,
        display_name: model.shown(),
        supported_efforts: None,
    }
}

/// The suggested model `model` is, by its whole name: a longer one can be shown as the same.
fn suggested(model: &LocalModelId) -> Option<LocalTier> {
    LocalTier::named(model.own_name())
}

/// The server its saved settings name, at an endpoint that may be opened.
#[derive(Debug)]
pub(super) struct SavedServer {
    pub(super) endpoint: LoopbackEndpoint,
    pub(super) model: LocalModelId,
    /// Whether the user said yes to sending it pictures. Not part of the server's identity: the
    /// model list can only take it back, and turning it off takes effect before any check answers.
    pub(super) pictures: bool,
}

/// A check that hasn't answered: the server it checks, under its own fence.
#[derive(Debug)]
struct LocalCheck {
    generation: u64,
    saved: SavedServer,
    fence: Fence,
    task: JoinHandle<()>,
}

/// A model list Settings asked for that hasn't arrived. Dropping it closes its connection.
#[derive(Debug)]
struct ListRead {
    generation: u64,
    /// The connection that asked.
    epoch: u64,
    address: LoopbackAddress,
    _reading: Cancel,
}

#[derive(Debug)]
struct Pull {
    job: u64,
    updates: watch::Receiver<PullState>,
    fence: Fence,
    _work: Cancel,
}

impl Drop for Pull {
    fn drop(&mut self) {
        self.fence.revoke();
    }
}

/// Where and under which fence a turn may ask the server, with the context size its list gave.
type Asked = Result<(LoopbackEndpoint, Fence, Option<u32>), UserError>;

/// A turn whose server isn't Ready: the server it arrived under, and where its question waits.
#[derive(Debug)]
struct Waiting {
    local: LocalArrival,
    asked: oneshot::Sender<Asked>,
}

/// The local server, if one is Ready, and the check that hasn't answered, if any.
#[derive(Debug)]
pub(super) struct Local {
    pub(super) server: Option<LocalServer>,
    /// What a choice of the saved server names it by, whether or not it answers now; none while
    /// no server is saved at an address this build allows.
    pub(super) slug: Option<ModelSlug>,
    /// The model the shell was last told stands in for a default none is saved for.
    pub(super) implied: Option<ModelSlug>,
    check: Option<LocalCheck>,
    /// The turn's question that waits for the check, answered by how the check ends.
    waiting: Option<Waiting>,
    list: Option<ListRead>,
    pull: Option<Pull>,
    /// Numbers the checks and list reads, so an answer counts only for the one still out.
    generation: u64,
    /// The settings write in flight saves or removes the server.
    pub(super) saving: bool,
    /// Opens a saved address, or says why this build doesn't; only a test replaces it.
    pub(super) endpoint: fn(LoopbackAddress) -> Result<LoopbackEndpoint, Failure>,
}

impl Default for Local {
    fn default() -> Self {
        Self {
            server: None,
            slug: None,
            implied: None,
            check: None,
            waiting: None,
            list: None,
            pull: None,
            saving: false,
            generation: 0,
            endpoint: LoopbackEndpoint::configured,
        }
    }
}

impl Local {
    /// Ends the check that hasn't answered, so its answer never counts.
    fn cancel_check(&mut self) {
        if let Some(check) = self.check.take() {
            check.fence.revoke();
            check.task.abort();
        }
    }

    /// Ends every read of a server's lists.
    pub(super) fn stop(&mut self) {
        self.cancel_check();
        self.list = None;
        self.stop_pull();
    }

    pub(super) fn stop_pull(&mut self) {
        self.pull = None;
    }

    pub(super) async fn next_pull(&mut self) -> ControlToShell {
        let Some(pull) = self.pull.as_mut() else {
            return std::future::pending().await;
        };
        let job = pull.job;
        let state = if pull.updates.changed().await.is_ok() {
            *pull.updates.borrow_and_update()
        } else {
            PullState::Interrupted
        };
        if !matches!(state, PullState::Downloading(_) | PullState::Checking) {
            self.stop_pull();
        }
        ControlToShell::Ollama(OllamaReply::Progress(job, state))
    }

    /// Revokes the server, so nothing built for it connects, writes or reads again.
    fn retire(&mut self) {
        if let Some(old) = self.server.take() {
            old.fence.revoke();
        }
    }
}

/// What Settings is sent of `rows`: as many as [`MAX_ROWS`] and the control pipe's frame hold. When
/// some are left out, `saved` comes first, then the suggested models from the strongest down.
fn cut(
    address: LoopbackAddress,
    mut list: LocalModelList,
    saved: Option<&LocalModelId>,
) -> ControlToShell {
    let told = |list: &LocalModelList| ControlToShell::LocalModels {
        address,
        result: Ok(list.clone()),
    };
    let fits = |list: &LocalModelList| {
        list.rows.len() <= MAX_ROWS && frame::encode(&told(list), Pipe::Control).is_ok()
    };
    if !fits(&list) {
        list.more = true;
        list.rows.sort_by_key(|row| {
            let download = address == LoopbackAddress::OLLAMA
                && OllamaModel::ALL
                    .iter()
                    .any(|file| file.tag() == row.model.as_str());
            (Some(&row.model) != saved, !download, Reverse(row.tier))
        });
        list.rows.truncate(MAX_ROWS);
        while !fits(&list) && list.rows.pop().is_some() {}
    }
    told(&list)
}

impl Brain {
    pub(super) fn ollama(
        &mut self,
        request: OllamaRequest,
        link: &mut Link<'_, '_>,
    ) -> Result<(), Full> {
        let (job, state) = match request {
            OllamaRequest::Cancel(job) => {
                if self.local.pull.as_ref().is_none_or(|pull| pull.job != job) {
                    return Ok(());
                }
                self.local.stop_pull();
                (job, PullState::Cancelled)
            }
            OllamaRequest::Pull(job, model) => {
                if !self.erase_fenced()
                    && self.local.pull.is_none()
                    && let Ok(endpoint) = (self.local.endpoint)(LoopbackAddress::OLLAMA)
                {
                    let tuning = self.config.model_tuning();
                    let (send, updates) = watch::channel(PullState::Downloading(0));
                    let fence = Fence::default();
                    let guard = fence.clone();
                    let work = Cancel::spawn(None, async move {
                        let download = async {
                            let memory =
                                tokio::task::spawn_blocking(crate::platform::installed_memory)
                                    .await
                                    .unwrap_or(Memory::Unknown);
                            if !fitting(memory).contains(&model.tier()) {
                                return PullState::Failed;
                            }
                            catalog::pull::download(endpoint, &guard, model, tuning, |state| {
                                send.send_if_modified(|last| {
                                    if *last == state || matches!((*last, state), (PullState::Downloading(a), PullState::Downloading(b)) if model.percent(a) == model.percent(b)) {
                                        return false;
                                    }
                                    *last = state;
                                    true
                                });
                            }).await
                        };
                        let result = tokio::time::timeout(tuning.ollama_download, download)
                            .await
                            .unwrap_or(PullState::Interrupted);
                        send.send_replace(result);
                    });
                    self.local.pull = Some(Pull {
                        job,
                        updates,
                        fence,
                        _work: work,
                    });
                    return Ok(());
                }
                (job, PullState::Failed)
            }
        };
        link.control(&ControlToShell::Ollama(OllamaReply::Progress(job, state)))
    }

    /// Reads what the server at `endpoint` lists for the connection `epoch`, in place of any list
    /// still being read.
    pub(super) fn list_local_models(
        &mut self,
        address: LoopbackAddress,
        endpoint: LoopbackEndpoint,
        epoch: u64,
    ) {
        self.local.generation += 1;
        let generation = self.local.generation;
        let events = self.account.reads_tx.clone();
        let reading = Cancel::spawn(None, async move {
            let (fence, budget) = (Fence::default(), Budget::default());
            let offers = if address == LoopbackAddress::OLLAMA {
                catalog::pull::discover(endpoint, &fence).await
            } else {
                catalog::offers(endpoint, &fence, &budget, CATALOG_DEADLINE)
                    .await
                    .map(|rows| (rows, None))
            };
            let memory = tokio::task::spawn_blocking(crate::platform::installed_memory);
            let memory = memory.await.unwrap_or(Memory::Unknown);
            let result = offers.map_err(Failure::user_error).map(|(offers, ollama)| {
                let rows = offers.into_iter().map(|offered| LocalModelRow {
                    tier: suggested(&offered.model),
                    name: offered.model.shown(),
                    model: offered.model,
                    text_only: offered.text_only,
                    remote: offered.remote,
                });
                (
                    LocalModelList {
                        rows: rows.collect(),
                        more: false,
                        memory,
                    },
                    ollama,
                )
            });
            events.send(Event::LocalListed { generation, result }).ok();
        });
        self.local.list = Some(ListRead {
            generation,
            epoch,
            address,
            _reading: reading,
        });
    }

    /// Answers the connection that asked for the list, if it's still here and asked for no other.
    pub(super) fn local_listed(
        &mut self,
        generation: u64,
        result: Result<(LocalModelList, Option<OllamaCatalog>), UserError>,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let read = self
            .local
            .list
            .take_if(|read| read.generation == generation);
        let Some((read, link)) = read.filter(|read| read.epoch == self.epoch).zip(link) else {
            return Ok(());
        };
        let address = read.address;
        let saved = self.config.local_server().map(|saved| saved.model);
        link.control(&match result {
            Ok((list, ollama)) => match (cut(address, list, saved.as_ref()), ollama) {
                (
                    ControlToShell::LocalModels {
                        result: Ok(list), ..
                    },
                    Some(catalog),
                ) => ControlToShell::Ollama(OllamaReply::List(list, catalog)),
                (other, _) => other,
            },
            Err(reason) => ControlToShell::LocalModels {
                address,
                result: Err(reason),
            },
        })
    }

    /// A local run's engine: only on the server whose tag the run's route carries, so a run never
    /// reaches a server that replaced its own.
    pub(super) fn local_engine(&self, request: &RunRequest) -> Box<dyn Engine> {
        self.local_engine_on(self.coordinator.local_tag(request).as_ref())
    }

    /// The engine for a local run admitted under `local`: a real one only while the server here
    /// is still the one the run arrived under, so a server that replaced it under the same tag
    /// never reaches the run's request.
    pub(super) fn local_engine_on(&self, local: Option<&LocalArrival>) -> Box<dyn Engine> {
        match self
            .local
            .server
            .as_ref()
            .zip(local)
            .filter(|(server, local)| server.matches(local))
            .and_then(|(server, local)| Some((server, local.served.as_ref()?)))
        {
            Some((server, said)) => Box::new(LocalEngine::new(
                server.endpoint,
                server.name().slug,
                said.name.clone(),
                said.window.answer(),
                said.thinking,
                Budget::default(),
                server.fence.clone(),
            )),
            None if local.is_some() => Box::new(engines::Unserved(engines::EngineFailure::Access(
                Some(ErrorKey::LocalMoved.into()),
            ))),
            None => Box::new(engines::Unserved::model_unavailable()),
        }
    }

    /// Checks the server the settings name, or removes the local server when they name none. While
    /// the switch is off its address is refused, so it's never contacted.
    pub(super) fn check_saved_server(
        &mut self,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let saved = self.config.local_server().map(|saved| {
            let endpoint = (self.local.endpoint)(saved.address)?;
            Ok(SavedServer {
                endpoint,
                model: saved.model,
                pictures: saved.pictures,
            })
        });
        match saved.transpose() {
            Ok(saved) => self.check_local_server(saved, link),
            Err(failure) => {
                let failure: Failure = failure;
                self.local.slug = None;
                self.local.waiting = None;
                self.coordinator.set_local_arrival(None);
                self.report_local(
                    Availability::Unavailable(failure.user_error()),
                    link.as_deref_mut(),
                )?;
                self.tell_local(link)
            }
        }
    }

    /// Checks the saved server unless it's Ready or being checked: a hold for it was refused, and it may
    /// have started since its last check.
    pub(super) fn look_for_server(&mut self, link: &mut Link<'_, '_>) -> Result<(), Full> {
        if self.local.server.is_some() || self.local.check.is_some() {
            return Ok(());
        }
        self.check_saved_server(Some(link))
    }

    /// Checks `saved` against its server, or removes the local server with `None`, and tells the
    /// shell where it stands.
    pub(super) fn check_local_server(
        &mut self,
        saved: Option<SavedServer>,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        self.start_check(saved, link.as_deref_mut())?;
        self.tell_local(link)
    }

    /// Tells the shell which server is saved, where it stands and the model it names.
    pub(super) fn tell_local(&mut self, mut link: Option<&mut Link<'_, '_>>) -> Result<(), Full> {
        self.tell_implied_default(link.as_deref_mut())?;
        let Some(link) = link else {
            return Ok(());
        };
        link.control(&ControlToShell::LocalServer(self.local_view()))?;
        let models = self.local_models();
        let sent = link.catalogs[ConnectionKind::LocalChat].as_ref();
        if sent.map_or(models.is_empty(), |(sent, _)| *sent == models) {
            return Ok(());
        }
        self.send_models(link, ConnectionKind::LocalChat, models)
    }

    /// The saved server's one model, whether or not it answers now, so a choice of it keeps its name
    /// while it's checked or not running.
    fn local_models(&self) -> Vec<ModelInfo> {
        let saved = self.local.slug.clone().zip(self.config.local_server());
        saved
            .map(|(slug, saved)| listing(slug, &saved.model))
            .into_iter()
            .collect()
    }

    fn local_view(&self) -> Option<LocalServerView> {
        let server = self.config.local_server()?;
        let state = match self.coordinator.availability_of(ConnectionKind::LocalChat) {
            _ if self.local.check.is_some() => LocalServerState::Checking,
            Availability::Finding => LocalServerState::Checking,
            Availability::Ready(_) => LocalServerState::Ready {
                pictures: self
                    .local
                    .server
                    .as_ref()
                    .is_some_and(|server| server.vision),
            },
            Availability::Unavailable(reason) => LocalServerState::Unavailable(reason.clone()),
        };
        Some(LocalServerView { server, state })
    }

    /// A check ends the one before it. Another server retires the current one at once; only an
    /// unchanged one keeps serving while it's checked.
    fn start_check(
        &mut self,
        saved: Option<SavedServer>,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        self.local.cancel_check();
        self.local.generation += 1;
        self.local.slug = saved
            .as_ref()
            .map(|saved| named(saved.endpoint, &saved.model).slug);
        let now = saved.as_ref();
        let now = now.map(|saved| arrival(saved.endpoint, &saved.model));
        // A turn waits only for its own server.
        self.local.waiting.take_if(|waiting| {
            let same = now
                .as_ref()
                .is_some_and(|now| now.same_server(&waiting.local));
            !same
        });
        self.coordinator.set_local_arrival(now);
        let Some(saved) = saved else {
            self.local.retire();
            return self.report_local(Availability::Unavailable(ErrorKey::LocalOff.into()), link);
        };
        let unchanged = self
            .local
            .server
            .as_ref()
            .is_some_and(|server| server.is(&saved));
        let (generation, pictures) = (self.local.generation, saved.pictures);
        let fence = Fence::default();
        let probe = fence.clone();
        let events = self.account.reads_tx.clone();
        let (endpoint, model) = (saved.endpoint, saved.model.clone());
        let task = tokio::spawn(async move {
            let budget = Budget::default();
            let result = catalog::check(endpoint, &probe, &budget, &model).await;
            events.send(Event::LocalChecked { generation, result }).ok();
        });
        self.local.check = Some(LocalCheck {
            generation,
            saved,
            fence,
            task,
        });
        if unchanged && !pictures {
            return self.withdraw_local_pictures(link);
        }
        if unchanged {
            return Ok(());
        }
        self.local.retire();
        self.report_local(Availability::Finding, link)
    }

    pub(super) fn withdraw_local_pictures(
        &mut self,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        if let Some(check) = &mut self.local.check {
            check.saved.pictures = false;
        }
        if let Some(server) = self.local.server.as_mut().filter(|server| server.pictures) {
            server.vision = false;
            server.pictures = false;
            let ready = server.ready();
            self.report_local(Availability::Ready(ready), link)?;
        }
        Ok(())
    }

    /// Only the current check counts. A model needs both permission and confirmed image input.
    pub(super) fn local_checked(
        &mut self,
        generation: u64,
        result: Result<(Listed, Option<u32>), Failure>,
        mut link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let Some(check) = self
            .local
            .check
            .take_if(|check| check.generation == generation)
        else {
            return Ok(());
        };
        self.settle_check(check, result, link.as_deref_mut())?;
        if let Some(Waiting { local, asked }) = self.local.waiting.take() {
            asked.send(self.asked(&local)).ok();
        }
        self.tell_local(link)
    }

    fn settle_check(
        &mut self,
        LocalCheck { saved, fence, .. }: LocalCheck,
        result: Result<(Listed, Option<u32>), Failure>,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let reason = match result {
            Ok((Listed::No, _)) => ErrorKey::LocalModelGone.into(),
            Ok((listed, context)) => {
                let vision = listed == Listed::Yes;
                let pictures = saved.pictures && vision && !self.changing_local_server();
                let server = match self
                    .local
                    .server
                    .as_mut()
                    .filter(|server| server.is(&saved))
                {
                    Some(server) => {
                        (server.vision, server.context) = (vision, context);
                        if server.pictures == pictures {
                            return Ok(());
                        }
                        server.pictures = pictures;
                        server
                    }
                    None => self.local.server.insert(LocalServer {
                        endpoint: saved.endpoint,
                        model: saved.model,
                        vision,
                        pictures,
                        context,
                        fence,
                    }),
                };
                let ready = server.ready();
                return self.report_local(Availability::Ready(ready), link);
            }
            Err(failure) => failure.user_error(),
        };
        self.local.retire();
        self.report_local(Availability::Unavailable(reason), link)
    }

    /// Where `local`'s server may be asked now, or why it can't be.
    fn asked(&self, local: &LocalArrival) -> Asked {
        if let Some(server) = self.local.server.as_ref()
            && server.matches(local)
        {
            return Ok((server.endpoint, server.fence.clone(), server.context));
        }
        match self.coordinator.availability_of(ConnectionKind::LocalChat) {
            Availability::Unavailable(reason) => Err(reason.clone()),
            Availability::Ready(_) | Availability::Finding => Err(ErrorKey::LocalMoved.into()),
        }
    }

    /// Asks the server `local` names whether its model runs on this computer and how large its context
    /// is, for the build `key`, and answers [`Input::LocalSized`]. One that isn't Ready is checked
    /// first, since it may have started since its last check. Dropping the [`Cancel`] ends the question
    /// and closes its connection.
    pub(super) fn size_local(
        &mut self,
        key: BuildKey,
        local: LocalArrival,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<Cancel, Full> {
        let (model, inputs) = (local.model.clone(), self.inputs_tx.clone());
        let picture = local.screen;
        let (answer, asked) = oneshot::channel();
        if self.local.server.is_some() {
            answer.send(self.asked(&local)).ok();
        } else {
            self.local.waiting = Some(Waiting {
                local,
                asked: answer,
            });
        }
        let question = Cancel::spawn(None, async move {
            let said = match asked.await {
                Ok(Ok((endpoint, fence, listed))) => {
                    let budget = Budget::default();
                    let said =
                        catalog::sized(endpoint, &fence, &budget, &model, listed, picture).await;
                    said.map_err(Failure::user_error)
                }
                Ok(Err(reason)) => Err(reason),
                Err(_) => Err(ErrorKey::LocalMoved.into()),
            };
            let served = said.map(|(name, size, thinking, vision)| Served {
                name,
                window: Window::of(size),
                thinking,
                vision,
            });
            inputs.send(Input::LocalSized { key, served }).ok();
        });
        if self.local.waiting.is_some() && self.local.check.is_none() {
            self.check_saved_server(link)?;
        }
        Ok(question)
    }

    /// Tells the coordinator what the local route can do now, its hold fence applied first.
    fn report_local(
        &mut self,
        now: Availability,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let input = Input::Engines(ConnectionKind::LocalChat, now);
        self.hold_fence(&input);
        let effects = self
            .coordinator
            .handle(input)
            .expect("availability is never stale");
        self.apply(effects, link).map_err(|_| Full)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
impl Local {
    /// How many checks and list reads have started.
    pub(super) fn checks(&self) -> u64 {
        self.generation
    }
}

#[cfg(test)]
impl Brain {
    /// Replaces the local server, or removes it with `None`, without a check: the old one's
    /// fence is revoked first, so nothing built for it connects, writes or reads again, and only
    /// then is the change reported, its hold fence applied before this returns. Its runs arrive as if
    /// the server had already said its context size, so they ask it nothing first.
    pub(super) fn set_local_server(
        &mut self,
        server: Option<(LoopbackEndpoint, LocalModelId)>,
    ) -> Result<(), Full> {
        self.set_sized_local_server(server, 32_768)
    }

    pub(super) fn set_sized_local_server(
        &mut self,
        server: Option<(LoopbackEndpoint, LocalModelId)>,
        context: u32,
    ) -> Result<(), Full> {
        self.local.cancel_check();
        self.local.retire();
        self.local.slug = server
            .as_ref()
            .map(|(endpoint, model)| named(*endpoint, model).slug);
        let Some((endpoint, model)) = server else {
            self.local.waiting = None;
            self.coordinator.set_local_arrival(None);
            return self.report_local(Availability::Unavailable(ErrorKey::LocalOff.into()), None);
        };
        let ready = self
            .local
            .server
            .insert(LocalServer {
                endpoint,
                model,
                vision: false,
                pictures: false,
                context: Some(context),
                fence: Fence::default(),
            })
            .ready();
        self.report_local(Availability::Ready(ready), None)?;
        let arrival = self.local.server.as_ref().map(|server| LocalArrival {
            served: Some(Served {
                name: server.model.clone(),
                window: Window::of(server.context),
                thinking: crate::connections::chat::request::Thinking::Unsaid,
                vision: false,
            }),
            ..server.arrival()
        });
        self.coordinator.set_local_arrival(arrival);
        Ok(())
    }
}

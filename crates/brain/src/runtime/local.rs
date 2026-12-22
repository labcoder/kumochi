//! The model server on this computer the local route answers on: its endpoint, model and
//! generation tag, whether its model takes pictures, and the fence every engine built for it
//! holds. A check makes it Ready: a bounded `/v1/models` read that must list the saved model. One
//! starts for the saved server as the brain starts, as its settings change and when the user asks,
//! and none while [`LOCAL_CHAT`] is off (docs/development/engines.md, "The local server's check").
//!
//! [`LOCAL_CHAT`]: kumochi_protocol::constants::LOCAL_CHAT

use kumochi_protocol::message::{
    ConnectionKind, ControlToShell, ErrorKey, LocalModelId, LocalServerState, LocalServerView,
    LoopbackAddress, MAX_MODEL_NAME_CHARS, ModelInfo, ModelName, ModelSlug,
};
use tokio::task::JoinHandle;

use super::account::Event;
use super::{Brain, Full, Link};
use crate::connections::local::catalog::{self, Listed};
use crate::connections::local::endpoint::LoopbackEndpoint;
use crate::connections::local::{Failure, Named, named};
use crate::connections::model::budget::Budget;
use crate::connections::model::fence::Fence;
use crate::context::window::Window;
use crate::coordinator::{Availability, Input, LocalArrival, Ready};
use crate::engines::local::LocalEngine;
use crate::engines::{self, Engine, RunRequest};

/// One configured local server. A new endpoint or model is a new server with another name.
#[derive(Debug)]
pub(super) struct LocalServer {
    endpoint: LoopbackEndpoint,
    model: LocalModelId,
    /// Its saver says its model takes pictures, and its list didn't say it reads text alone.
    pictures: bool,
    size: ContextSize,
    pub(super) fence: Fence,
}

impl LocalServer {
    fn is(&self, saved: &SavedServer) -> bool {
        self.endpoint == saved.endpoint && self.model == saved.model
    }

    /// Whether this is the server `local` arrived under: its tag, endpoint and model all.
    fn matches(&self, local: &LocalArrival) -> bool {
        self.name().tag.0 == local.tag
            && self.endpoint == local.endpoint
            && self.model == local.model
    }

    /// What a turn that arrives now carries of it.
    fn arrival(&self) -> LocalArrival {
        LocalArrival {
            tag: self.name().tag.0,
            endpoint: self.endpoint,
            model: self.model.clone(),
            screen: false,
            window: self.size.window(),
        }
    }

    fn name(&self) -> Named {
        named(self.endpoint, &self.model)
    }

    /// Its one model, under its tag, listed as taking pictures only while it does.
    fn ready(&self) -> Ready {
        let Named { slug, tag } = self.name();
        Ready {
            connection: tag,
            models: vec![ModelInfo {
                slug: slug.clone(),
                display_name: shown(&self.model),
                supported_efforts: None,
            }],
            images: Some(self.pictures.then_some(slug).into_iter().collect()),
            #[cfg(any(test, debug_assertions, feature = "gate-fixture"))]
            trusted_draw: false,
        }
    }
}

/// What a server says its model's context size is, in tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextSize {
    /// From its model list.
    Listed(u32),
    /// Its list gives none, so this is what the model was last found loaded with, if it was.
    Loaded(Option<u32>),
}

impl ContextSize {
    fn window(self) -> Window {
        match self {
            Self::Listed(size) => Window::of(Some(size)),
            Self::Loaded(size) => Window::of(size),
        }
    }
}

/// What the picker shows for `model`: its id, or only the file's name when the id is a path, cut to
/// fit a [`ModelName`].
fn shown(model: &LocalModelId) -> ModelName {
    let id = model.as_str();
    let name = id
        .rsplit(['/', '\\'])
        .find(|part| is_path(id) && !part.trim().is_empty())
        .unwrap_or(id);
    let cut: String = name.trim().chars().take(MAX_MODEL_NAME_CHARS).collect();
    ModelName::new(&cut).expect("a checked id's part is one line and not all spaces")
}

/// Whether `id` names a file by its path, whose folders can hold the user's name: rooted, relative,
/// on a drive, or a model file's own. An Ollama name's slashes separate its registry and namespace,
/// and its list gives every name a tag, so none reads as one.
fn is_path(id: &str) -> bool {
    let drive = id.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && id.as_bytes().get(1) == Some(&b':');
    id.starts_with(['/', '~'])
        || id.starts_with("./")
        || id.starts_with("../")
        || id.contains('\\')
        || drive
        || id.to_ascii_lowercase().ends_with(".gguf")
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
            saving: false,
            generation: 0,
            endpoint: LoopbackEndpoint::configured,
        }
    }
}

impl Local {
    /// Ends the check that hasn't answered, so its answer never counts.
    pub(super) fn cancel_check(&mut self) {
        if let Some(check) = self.check.take() {
            check.fence.revoke();
            check.task.abort();
        }
    }

    /// Revokes the server, so nothing built for it connects, writes or reads again.
    fn retire(&mut self) {
        if let Some(old) = self.server.take() {
            old.fence.revoke();
        }
    }
}

impl Brain {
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
        {
            Some((server, local)) => Box::new(LocalEngine::new(
                server.endpoint,
                server.name().slug,
                server.model.clone(),
                local.window.answer(),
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
                self.report_local(
                    Availability::Unavailable(failure.user_error()),
                    link.as_deref_mut(),
                )?;
                self.tell_local(link)
            }
        }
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

    /// Tells the shell which server is saved and where it stands.
    pub(super) fn tell_local(&mut self, mut link: Option<&mut Link<'_, '_>>) -> Result<(), Full> {
        self.tell_implied_default(link.as_deref_mut())?;
        let Some(link) = link else {
            return Ok(());
        };
        link.control(&ControlToShell::LocalServer(self.local_view()))
    }

    fn local_view(&self) -> Option<LocalServerView> {
        let server = self.config.local_server()?;
        let state = match self.coordinator.availability_of(ConnectionKind::LocalChat) {
            _ if self.local.check.is_some() => LocalServerState::Checking,
            Availability::Finding => LocalServerState::Checking,
            Availability::Ready(ready) => LocalServerState::Ready {
                pictures: ready
                    .images
                    .as_ref()
                    .is_some_and(|images| !images.is_empty()),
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
            let found = catalog::lists(endpoint, &probe, &budget, &model).await;
            let result = found.map(|(listed, _)| listed);
            let serves = matches!(result, Ok(Listed::TextOnly | Listed::Yes));
            events.send(Event::LocalChecked { generation, result }).ok();
            if let (true, Ok((_, listed))) = (serves, found) {
                let size = match listed {
                    Some(size) => ContextSize::Listed(size),
                    None => ContextSize::Loaded(
                        catalog::loaded(endpoint, &probe, &budget, &model)
                            .await
                            .unwrap_or(None),
                    ),
                };
                events.send(Event::LocalSized { generation, size }).ok();
            }
        });
        self.local.check = Some(LocalCheck {
            generation,
            saved,
            fence,
            task,
        });
        if unchanged {
            // Pictures turned off stop at once; turned on, they wait for the list.
            let server = self.local.server.as_mut().expect("an unchanged server");
            if server.pictures && !pictures {
                server.pictures = false;
                let ready = server.ready();
                return self.report_local(Availability::Ready(ready), link);
            }
            return Ok(());
        }
        self.local.retire();
        self.report_local(Availability::Finding, link)
    }

    /// A check's answer, taken once: an answer for a check that ended or was replaced changes
    /// nothing. A listed model makes the server Ready, taking pictures only when its saver says
    /// so and its list doesn't say it reads text alone; anything else retires it.
    pub(super) fn local_checked(
        &mut self,
        generation: u64,
        result: Result<Listed, Failure>,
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
        self.tell_local(link)
    }

    fn settle_check(
        &mut self,
        LocalCheck { saved, fence, .. }: LocalCheck,
        result: Result<Listed, Failure>,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let reason = match result {
            Ok(Listed::No) => ErrorKey::LocalModelGone.into(),
            Ok(listed) => {
                let pictures = saved.pictures && listed == Listed::Yes;
                let server = match self
                    .local
                    .server
                    .as_mut()
                    .filter(|server| server.is(&saved))
                {
                    Some(server) if server.pictures == pictures => return Ok(()),
                    Some(server) => {
                        server.pictures = pictures;
                        server
                    }
                    None => self.local.server.insert(LocalServer {
                        endpoint: saved.endpoint,
                        model: saved.model,
                        pictures,
                        size: ContextSize::Loaded(None),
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

    /// The context size of the server checked under `generation`, for every turn that arrives from
    /// now on; a run keeps the size it arrived with.
    pub(super) fn local_sized(&mut self, generation: u64, size: ContextSize) {
        if generation != self.local.generation {
            return;
        }
        if let Some(server) = &mut self.local.server {
            server.size = size;
            let arrival = server.arrival();
            self.coordinator.set_local_arrival(Some(arrival));
        }
    }

    /// Asks a server whose list gives no context size what its model is loaded with, once `input`
    /// completes a round that had it loaded. A server that doesn't answer keeps the size it had.
    pub(super) fn local_round_completed(&self, input: &Input) {
        let completed = matches!(
            input,
            Input::Engine {
                event: engines::TurnEvent::Finished(engines::Finish::Completed),
                ..
            }
        );
        let server = self.local.server.as_ref();
        let Some(server) = server.filter(|server| {
            completed
                && matches!(server.size, ContextSize::Loaded(_))
                && self.coordinator.answers_locally()
        }) else {
            return;
        };
        let (endpoint, fence, model) =
            (server.endpoint, server.fence.clone(), server.model.clone());
        let (generation, events) = (self.local.generation, self.account.reads_tx.clone());
        tokio::spawn(async move {
            if let Ok(size) = catalog::loaded(endpoint, &fence, &Budget::default(), &model).await {
                let size = ContextSize::Loaded(size);
                events.send(Event::LocalSized { generation, size }).ok();
            }
        });
    }

    /// Tells the coordinator what the local route can do now, its hold fence applied first.
    fn report_local(
        &mut self,
        now: Availability,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let arrival = match (&now, self.local.server.as_ref()) {
            (Availability::Ready(_), Some(server)) => Some(server.arrival()),
            _ => None,
        };
        self.coordinator.set_local_arrival(arrival);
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
impl Brain {
    /// Replaces the local server, or removes it with `None`, without a check: the old one's
    /// fence is revoked first, so nothing built for it connects, writes or reads again, and only
    /// then is the change reported, its hold fence applied before this returns.
    pub(super) fn set_local_server(
        &mut self,
        server: Option<(LoopbackEndpoint, LocalModelId)>,
    ) -> Result<(), Full> {
        self.local.retire();
        self.local.slug = server
            .as_ref()
            .map(|(endpoint, model)| named(*endpoint, model).slug);
        let Some((endpoint, model)) = server else {
            return self.report_local(Availability::Unavailable(ErrorKey::LocalOff.into()), None);
        };
        let ready = self
            .local
            .server
            .insert(LocalServer {
                endpoint,
                model,
                pictures: false,
                size: ContextSize::Listed(32_768),
                fence: Fence::default(),
            })
            .ready();
        self.report_local(Availability::Ready(ready), None)
    }
}

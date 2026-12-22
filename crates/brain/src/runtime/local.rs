//! The model server on this computer the local route answers on: its endpoint, model and
//! generation tag, whether its model takes pictures, and the fence every engine built for it
//! holds. A check makes it Ready: a bounded `/v1/models` read that must list the saved model. The
//! brain starts one for the saved server as it starts, and none while [`LOCAL_CHAT`] is off
//! (docs/development/engines.md, "The local server's check").
//!
//! [`LOCAL_CHAT`]: kumochi_protocol::constants::LOCAL_CHAT

use kumochi_protocol::message::{
    ConnectionKind, ErrorKey, LocalModelId, MAX_MODEL_NAME_CHARS, ModelInfo, ModelName, ModelSlug,
};
use tokio::task::JoinHandle;

use super::account::Event;
use super::{Brain, Full, Link};
use crate::connections::local::catalog::{self, Listed};
use crate::connections::local::endpoint::LoopbackEndpoint;
use crate::connections::local::{Failure, Named, named};
use crate::connections::model::budget::Budget;
use crate::connections::model::fence::Fence;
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
            images: self.pictures.then_some(slug).into_iter().collect(),
            #[cfg(any(test, debug_assertions, feature = "gate-fixture"))]
            trusted_draw: false,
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

/// The server its saved settings name.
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
#[derive(Debug, Default)]
pub(super) struct Local {
    pub(super) server: Option<LocalServer>,
    /// What a choice of the saved server names it by, whether or not it answers now; none while
    /// no server is saved at an address this build allows.
    pub(super) slug: Option<ModelSlug>,
    check: Option<LocalCheck>,
    generation: u64,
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
            .filter(|server| local.is_some_and(|local| server.matches(local)))
        {
            Some(server) => Box::new(LocalEngine::new(
                server.endpoint,
                server.name().slug,
                server.model.clone(),
                Budget::default(),
                server.fence.clone(),
            )),
            None if local.is_some() => Box::new(engines::Unserved(engines::EngineFailure::Access(
                Some(ErrorKey::LocalMoved.into()),
            ))),
            None => Box::new(engines::Unserved::model_unavailable()),
        }
    }

    /// Checks the server the settings saved, if they name one, at the address `endpoint` makes of
    /// its text. Called at start, before the brain serves shell requests; an address it refuses is
    /// never contacted.
    pub(super) fn check_saved_server(
        &mut self,
        endpoint: impl FnOnce(&str) -> Result<LoopbackEndpoint, Failure>,
    ) -> Result<(), Full> {
        let Some(saved) = self.config.local_server() else {
            return self.check_local_server(None, None);
        };
        match endpoint(&saved.endpoint) {
            Ok(endpoint) => self.check_local_server(
                Some(SavedServer {
                    endpoint,
                    model: saved.model,
                    pictures: saved.pictures,
                }),
                None,
            ),
            Err(failure) => {
                self.report_local(Availability::Unavailable(failure.user_error()), None)
            }
        }
    }

    /// Checks `saved` against its server, or removes the local server with `None`. A check
    /// ends the one before it. Another server retires the current one at once; only an unchanged
    /// one keeps serving while it's checked.
    pub(super) fn check_local_server(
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
            let result = catalog::lists(endpoint, &probe, &Budget::default(), &model).await;
            events.send(Event::LocalChecked { generation, result }).ok();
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
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let Some(LocalCheck { saved, fence, .. }) = self
            .local
            .check
            .take_if(|check| check.generation == generation)
        else {
            return Ok(());
        };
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

    /// Tells the coordinator what the local route can do now, its hold fence applied first.
    fn report_local(
        &mut self,
        now: Availability,
        link: Option<&mut Link<'_, '_>>,
    ) -> Result<(), Full> {
        let arrival = match (&now, self.local.server.as_ref()) {
            (Availability::Ready(_), Some(server)) => Some(LocalArrival {
                tag: server.name().tag.0,
                endpoint: server.endpoint,
                model: server.model.clone(),
                screen: false,
            }),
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
                fence: Fence::default(),
            })
            .ready();
        self.report_local(Availability::Ready(ready), None)
    }
}

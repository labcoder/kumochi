//! The default model: the models the brain's catalogs offer, and the newest one picked.

use kumochi_protocol::message::{
    ConnectionKind, Effort, ModelChoice, ModelInfo, ModelName, ModelSlug,
};

use super::{Pending, Settings, SettingsOp, Slot};

impl Settings {
    pub fn clear_models(&mut self, connection: ConnectionKind) {
        self.models.retain(|(kind, _)| *kind != connection);
        self.image_models.retain(|(kind, _)| *kind != connection);
    }

    /// Keeps `connection`'s catalog whole, in its order; an empty one takes it off offer. Which
    /// of its models take an image is unknown until [`Self::set_image_models`] says.
    pub fn set_models(&mut self, connection: ConnectionKind, models: Vec<ModelInfo>) {
        self.clear_models(connection);
        if !models.is_empty() || connection == ConnectionKind::AnthropicKey {
            self.models.push((connection, models));
            self.models.sort_unstable_by_key(|(kind, _)| match kind {
                ConnectionKind::ChatGpt => 0,
                ConnectionKind::AnthropicKey => 1,
                ConnectionKind::ClaudeCode => 2,
                ConnectionKind::LocalChat => 3,
            });
        }
    }

    pub(crate) fn has_catalog(&self, connection: ConnectionKind) -> bool {
        self.models.iter().any(|(kind, _)| *kind == connection)
    }

    /// Keeps which of `connection`'s models take an image, as the catalog just set said; `None`
    /// makes every one unknown.
    pub fn set_image_models(&mut self, connection: ConnectionKind, models: Option<Vec<ModelSlug>>) {
        self.image_models.retain(|(kind, _)| *kind != connection);
        if let Some(models) = models {
            self.image_models.push((connection, models));
        }
    }

    /// Whether `choice`'s model takes an image: `None` while its connection's newest
    /// catalog doesn't say, which is unknown, never no.
    pub fn takes_images(&self, choice: &ModelChoice) -> Option<bool> {
        self.image_models
            .iter()
            .find(|(kind, _)| *kind == choice.connection)
            .map(|(_, models)| models.contains(&choice.model))
    }

    /// Every model on offer, in fixed connection order and each catalog's own model order.
    pub fn model_choices(&self) -> impl Iterator<Item = (ConnectionKind, &ModelInfo)> {
        self.models
            .iter()
            .flat_map(|(connection, models)| models.iter().map(move |model| (*connection, model)))
    }

    /// The newest default model the user chose: the one queued, else the saved one.
    pub fn default_model_choice(&self) -> Option<&ModelChoice> {
        self.model_queued
            .as_ref()
            .or_else(|| self.view.as_ref()?.default_model.as_ref())
    }

    /// The newest default model's name as its catalog lists it; none while no catalog does.
    pub fn default_model_name(&self) -> Option<&ModelName> {
        let choice = self.default_model_choice()?;
        self.model_choices()
            .find(|(connection, model)| {
                *connection == choice.connection && model.slug == choice.model
            })
            .map(|(_, model)| &model.display_name)
    }

    /// Whether `choice`, a thread's own, is another model than the newest default. The effort
    /// isn't compared: it doesn't change which model a turn reaches.
    pub fn own_model(&self, choice: Option<&ModelChoice>) -> bool {
        choice.is_some_and(|choice| {
            self.default_model_choice().is_none_or(|default| {
                default.connection != choice.connection || default.model != choice.model
            })
        })
    }

    /// Whether a default model change waits for the brain's answer.
    pub fn model_saving(&self) -> bool {
        self.model_queued.is_some()
    }

    /// Whether a default the brain may be using now could be the model on this computer.
    pub fn may_be_local(&self) -> bool {
        let saved = self
            .view
            .as_ref()
            .and_then(|view| view.default_model.as_ref());
        (saved.into_iter().chain(&self.model_queued))
            .map(|choice| choice.connection)
            .chain(self.model_choices().map(|(connection, _)| connection))
            .any(|connection| connection == ConnectionKind::LocalChat)
    }

    /// Sends `model` on `connection` as the default, unless it's the newest choice already.
    /// The effort carries over within a connection; on another it starts at `Low`.
    pub fn send_default_model(
        &mut self,
        connection: ConnectionKind,
        model: ModelSlug,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        let newest = self.default_model_choice();
        if newest.is_some_and(|choice| choice.connection == connection && choice.model == model) {
            return false;
        }
        let effort = newest
            .filter(|choice| choice.connection == connection)
            .map_or(Effort::Low, |choice| choice.effort);
        self.send_model_choice(
            ModelChoice {
                model,
                effort,
                connection,
            },
            send,
        )
    }

    /// Sends `choice`, model and level, as the default.
    pub fn send_model_choice(
        &mut self,
        choice: ModelChoice,
        send: impl FnOnce(SettingsOp) -> bool,
    ) -> bool {
        if self.view.is_none() {
            return false;
        }
        if !send(SettingsOp::SetDefaultModel(choice.clone())) {
            return false;
        }
        self.model_queued = Some(choice);
        self.pending.push_back(Pending {
            slot: Slot::Model,
            failed: false,
            reset_draft: false,
        });
        true
    }
}

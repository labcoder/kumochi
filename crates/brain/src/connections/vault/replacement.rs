use std::fmt;
use std::sync::{Arc, Weak};

use kumochi_protocol::Secret;
use zeroize::Zeroizing;

use super::{Vault, generation};
use crate::connections::anthropic::key::AnthropicKey;
use crate::connections::anthropic::{
    fence::Fence,
    models::{CatalogModel, CheckError},
    route::Transport,
};
use crate::connections::authority::{AuthorityError, Kind, ReplacementHead};
use crate::platform::SessionLock;
use crate::platform::credential::{CredentialStore, PasteStage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Missing,
    Revision(u64),
}

#[derive(Debug)]
pub(crate) struct Base {
    session: Weak<SessionLock>,
    head: ReplacementHead,
}

pub(crate) struct CheckedKey {
    base: Base,
    key: Secret<AnthropicKey>,
}

pub(crate) type Saved = Result<(u64, Secret<AnthropicKey>), Failure>;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no live replacement ingress yet")
)]
impl CheckedKey {
    pub(crate) async fn verify(
        base: Base,
        key: Secret<AnthropicKey>,
        transport: &Transport,
        fence: &Fence,
        by: tokio::time::Instant,
    ) -> Result<(Self, Vec<CatalogModel>), CheckError> {
        let models = transport.catalog_until(fence, &key, Some(by)).await?;
        Ok((Self { base, key }, models))
    }
}

impl fmt::Debug for CheckedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CheckedKey(***)")
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Failure {
    #[error("the saved key changed")]
    Changed,
    #[error("the credential authority is unavailable")]
    Unavailable,
    #[error("the key commit could not be confirmed")]
    Unknown,
}

impl<S: CredentialStore> Vault<S> {
    fn key_base(&self) -> Result<ReplacementHead, Failure> {
        if matches!(self.stage, PasteStage::Refused) || self.paste.is_some() {
            return Err(Failure::Unavailable);
        }
        self.authority
            .replacement_head()
            .map_err(|_| Failure::Unavailable)
    }

    pub(crate) fn preflight_key(&self, target: Target) -> Result<Base, Failure> {
        let head = self.key_base()?;
        let actual = head
            .current
            .active
            .map_or(Target::Missing, |_| Target::Revision(head.current.revision));
        if actual != target {
            return Err(Failure::Changed);
        }
        Ok(Base {
            session: Arc::downgrade(&self.session),
            head,
        })
    }

    pub(crate) fn commit_key(&mut self, checked: CheckedKey) -> Saved {
        let CheckedKey { base, key } = checked;
        if !base.session.ptr_eq(&Arc::downgrade(&self.session)) || self.key_base()? != base.head {
            return Err(Failure::Changed);
        }
        let kind = Kind::AnthropicKey;
        let bytes = Secret::new(Zeroizing::new(key.expose().as_str().as_bytes().to_vec()));
        let plan = self
            .authority
            .begin_replacement(&base.head, bytes.expose().len())
            .map_err(|error| match error {
                AuthorityError::Conflict => Failure::Changed,
                _ => Failure::Unavailable,
            })?;
        let (id, layout) = (plan.generation(), plan.layout());
        let cleanup = |vault: &Self| {
            if vault.authority.owns_pending_key(&base.head, id) {
                generation::delete_pending(&vault.store, &vault.service, kind, id, layout);
            }
        };
        let written = generation::write(
            &self.store,
            &self.service,
            plan,
            &bytes,
            self.owner.as_ref(),
        )
        .map_err(|_| {
            cleanup(self);
            Failure::Unavailable
        })?;
        let revision = match self.authority.activate(written, None) {
            Ok((_, revision)) => revision,
            Err(AuthorityError::HostMachine) => return Err(Failure::Unavailable),
            Err(error) => {
                return Err(match self.key_base() {
                    Ok(head) if head == base.head => {
                        cleanup(self);
                        Failure::Unavailable
                    }
                    Ok(head)
                        if matches!(error, AuthorityError::Conflict)
                            && head
                                .current
                                .active
                                .is_none_or(|active| active.generation != id) =>
                    {
                        Failure::Changed
                    }
                    _ => Failure::Unknown,
                });
            }
        };
        self.sweep();
        Ok((revision, key))
    }
}

#[cfg(test)]
mod tests;

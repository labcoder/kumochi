//! The Welcome sign-in marks: which plan sign-ins Welcome asked for, and the cancels it owes.

use kumochi_protocol::message::{AccountView, ClaudeCodeView, ControlToBrain};

use super::{Action, ActionKind, Connections, Provider, Surface};
use crate::sign_in_mark::{Seen, Shows, SignInMark};

impl Connections {
    /// Dispatch the current sign-in control; true once an op is queued. The account owner's own
    /// send is the only gate. Welcome's start marks the attempt as Welcome's to cancel; any other
    /// press leaves it to the app.
    pub fn sign_in(
        &mut self,
        action: &Action,
        from: Surface,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) -> bool {
        if !matches!(action.kind, ActionKind::SignIn | ActionKind::CancelSignIn) {
            return false;
        }
        // GitHub's device flow ends only by its own Cancel, completion or the pair: no Welcome mark.
        if action.provider == Provider::GitHub {
            return self.activate(action, action.kind, send);
        }
        if !matches!(
            action.provider,
            Provider::ChatGptPlan | Provider::ClaudePlan
        ) {
            return false;
        }
        let shown = self.shows(action.provider) == Shows::Waiting;
        if !self.activate(action, action.kind, send) {
            return false;
        }
        let mark = &mut self.welcome[action.provider.index()];
        match (from, action.kind, self.session) {
            (Surface::Welcome, ActionKind::SignIn, Some(generation)) => {
                mark.sent(generation);
                // Open again replaces a wait already shown, without a new view.
                if shown {
                    mark.view(generation, Shows::Waiting);
                }
            }
            _ => *mark = SignInMark::Settled,
        }
        true
    }

    /// Welcome was dismissed: cancel each sign-in it asked for that hasn't ended, once. Off the
    /// mark's connection the cancel is owed until the next one shows the wait.
    pub fn welcome_dismissed(&mut self, mut send: impl FnMut(ControlToBrain) -> bool) {
        for provider in [Provider::ChatGptPlan, Provider::ClaudePlan] {
            if self.welcome[provider.index()].take_on(self.session)
                && self.cancel(provider, &mut send)
            {
                self.welcome[provider.index()].cancel_sent();
            }
        }
    }

    /// Welcome left its Connect step without a dismissal: its sign-ins are the app's now.
    pub fn welcome_handed_over(&mut self) {
        self.welcome.iter_mut().for_each(SignInMark::hand_over);
    }

    fn shows(&self, provider: Provider) -> Shows {
        let waiting = match provider {
            Provider::ChatGptPlan => self.chatgpt.view == Some(AccountView::SigningIn),
            Provider::ClaudePlan => self.claude.view == Some(ClaudeCodeView::SigningIn),
            Provider::ClaudeKey | Provider::GitHub => false,
        };
        if waiting {
            Shows::Waiting
        } else {
            Shows::Other
        }
    }

    /// An accepted sign-in view: an owed cancel goes now.
    pub(super) fn seen(
        &mut self,
        provider: Provider,
        generation: u64,
        send: impl FnOnce(ControlToBrain) -> bool,
    ) {
        let shows = self.shows(provider);
        if self.welcome[provider.index()].view(generation, shows) == Seen::SendCancel
            && self.cancel(provider, send)
        {
            self.welcome[provider.index()].cancel_sent();
        }
    }

    /// The ungated cancel: the brain may not have shown the sign-in yet.
    fn cancel(&mut self, provider: Provider, send: impl FnOnce(ControlToBrain) -> bool) -> bool {
        self.invalidate(provider);
        if provider == Provider::ChatGptPlan {
            self.chatgpt
                .cancel_sign_in(|op| send(ControlToBrain::AccountOp(op)))
        } else {
            self.claude
                .cancel_sign_in(|op| send(ControlToBrain::Connection(op)))
        }
    }
}

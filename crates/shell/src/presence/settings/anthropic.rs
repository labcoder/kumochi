//! The Anthropic key row in Accounts.

use std::time::Instant;

use gpui_kit::component::{ActiveTheme as _, Disableable as _};
#[cfg(test)]
use gpui_kit::{ClipboardEntry, ClipboardItem};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, Window, div,
};
use kumochi_protocol::message::{ConnectionOp, ControlToBrain, ControlToShell, KeyView};
use kumochi_shell_core::button::Kind;
use kumochi_shell_core::key_paste::{ClipboardAttempt, KeyPaste, Removal};
use kumochi_shell_core::platform::clipboard::ClipboardRefusal;
#[cfg(not(test))]
use kumochi_shell_core::platform::clipboard::KeyClipboardRead;
#[cfg(test)]
use zeroize::Zeroizing;

use super::SettingsView;
use crate::button::Button;
use crate::presence::Presence;
use crate::strings::{Strings, Text};

impl SettingsView {
    pub(super) fn anthropic(&self, cx: &Context<'_, Self>) -> impl IntoElement {
        let strings = cx.global::<Strings>();
        let state = &self.model.read(cx).key_paste;
        let paste = Button::new(
            "anthropic-paste",
            strings.get(Text::AnthropicPaste),
            Kind::Secondary,
        )
        .debug_selector(|| "anthropic-paste".into())
        .disabled(!state.can_paste())
        .on_click(cx.listener(|view, _, _, cx| view.paste_key(cx)));
        let retry = state.check_available().then(|| {
            let label = if state.saved() && state.removal() == Removal::None {
                Text::AnthropicCheck
            } else {
                Text::AnthropicRetry
            };
            Button::new("anthropic-check", strings.get(label), Kind::Quiet)
                .compact()
                .debug_selector(|| "anthropic-check".into())
                .on_click(cx.listener(|view, _, _, cx| {
                    let _gone = view.owner.update(cx, |owner, cx| {
                        owner.with_key_session(cx, |state, _, send| state.check(send));
                    });
                }))
        });
        let remove = state.removal_confirmation().map(|_| {
            Button::new(
                "anthropic-remove",
                strings.get(Text::AnthropicRemoveOpen),
                Kind::Secondary,
            )
            .compact()
            .debug_selector(|| "anthropic-remove".into())
            .on_click(cx.listener(|view, _, window, cx| view.confirm_remove_key(window, cx)))
        });
        div()
            .id("anthropic-accounts")
            .flex()
            .flex_col()
            .gap_3()
            .min_w_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .pt_4()
            .child(div().text_lg().child(strings.get(Text::AnthropicTitle)))
            .children(
                KeyPaste::NOTES
                    .into_iter()
                    .map(|text| div().text_sm().child(strings.get(text))),
            )
            .child({
                let text = strings.get(state.status_text());
                div()
                    .debug_selector(|| format!("anthropic-status:{text}"))
                    .text_sm()
                    .child(text)
            })
            .children(
                (state.saved()
                    && state.removal() == Removal::None
                    && matches!(state.view(), Some(KeyView::Checking | KeyView::Unconfirmed)))
                .then(|| {
                    let text = strings.get(Text::AnthropicSaved);
                    div().debug_selector(|| text.clone()).text_sm().child(text)
                }),
            )
            .children(state.can_paste().then(|| {
                let text = strings.get(Text::AnthropicReplaceNote);
                div().debug_selector(|| text.clone()).text_sm().child(text)
            }))
            .children(state.notice().map(|message| {
                let text = strings.get(message);
                let line = div().text_sm();
                #[cfg(test)]
                let line = line.self_start().debug_selector(|| text.clone());
                line.child(text)
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(paste)
                    .children(retry)
                    .children(remove),
            )
    }

    fn paste_key(&self, cx: &mut Context<'_, Self>) {
        let Ok(Some(pending)) = self.owner.update(cx, |owner, cx| owner.start_key_paste(cx)) else {
            return;
        };
        let at = pending.attempt();
        #[cfg(not(test))]
        let read = KeyClipboardRead::capture();
        #[cfg(test)]
        let read = clipboard_text(cx.read_from_clipboard()).ok_or(ClipboardRefusal::Invalid);
        let worker = cx.background_executor().spawn(async move {
            if !pending.is_current() || Instant::now() >= at.deadline {
                return Err(ClipboardRefusal::Unavailable);
            }
            #[cfg(not(test))]
            {
                read?.read(at.deadline, || pending.is_current())
            }
            #[cfg(test)]
            {
                read
            }
        });
        let owner = self.owner.clone();
        cx.spawn(async move |_, cx| {
            let result = worker.await;
            let _gone = owner.update(cx, |owner, cx| {
                owner.with_key_session(cx, |state, session, send| {
                    if session == at.session {
                        state.clipboard_read(at, result, Instant::now(), send);
                    }
                });
            });
        })
        .detach();
    }

    fn confirm_remove_key(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(confirmation) = self.model.read(cx).key_paste.removal_confirmation() else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let Some(session) = owner
            .read(cx)
            .session
            .as_ref()
            .map(crate::link::Session::generation)
        else {
            return;
        };
        let owner = self.owner.clone();
        let strings = cx.global::<Strings>();
        let [title, body, cancel, remove] = [
            Text::AnthropicRemoveTitle,
            Text::AnthropicRemoveBody,
            Text::AccountDialogCancel,
            Text::AnthropicRemove,
        ]
        .map(|text| strings.get(text).into());
        let _focus =
            crate::confirmation::open(window, cx, title, body, cancel, remove, move |_, cx| {
                let _gone = owner.update(cx, |owner, cx| {
                    owner.with_key_session(cx, |state, current, send| {
                        if current == session {
                            state.remove(confirmation, send);
                        }
                    });
                });
            });
    }
}

#[cfg(test)]
fn clipboard_text(item: Option<ClipboardItem>) -> Option<Zeroizing<String>> {
    let item = item?;
    let mut value = None;
    for entry in item.into_entries() {
        if let ClipboardEntry::String(text) = entry {
            let text = Zeroizing::new(text.into_text());
            if value.is_none() {
                value = Some(text);
            }
        }
    }
    value
}

impl Presence {
    fn with_key_session<T>(
        &self,
        cx: &mut Context<'_, Self>,
        update: impl FnOnce(&mut KeyPaste, u64, &dyn Fn(ConnectionOp) -> bool) -> T,
    ) -> Option<T> {
        let session = self.session.as_ref()?;
        Some(self.settings.update(cx, |state, cx| {
            let send = |op| {
                self.link
                    .send_control(session, ControlToBrain::Connection(op))
            };
            let result = update(&mut state.key_paste, session.generation(), &send);
            cx.notify();
            result
        }))
    }

    fn start_key_paste(&self, cx: &mut Context<'_, Self>) -> Option<ClipboardAttempt> {
        let pending = self
            .with_key_session(cx, |state, session, _| {
                state.start_read(session, Instant::now())
            })
            .flatten()?;
        let at = pending.attempt();
        cx.spawn(async move |owner, cx| {
            cx.background_executor()
                .timer(at.deadline.saturating_duration_since(Instant::now()))
                .await;
            let _gone = owner.update(cx, |owner, cx| {
                owner.settings.update(cx, |state, cx| {
                    if state.key_paste.expire(at, Instant::now()) {
                        cx.notify();
                    }
                });
            });
        })
        .detach();
        Some(pending)
    }

    pub(in crate::presence) fn key_reply(
        &self,
        generation: u64,
        reply: &ControlToShell,
        cx: &mut Context<'_, Self>,
    ) {
        if self
            .session
            .as_ref()
            .is_none_or(|session| session.generation() != generation)
        {
            return;
        }
        let job = self.settings.update(cx, |state, cx| {
            let job = match reply {
                ControlToShell::AnthropicKeyReconciled { .. } => {
                    state.key_paste.reconciled(reply);
                    None
                }
                ControlToShell::AnthropicKeyRemoved { .. } => {
                    state.key_paste.removed(reply);
                    None
                }
                ControlToShell::AnthropicKeyStageDone { .. } => {
                    state.key_paste.done(generation, reply, Instant::now());
                    None
                }
                _ => state.key_paste.planned(generation, reply, Instant::now()),
            };
            cx.notify();
            job
        });
        if let Some(job) = job {
            let writer = cx.background_executor().spawn(async move { job.run() });
            cx.spawn(async move |owner, cx| {
                let result = writer.await;
                let _gone = owner.update(cx, |owner, cx| {
                    owner.with_key_session(cx, |state, session, send| {
                        if session == generation {
                            state.written(&result, Instant::now(), send);
                        }
                    });
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests;

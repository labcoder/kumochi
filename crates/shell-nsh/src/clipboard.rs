//! Writes only an admitted, unexpired GitHub code through the Windows NSH host.

use std::time::Instant;

use async_channel::Sender;
use nsh_core::element::{ClipboardWrite, computed, effect, set_clipboard_text, spawn, timer_until};

use crate::platform::settings_view::Settings;
use crate::platform::shell::NativeEvent;
use crate::platform::shell::connections::Challenge;

pub(in crate::platform) fn watch_expiry(settings: Settings, events: Sender<NativeEvent>) {
    let expiry = computed(move || {
        settings
            .connections
            .with(|p| p.challenge.as_ref().map(|challenge| challenge.expires))
    });
    effect(move || {
        if let Some(at) = expiry.get() {
            let events = events.clone();
            spawn(async move {
                timer_until(at).await;
                drop(events.try_send(NativeEvent::Tick));
            });
        }
    });
}

pub(in crate::platform) fn copy(challenge: Challenge, settings: Settings) {
    if Instant::now() >= challenge.expires {
        return;
    }
    settings.copy_failed.set(None);
    let written = set_clipboard_text(challenge.code.as_str());
    spawn(async move {
        let failed = written.await == ClipboardWrite::Failed;
        if settings
            .connections
            .with_untracked(|p| p.challenge.as_ref() == Some(&challenge))
        {
            settings
                .copy_failed
                .set(failed.then_some(challenge.expires));
        }
    });
}

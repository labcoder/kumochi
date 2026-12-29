use kumochi_protocol::message::{
    CardVoice, ErrorKey, PartState, SettingsOp, SttUnload, UserError, VoiceView,
};
use kumochi_protocol::voice::VoicePart::{
    self, SpeechInput, SpokenReplies, SpokenRepliesGpu, SpokenRepliesMultilingual,
};

use super::super::voice::tests::{connected, saved};
use super::super::{Update, VoiceIntent};
use super::*;

const ONLINE: VoiceHost<'static> = VoiceHost {
    models: VoiceModels::BOTH,
    downloads_offline: false,
    microphone: Microphone::Unknown,
    sample_available: false,
};

const OFFLINE: VoiceHost<'static> = VoiceHost {
    downloads_offline: true,
    ..ONLINE
};

fn receive(state: &mut Settings, part: VoicePart, observed: PartState) {
    let view = match part {
        SpeechInput => VoiceView {
            speech_input: observed,
            spoken_replies: PartState::NotInstalled,
            multilingual: None,
            gpu: None,
        },
        SpokenReplies => VoiceView {
            speech_input: PartState::NotInstalled,
            spoken_replies: observed,
            multilingual: None,
            gpu: None,
        },
        SpokenRepliesGpu | SpokenRepliesMultilingual => panic!("not part of the section"),
    };
    assert!(state.receive_voice(Some(7), 7, view));
}

fn model<'a>(state: &'a Settings, part: VoicePart, host: VoiceHost<'a>) -> VoiceModel<'a> {
    let section = state.voice_section(host);
    match part {
        SpeechInput => section.hearing_you,
        SpokenReplies => section.talking_back,
        SpokenRepliesGpu | SpokenRepliesMultilingual => panic!("not part of the section"),
    }
}

fn send(state: &mut Settings, intent: VoiceIntent, action: VoiceAction, op: SettingsOp) {
    assert_eq!(intent.action, action);
    let mut delivered = None;
    assert!(state.send_voice_setup(intent, Some(7), |sent| {
        delivered = Some(sent);
        true
    }));
    assert_eq!(delivered, Some(op));
}

#[test]
fn both_models_offer_install_and_keep_progress_and_cancel_offline() {
    for (part, bytes) in [(SpeechInput, 670_478_772), (SpokenReplies, 65_051_089)] {
        let mut state = connected();
        let online = ONLINE;
        receive(&mut state, part, PartState::NotInstalled);
        let row = model(&state, part, online);
        assert_eq!(row.installed_bytes, bytes);
        assert_eq!(row.remove, None);
        let offline = model(&state, part, OFFLINE);
        assert_eq!(offline.setup, None);
        assert_eq!(offline.notice, Some(Text::VoiceDownloadOffline));
        let install = row.setup.expect("install");
        send(
            &mut state,
            install,
            VoiceAction::Install,
            SettingsOp::InstallVoice(part),
        );
        assert!(model(&state, part, online).pending);
        assert_eq!(model(&state, part, online).setup, None);
        state.set_view(saved(SttUnload::Kept), Update::Answer);

        let downloading = PartState::Downloading {
            done: 128,
            total: bytes,
        };
        receive(&mut state, part, downloading);
        let row = model(&state, part, OFFLINE);
        assert_eq!(row.state, Some(downloading));
        assert_eq!(row.notice, None);
        let cancel = row.setup.expect("cancel remains available offline");
        send(
            &mut state,
            cancel,
            VoiceAction::Cancel,
            SettingsOp::CancelVoiceInstall,
        );
        assert_eq!(model(&state, part, online).setup, None);
        assert!(!state.send_voice_setup(cancel, Some(7), |_| panic!("duplicate cancel")));
        state.set_view(saved(SttUnload::Kept), Update::Answer);
        receive(&mut state, part, PartState::NotInstalled);
        assert!(!state.send_voice_setup(cancel, Some(7), |_| panic!("stale cancel")));

        state.disconnected();
        assert_eq!(
            state.voice_section(online).link_notice,
            Some(Text::SettingsOffline)
        );
        assert_eq!(model(&state, part, online).state, None);
        assert_eq!(model(&state, part, online).setup, None);
        assert!(!state.send_voice_setup(install, None, |_| panic!("no link")));
    }
}

#[test]
fn both_models_retry_resumable_downloads_and_remove_without_internet() {
    for (part, bytes) in [(SpeechInput, 670_478_772), (SpokenReplies, 65_051_089)] {
        let mut state = connected();
        let online = ONLINE;
        receive(
            &mut state,
            part,
            PartState::Failed {
                key: ErrorKey::VoiceDownload,
                installed: false,
            },
        );
        assert_eq!(
            model(&state, part, online)
                .failure
                .as_ref()
                .map(UserError::key),
            Some(ErrorKey::VoiceDownload)
        );
        assert_eq!(model(&state, part, OFFLINE).setup, None);
        let retry = model(&state, part, online)
            .setup
            .expect("retry verified partials");
        send(
            &mut state,
            retry,
            VoiceAction::Retry,
            SettingsOp::InstallVoice(part),
        );
        state.set_view(saved(SttUnload::Kept), Update::Answer);
        let resumed = PartState::Downloading {
            done: 256,
            total: bytes,
        };
        receive(&mut state, part, resumed);
        assert_eq!(model(&state, part, online).state, Some(resumed));
        assert_eq!(
            model(&state, part, online).line_status,
            model(&state, part, online).status
        );
        receive(&mut state, part, PartState::Ready);
        let row = model(&state, part, OFFLINE);
        assert_eq!(
            (row.status, row.line_status),
            (Text::VoiceReady, Text::VoiceInstalled)
        );
        assert_eq!(row.installed_bytes, bytes);
        assert_eq!(row.setup, None);
        let remove = row.remove.expect("remove while offline");
        send(
            &mut state,
            remove,
            VoiceAction::Remove,
            SettingsOp::RemoveVoice(part),
        );
        assert_eq!(model(&state, part, online).state, Some(PartState::Ready));
        assert_eq!(model(&state, part, online).remove, None);
        state.set_view(saved(SttUnload::Kept), Update::Answer);
        receive(&mut state, part, PartState::NotInstalled);
        assert!(!state.send_voice_setup(remove, Some(7), |_| panic!("already removed")));
    }
}

#[test]
fn global_cancel_keeps_one_usable_button_when_hearing_you_is_pending() {
    let mut state = connected();
    receive(&mut state, SpeechInput, PartState::NotInstalled);
    let install = model(&state, SpeechInput, ONLINE).setup.expect("install");
    send(
        &mut state,
        install,
        VoiceAction::Install,
        SettingsOp::InstallVoice(SpeechInput),
    );
    assert!(state.receive_voice(
        Some(7),
        7,
        VoiceView {
            speech_input: PartState::Verifying,
            spoken_replies: PartState::Downloading { done: 5, total: 10 },
            multilingual: None,
            gpu: None,
        },
    ));
    let section = state.voice_section(OFFLINE);
    assert_eq!(section.hearing_you.setup, None);
    assert_eq!(
        section.talking_back.setup.map(|intent| intent.action),
        Some(VoiceAction::Cancel)
    );

    state.set_view(saved(SttUnload::Kept), Update::Answer);
    let section = state.voice_section(OFFLINE);
    let cancel = section.hearing_you.setup.expect("cancel");
    assert_eq!(section.talking_back.setup, None);
    send(
        &mut state,
        cancel,
        VoiceAction::Cancel,
        SettingsOp::CancelVoiceInstall,
    );
    let section = state.voice_section(OFFLINE);
    assert_eq!(section.hearing_you.setup, None);
    assert_eq!(section.talking_back.setup, None);
}

#[test]
fn removal_cleanup_can_be_retried_offline_without_reinstalling() {
    let mut state = connected();
    receive(
        &mut state,
        SpokenReplies,
        PartState::Failed {
            key: ErrorKey::VoiceStorage,
            installed: false,
        },
    );
    let row = model(&state, SpokenReplies, OFFLINE);
    assert_eq!(row.setup, None);
    assert_eq!(
        row.failure.as_ref().map(UserError::key),
        Some(ErrorKey::VoiceStorage)
    );
    let remove = row.remove.expect("retry cleanup");
    send(
        &mut state,
        remove,
        VoiceAction::Remove,
        SettingsOp::RemoveVoice(SpokenReplies),
    );
}

#[test]
fn an_installed_model_can_be_removed_if_its_failed_worker_holds_no_model() {
    let mut state = connected();
    receive(
        &mut state,
        SpeechInput,
        PartState::Failed {
            key: ErrorKey::VoiceUnavailable,
            installed: true,
        },
    );
    let row = model(&state, SpeechInput, OFFLINE);
    assert_eq!(row.setup, None);
    let remove = row.remove.expect("installed but not held");
    assert_eq!(remove.action, VoiceAction::Remove);
    receive(&mut state, SpeechInput, PartState::Unavailable);
    assert_eq!(model(&state, SpeechInput, OFFLINE).remove, None);
    assert!(!state.send_voice_setup(remove, Some(7), |_| panic!("worker still holds model")));
}

#[test]
fn access_and_selection_follow_the_current_microphone_observation() {
    use VoicePlatformAction::{OpenMicrophonePrivacy, SetMicrophone};

    let state = Settings::default();
    let a = MicrophoneDevice {
        id: MicrophoneId::new("a").unwrap(),
        name: "USB microphone".into(),
    };
    let b = MicrophoneDevice {
        id: MicrophoneId::new("b").unwrap(),
        name: "USB microphone".into(),
    };
    let devices = [a.clone(), b.clone()];
    let remaining = [a.clone()];
    let available = Microphone::Available {
        devices: &devices,
        selected: Some(&a.id),
        access: MicrophoneAccess::Allowed,
    };
    let row = |microphone| {
        state.voice_section(VoiceHost {
            microphone,
            ..OFFLINE
        })
    };
    for (mic, notice, settings_link) in [
        (
            Microphone::Unknown,
            Some(Text::VoiceMicrophoneUnknown),
            false,
        ),
        (
            Microphone::Unavailable,
            Some(Text::VoiceMicrophoneUnavailable),
            false,
        ),
        (
            Microphone::Blocked {
                settings_available: false,
            },
            Some(Text::VoiceMicrophoneBlocked),
            false,
        ),
        (
            Microphone::Blocked {
                settings_available: true,
            },
            Some(Text::VoiceMicrophoneBlocked),
            true,
        ),
        (available, None, false),
    ] {
        let section = row(mic);
        assert_eq!(section.microphone.notice(), notice);
        assert!(
            section.platform_action(OpenMicrophonePrivacy)
                == settings_link.then_some(OpenMicrophonePrivacy)
        );
    }
    let select = SetMicrophone(Some(&b.id));
    assert!(row(available).platform_action(select) == Some(select));
    assert!(row(available).platform_action(SetMicrophone(None)) == Some(SetMicrophone(None)));
    assert!(
        row(available)
            .platform_action(SetMicrophone(Some(&a.id)))
            .is_none()
    );
    let unplugged = Microphone::Available {
        devices: &remaining,
        selected: Some(&a.id),
        access: MicrophoneAccess::Unverified,
    };
    assert_eq!(
        row(unplugged).microphone.notice(),
        Some(Text::VoiceMicrophoneUnknown)
    );
    assert!(
        row(unplugged)
            .platform_action(SetMicrophone(None))
            .is_some()
    );
    assert!(row(unplugged).platform_action(select).is_none());
    let blocked = Microphone::Blocked {
        settings_available: true,
    };
    assert!(row(blocked).platform_action(select).is_none());
}

#[test]
fn build_support_is_independent_of_model_status_and_microphone_access() {
    let mut state = connected();
    let waiting = state.voice_section(ONLINE);
    assert_eq!(waiting.hearing_you.status, Text::VoiceStatusUnknown);
    assert_eq!(waiting.talking_back.status, Text::SpokenRepliesUnknown);
    assert_eq!(
        waiting.microphone.notice(),
        Some(Text::VoiceMicrophoneUnknown)
    );

    receive(&mut state, SpokenReplies, PartState::Ready);
    let replies_only = VoiceHost {
        models: VoiceModels {
            spoken_replies: true,
            ..VoiceModels::NONE
        },
        microphone: Microphone::Unsupported,
        sample_available: true,
        ..ONLINE
    };
    let section = state.voice_section(replies_only);
    assert_eq!(section.hearing_you.status, Text::VoiceInputUnsupported);
    assert_eq!(section.hearing_you.setup, None);
    assert_eq!(
        section.microphone.notice(),
        Some(Text::VoiceMicrophoneUnsupported)
    );
    assert_eq!(section.speak_answers.choice, Some(false));
    assert!(section.can_play);

    let input_only = VoiceHost {
        models: VoiceModels {
            speech_input: true,
            ..VoiceModels::NONE
        },
        microphone: Microphone::Unavailable,
        ..replies_only
    };
    let section = state.voice_section(input_only);
    assert_eq!(
        section.hearing_you.setup.expect("install").action,
        VoiceAction::Install
    );
    assert_eq!(
        section.microphone.notice(),
        Some(Text::VoiceMicrophoneUnavailable)
    );
    assert_eq!(
        section.talking_back.line_status,
        Text::VoiceRepliesUnsupported
    );
    assert_eq!(section.talking_back.state, None);
    assert_eq!(section.talking_back.remove, None);
    assert!(!section.can_play);
}

#[test]
fn sample_playback_needs_a_ready_model_and_a_host_that_can_play() {
    let mut state = connected();
    let play = VoicePlatformAction::PlayKumoVoice;
    let host = VoiceHost {
        sample_available: true,
        ..OFFLINE
    };
    receive(&mut state, SpokenReplies, PartState::NotInstalled);
    assert!(state.voice_section(host).platform_action(play).is_none());
    receive(&mut state, SpokenReplies, PartState::Ready);
    let section = state.voice_section(host);
    assert_eq!(section.speak_answers.choice, Some(false));
    assert!(section.platform_action(play) == Some(play));
    assert!(state.voice_section(OFFLINE).platform_action(play).is_none());
    let remove = section.talking_back.remove.expect("remove");
    send(
        &mut state,
        remove,
        VoiceAction::Remove,
        SettingsOp::RemoveVoice(SpokenReplies),
    );
    assert!(state.voice_section(host).platform_action(play).is_none());
}

#[test]
fn sample_playback_waits_for_the_queued_spoken_reply_mode_change() {
    let mut state = connected();
    let play = VoicePlatformAction::PlayKumoVoice;
    let host = VoiceHost {
        sample_available: true,
        ..OFFLINE
    };
    receive(&mut state, SpokenReplies, PartState::Ready);
    assert!(matches!(
        state.voice_section(host).platform_action(play),
        Some(VoicePlatformAction::PlayKumoVoice)
    ));
    assert!(state.send_talk_back(true, || Ok(())));
    assert!(state.voice_section(host).platform_action(play).is_none());
    let mut confirmed = saved(SttUnload::Kept);
    confirmed.talk_back = true;
    state.set_view(confirmed, Update::Answer);
    assert!(matches!(
        state.voice_section(host).platform_action(play),
        Some(VoicePlatformAction::PlayKumoVoice)
    ));
}

#[test]
fn a_refused_use_voice_offer_keeps_its_confirmed_choice_and_a_row_error() {
    let mut state = connected();
    assert!(!state.send_hold_to_talk(false, |_| false));
    let row = state.voice_section(OFFLINE).use_voice;
    assert_eq!(
        (row.choice, row.pending, row.send_error),
        (Some(true), false, Some(Text::SettingsUnavailable))
    );
    assert!(state.send_hold_to_talk(false, |_| true));
    let row = state.voice_section(OFFLINE).use_voice;
    assert_eq!(
        (row.choice, row.pending, row.send_error),
        (Some(false), true, None)
    );
}

#[test]
fn pending_preferences_stay_with_the_ordered_settings_saves() {
    let mut state = connected();
    let authoritative = saved(SttUnload::Kept);
    assert!(state.send_hold_to_talk(false, |op| op == SettingsOp::SetHoldToTalk(false)));
    assert!(state.send_talk_back(true, || Ok(())));
    assert!(state.send_stt_unload(SttUnload::After15Min, |op| op
        == SettingsOp::SetSttUnload(SttUnload::After15Min)));
    state.set_view(authoritative.clone(), Update::Unsolicited);
    let section = state.voice_section(OFFLINE);
    assert_eq!(
        (section.use_voice.choice, section.use_voice.pending),
        (Some(false), true)
    );
    assert_eq!(
        (section.speak_answers.choice, section.speak_answers.pending),
        (Some(true), true)
    );
    assert_eq!(
        (
            section.free_memory_when_idle.choice,
            section.free_memory_when_idle.pending
        ),
        (Some(SttUnload::After15Min), true)
    );

    state.error(ErrorKey::SettingsRefused.into());
    state.set_view(authoritative, Update::Answer);
    let section = state.voice_section(OFFLINE);
    assert_eq!(
        (section.use_voice.choice, section.use_voice.pending),
        (Some(true), false)
    );
    assert_eq!(
        section.use_voice.error.map(UserError::key),
        Some(ErrorKey::SettingsRefused)
    );
    assert!(section.speak_answers.pending);
    assert!(section.free_memory_when_idle.pending);
}

/// A listing whose access was never asked for says so, not that the check failed. Mutations:
/// show an unasked listing as unknown, or an allowed one with any notice.
#[test]
fn an_unasked_listing_says_access_was_not_asked_and_only_a_failed_check_is_unknown() {
    let notice = |access| {
        Microphone::Available {
            devices: &[],
            selected: None,
            access,
        }
        .notice()
    };
    assert_eq!(
        [
            MicrophoneAccess::Allowed,
            MicrophoneAccess::Unasked,
            MicrophoneAccess::Unverified,
        ]
        .map(notice),
        [
            None,
            Some(Text::VoiceMicrophoneUnasked),
            Some(Text::VoiceMicrophoneUnknown),
        ]
    );
    assert_eq!(
        crate::strings::Strings::english().get(Text::VoiceMicrophoneUnasked),
        "Kumochi hasn’t asked for microphone access yet. You can allow it in Settings → Privacy."
    );
}

fn receive_languages(state: &mut Settings, english: PartState, others: Option<PartState>) {
    assert!(state.receive_voice(
        Some(7),
        7,
        VoiceView {
            speech_input: PartState::NotInstalled,
            spoken_replies: english,
            multilingual: others,
            gpu: None,
        },
    ));
}

#[test]
fn languages_show_only_where_the_brain_offers_their_voice() {
    let mut state = connected();
    receive_languages(&mut state, PartState::Ready, None);
    assert!(state.voice_section(ONLINE).languages.is_none());
    receive_languages(&mut state, PartState::Ready, Some(PartState::NotInstalled));
    let languages = state.voice_section(ONLINE).languages.expect("offered");
    assert_eq!(languages.language.choice, Some(SpokenLanguage::English));
    assert_eq!(languages.model.installed_bytes, 145_295_768);
    assert!(!languages.voice_missing, "English has its voice");
    let silent = VoiceHost {
        models: VoiceModels::NONE,
        ..ONLINE
    };
    assert!(state.voice_section(silent).languages.is_none());
}

/// The graphics card's voice on a computer that can run it, with no files left behind.
fn card(state: PartState) -> CardVoice {
    CardVoice {
        state,
        setup: true,
        files: false,
    }
}

fn receive_graphics_card(state: &mut Settings, english: PartState, card: Option<CardVoice>) {
    assert!(state.receive_voice(
        Some(7),
        7,
        VoiceView {
            speech_input: PartState::Ready,
            spoken_replies: english,
            multilingual: None,
            gpu: card,
        },
    ));
}

/// Answers speak only beside the smaller voice, so the card's voice isn't offered without it, but one
/// that's there can still be removed.
#[test]
fn the_graphics_cards_voice_is_offered_beside_the_voice_it_stands_in_for() {
    let mut state = connected();
    let absent = PartState::NotInstalled;
    let failed = |key, installed| PartState::Failed { key, installed };
    let undownloaded = failed(ErrorKey::VoiceDownload, false);
    let unloadable = failed(ErrorKey::VoiceLoad, true);
    let downloading = PartState::Downloading { done: 1, total: 2 };
    let (install, retry) = (Some(VoiceAction::Install), Some(VoiceAction::Retry));
    let cancel = Some(VoiceAction::Cancel);
    for (english, card, shown) in [
        (PartState::Ready, None, None),
        (PartState::Ready, Some(absent), Some((install, false))),
        (PartState::Loading, Some(absent), Some((install, false))),
        (unloadable, Some(undownloaded), Some((retry, false))),
        (absent, Some(absent), None),
        (undownloaded, Some(absent), None),
        (absent, Some(undownloaded), None),
        (absent, Some(unloadable), Some((None, true))),
        (absent, Some(PartState::Ready), Some((None, true))),
        (absent, Some(downloading), Some((cancel, false))),
    ] {
        receive_graphics_card(&mut state, english, card.map(self::card));
        let row = state.voice_section(ONLINE).graphics_card;
        let offers = row.map(|row| (row.setup.map(|setup| setup.action), row.remove.is_some()));
        assert_eq!(offers, shown, "{english:?} {card:?}");
        let refused = shown.is_none_or(|(setup, _)| setup.is_none());
        assert_eq!(
            state.voice_setup_intent(SpokenRepliesGpu).is_none(),
            refused,
            "{english:?} {card:?}"
        );
    }
    receive_graphics_card(&mut state, PartState::Ready, Some(card(absent)));
    let silent = VoiceHost {
        models: VoiceModels::NONE,
        ..ONLINE
    };
    assert!(state.voice_section(silent).graphics_card.is_none());
}

/// No state of the card's voice says that spoken replies stopped, since the other voice goes on.
#[test]
fn the_graphics_cards_voice_says_why_it_isnt_speaking() {
    let mut state = connected();
    let failed = |key, installed| PartState::Failed { key, installed };
    for (observed, status, setup, removes) in [
        (
            PartState::NotInstalled,
            Text::VoiceNotInstalled,
            Some(VoiceAction::Install),
            false,
        ),
        (PartState::Ready, Text::VoiceInstalled, None, true),
        (
            PartState::Unloaded,
            Text::VoiceGraphicsCardWaiting,
            None,
            true,
        ),
        (
            failed(ErrorKey::VoiceLoad, true),
            Text::VoiceGraphicsCardFailed,
            Some(VoiceAction::Retry),
            true,
        ),
        (
            failed(ErrorKey::VoiceDownload, false),
            Text::VoiceNotInstalled,
            Some(VoiceAction::Retry),
            false,
        ),
        (
            failed(ErrorKey::VoiceRuntimeMissing, false),
            Text::VoiceNotInstalled,
            Some(VoiceAction::Retry),
            false,
        ),
        (
            PartState::Unavailable,
            Text::VoiceGraphicsCardRestart,
            None,
            false,
        ),
    ] {
        receive_graphics_card(&mut state, PartState::Ready, Some(card(observed)));
        let model = state.voice_section(ONLINE).graphics_card.expect("offered");
        assert_eq!(model.installed_bytes, 1_478_865_696);
        assert_eq!(model.line_status, status, "{observed:?}");
        assert_eq!(
            model.setup.map(|intent| intent.action),
            setup,
            "{observed:?}"
        );
        assert_eq!(model.remove.is_some(), removes, "{observed:?}");
        if setup == Some(VoiceAction::Retry) {
            let label = model.setup.map(VoiceIntent::label);
            assert_eq!(label, Some(Text::VoiceRetryModel), "{observed:?}");
        }
    }
}

/// Until the brain answers, the pressed model's line says what it's doing, and no other line changes.
#[test]
fn a_pressed_model_says_what_it_is_doing_until_the_answer() {
    let downloading = PartState::Downloading { done: 1, total: 2 };
    let failed = PartState::Failed {
        key: ErrorKey::VoiceDownload,
        installed: false,
    };
    for (observed, waiting) in [
        (PartState::NotInstalled, Text::VoiceStarting),
        (failed, Text::VoiceStarting),
        (downloading, Text::VoiceCancelling),
        (PartState::Ready, Text::VoiceRemoving),
    ] {
        for part in [SpeechInput, SpokenReplies, SpokenRepliesGpu] {
            let mut state = connected();
            let mut view = VoiceView {
                speech_input: PartState::Unloaded,
                spoken_replies: PartState::Ready,
                multilingual: None,
                gpu: Some(card(PartState::Unloaded)),
            };
            match part {
                SpeechInput => view.speech_input = observed,
                SpokenReplies => view.spoken_replies = observed,
                _ => view.gpu = Some(card(observed)),
            }
            assert!(state.receive_voice(Some(7), 7, view));
            let lines = |state: &Settings| {
                [SpeechInput, SpokenReplies, SpokenRepliesGpu]
                    .map(|part| state.voice_model(part, ONLINE).line_status)
            };
            let before = lines(&state);
            let row = state.voice_model(part, ONLINE);
            let intent = row.setup.or(row.remove).expect("something to press");
            assert!(state.send_voice_setup(intent, Some(7), |_| true));
            let mut expected = before;
            expected[index(part)] = waiting;
            assert_eq!(lines(&state), expected, "{part:?} {observed:?}");

            state.set_view(saved(SttUnload::Kept), Update::Answer);
            assert_eq!(lines(&state), before, "{part:?} {observed:?}");
        }
    }

    let mut state = connected();
    receive(&mut state, SpeechInput, PartState::Unloaded);
    let reload = model(&state, SpeechInput, ONLINE).setup.expect("reload");
    let load = SettingsOp::LoadSpeechInput;
    send(&mut state, reload, VoiceAction::Reload, load);
    let status = model(&state, SpeechInput, ONLINE).line_status;
    assert_eq!(status, Text::VoiceReloading);
}

fn index(part: VoicePart) -> usize {
    match part {
        SpeechInput => 0,
        SpokenReplies => 1,
        SpokenRepliesGpu | SpokenRepliesMultilingual => 2,
    }
}

/// A worker that wouldn't stop leaves the voice out until a restart, which isn't the card's fault.
#[test]
fn a_stuck_graphics_cards_voice_asks_for_a_restart() {
    let mut state = connected();
    for english in [PartState::Ready, PartState::NotInstalled] {
        let stuck = CardVoice {
            state: PartState::Unavailable,
            setup: false,
            files: true,
        };
        receive_graphics_card(&mut state, english, Some(stuck));
        let row = state.voice_section(ONLINE).graphics_card.expect("shown");
        assert_eq!(row.line_status, Text::VoiceGraphicsCardRestart);
        assert_eq!((row.setup, row.remove), (None, None));
    }
}

/// Files can be removed whether or not the voice could be set up, and a card that can't run it is
/// never offered a download.
#[test]
fn files_of_the_graphics_cards_voice_can_be_removed_on_their_own() {
    let mut state = connected();
    let absent = PartState::NotInstalled;
    let unavailable = |installed| PartState::Failed {
        key: ErrorKey::VoiceUnavailable,
        installed,
    };
    let install = Some(VoiceAction::Install);
    for (english, state_now, setup, status, action) in [
        (
            PartState::Ready,
            absent,
            true,
            Text::VoiceNotInstalled,
            install,
        ),
        (absent, absent, true, Text::VoiceNotInstalled, None),
        (
            PartState::Ready,
            unavailable(false),
            false,
            Text::VoiceGraphicsCardUnfit,
            None,
        ),
        (
            absent,
            unavailable(true),
            false,
            Text::VoiceGraphicsCardUnfit,
            None,
        ),
    ] {
        let left = CardVoice {
            state: state_now,
            setup,
            files: true,
        };
        receive_graphics_card(&mut state, english, Some(left));
        let row = state.voice_section(ONLINE).graphics_card.expect("shown");
        assert_eq!(row.line_status, status, "{left:?}");
        assert_eq!(row.setup.map(|setup| setup.action), action, "{left:?}");
        let remove = row.remove.expect("removable");
        send(
            &mut state,
            remove,
            VoiceAction::Remove,
            SettingsOp::RemoveVoice(SpokenRepliesGpu),
        );
        state = connected();
    }
}

#[test]
fn a_language_is_saved_once_and_says_when_its_voice_is_missing() {
    let mut state = connected();
    receive_languages(&mut state, PartState::Ready, Some(PartState::NotInstalled));
    assert!(!state.send_spoken_language(SpokenLanguage::English, |_| unreachable!()));
    let mut sent = None;
    assert!(state.send_spoken_language(SpokenLanguage::French, |op| {
        sent = Some(op);
        true
    }));
    assert_eq!(
        sent,
        Some(SettingsOp::SetSpokenLanguage(SpokenLanguage::French))
    );
    assert!(!state.send_spoken_language(SpokenLanguage::Spanish, |_| unreachable!()));
    let languages = state.voice_section(ONLINE).languages.expect("offered");
    assert_eq!(languages.language.choice, Some(SpokenLanguage::French));
    assert!(languages.language.pending);
    assert!(languages.voice_missing);

    let mut view = saved(SttUnload::Kept);
    view.spoken_language = SpokenLanguage::French;
    state.set_view(view, Update::Answer);
    let languages = state.voice_section(ONLINE).languages.expect("offered");
    assert!(!languages.language.pending);
    assert!(languages.voice_missing);
    receive_languages(&mut state, PartState::NotInstalled, Some(PartState::Ready));
    let languages = state.voice_section(ONLINE).languages.expect("offered");
    assert!(!languages.voice_missing);

    assert!(!state.send_spoken_language(SpokenLanguage::English, |_| false));
    let languages = state.voice_section(ONLINE).languages.expect("offered");
    assert_eq!(languages.language.choice, Some(SpokenLanguage::French));
    assert_eq!(
        languages.language.send_error,
        Some(Text::SettingsUnavailable)
    );
}

/// Play and the restart note follow the voice that speaks the chosen language, which is the English
/// one while the brain doesn't offer the chosen one's.
#[test]
fn a_sample_plays_only_while_the_chosen_languages_voice_is_ready() {
    let host = VoiceHost {
        sample_available: true,
        ..ONLINE
    };
    for (language, english, others, plays) in [
        (
            SpokenLanguage::English,
            PartState::Ready,
            Some(PartState::NotInstalled),
            true,
        ),
        (
            SpokenLanguage::English,
            PartState::NotInstalled,
            Some(PartState::Ready),
            false,
        ),
        (
            SpokenLanguage::Spanish,
            PartState::Ready,
            Some(PartState::NotInstalled),
            false,
        ),
        (
            SpokenLanguage::Spanish,
            PartState::NotInstalled,
            Some(PartState::Ready),
            true,
        ),
        (SpokenLanguage::Spanish, PartState::Ready, None, true),
        (
            SpokenLanguage::Spanish,
            PartState::NotInstalled,
            None,
            false,
        ),
    ] {
        let mut state = connected();
        let mut view = saved(SttUnload::Kept);
        view.spoken_language = language;
        view.talk_back = true;
        state.set_view(view, Update::SpokenRepliesDefaulted);
        receive_languages(&mut state, english, others);
        let section = state.voice_section(host);
        assert_eq!(
            section.can_play, plays,
            "{language:?} {english:?} {others:?}"
        );
        assert_eq!(
            section.speak_restart_needed, plays,
            "{language:?} {english:?} {others:?}"
        );
    }
}

#[test]
fn one_cancel_shows_while_two_spoken_voices_are_set_up() {
    let mut state = connected();
    receive_languages(&mut state, PartState::Verifying, Some(PartState::Verifying));
    let section = state.voice_section(ONLINE);
    let action = |model: &VoiceModel<'_>| model.setup.map(|intent| intent.action);
    assert_eq!(action(&section.talking_back), Some(VoiceAction::Cancel));
    assert_eq!(action(&section.languages.expect("offered").model), None);
}

//! The installer's start-up, install, cancel and loss rules, on literal views and effects.

use kumochi_protocol::message::{CardVoice, ErrorKey, PartState, VoiceView};
use kumochi_protocol::voice::VoicePart::{self, SpeechInput, SpokenReplies};

use super::{Durable, Effect, Folder, Installer, RemoveAnswer, index};
use crate::voice::download::{DownloadError, FetchPhase, Progress};
use crate::voice::{LoadEvent, LoadReport};

fn report(ask: u64, event: LoadEvent) -> LoadReport {
    LoadReport { ask, event }
}

fn view(speech_input: PartState, spoken_replies: PartState) -> VoiceView {
    VoiceView {
        speech_input,
        spoken_replies,
        multilingual: None,
        gpu: None,
    }
}

/// The graphics card's voice on a computer that can run it.
#[expect(clippy::fn_params_excessive_bools, reason = "what the disk says")]
fn card(state: PartState, files: bool) -> CardVoice {
    CardVoice {
        state,
        setup: true,
        files,
    }
}

/// As [`view`], where the other languages' voice could be installed too.
fn offered(speech_input: PartState, spoken_replies: PartState) -> VoiceView {
    VoiceView {
        multilingual: Some(PartState::NotInstalled),
        gpu: Some(card(PartState::NotInstalled, false)),
        ..view(speech_input, spoken_replies)
    }
}

fn failed(key: ErrorKey) -> PartState {
    PartState::Failed {
        key,
        installed: true,
    }
}

fn failed_absent(key: ErrorKey) -> PartState {
    PartState::Failed {
        key,
        installed: false,
    }
}

#[test]
fn off_retires_a_loading_input_ask_and_does_not_replay_a_request_on_enable() {
    let mut installer = both_loading();
    assert_eq!(
        installer.set_input_enabled(false),
        [Effect::Unload {
            part: SpeechInput,
            ask: 1
        }]
    );
    assert_eq!(
        installer.load_input_refusal(),
        Some(ErrorKey::HoldToTalkOff)
    );
    assert_eq!(installer.reload_input(), []);
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.reported(SpeechInput, report(11, LoadEvent::Lost)),
        []
    );
    assert_eq!(installer.view().speech_input, PartState::Loading);
    assert_eq!(
        installer.reported(SpokenReplies, report(2, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Discarded)),
        []
    );
    assert_eq!(
        installer.view(),
        view(PartState::Unloaded, PartState::Ready)
    );
    assert_eq!(installer.set_input_enabled(true), []);
    assert_eq!(
        installer.view(),
        view(PartState::Unloaded, PartState::Ready)
    );
    assert_eq!(
        installer.reload_input(),
        [Effect::Load {
            part: SpeechInput,
            ask: 5
        }]
    );
}

#[test]
fn a_fresh_off_install_that_loses_its_worker_during_activation_does_not_reload() {
    for (enabled_at_loss, enabled_at_ack) in [(false, false), (false, true), (true, false)] {
        let mut installer = fresh();
        assert_eq!(installer.set_input_enabled(false), []);
        assert_eq!(installer.install(SpeechInput), [fetch(SpeechInput, 5)]);
        assert_eq!(
            installer.fetched(SpeechInput, 5, Ok(())),
            [Effect::Load {
                part: SpeechInput,
                ask: 5
            }]
        );
        assert_eq!(
            installer.reported(SpeechInput, report(5, LoadEvent::Loaded)),
            [Effect::Activate {
                part: SpeechInput,
                token: 5
            }]
        );
        assert_eq!(installer.set_input_enabled(enabled_at_loss), []);
        assert_eq!(
            installer.reported(SpeechInput, report(5, LoadEvent::Lost)),
            []
        );
        assert_eq!(installer.view().speech_input, PartState::Loading);
        assert_eq!(installer.set_input_enabled(enabled_at_ack), []);
        assert_eq!(installer.activated(SpeechInput, 5, Ok(())), []);
        assert_eq!(installer.view().speech_input, PartState::Unloaded);
    }
}

#[test]
fn stale_load_does_not_start_install_or_retry() {
    let mut absent = fresh();
    assert_eq!(
        absent.load_input_refusal(),
        Some(ErrorKey::VoiceUnavailable)
    );
    assert_eq!(absent.reload_input(), []);
    assert_eq!(absent.view().speech_input, PartState::NotInstalled);
    let (mut broken, startup) = Installer::start(
        [
            Durable::Installed,
            Durable::Absent,
            Durable::Absent,
            Durable::Absent,
        ],
        [false, true, false, false].map(Ok),
        [true, true, false, false],
        &[],
        true,
    );
    assert_eq!(startup, []);
    assert_eq!(
        broken.load_input_refusal(),
        Some(ErrorKey::VoiceUnavailable)
    );
    assert_eq!(broken.reload_input(), []);
    assert_eq!(broken.view().speech_input, failed(ErrorKey::VoiceCorrupt));
    assert_eq!(broken.install(SpeechInput), [fetch(SpeechInput, 5)]);
}

#[test]
fn each_part_is_indexed_by_its_place_in_all() {
    for (place, part) in VoicePart::ALL.into_iter().enumerate() {
        assert_eq!(super::index(part), place, "{part:?}");
    }
}

#[test]
fn an_unsupported_platform_never_restarts_downloads() {
    for part in VoicePart::ALL {
        let mut installer = fresh();
        assert_eq!(installer.install(part), [fetch(part, 5)]);
        assert_eq!(
            installer.fetched(part, 5, Err(DownloadError::UnsupportedPlatform)),
            []
        );
        assert_eq!(
            installer.parts[super::index(part)].state(),
            failed_absent(ErrorKey::UnsupportedPlatform)
        );
        assert_eq!(installer.install(part), []);
    }
}

#[test]
fn a_load_that_finds_a_changed_file_says_corrupt_and_keeps_the_part_installed() {
    for part in [SpeechInput, SpokenReplies] {
        let mut installer = both_loading();
        let ask = u64::try_from(super::index(part)).unwrap() + 1;
        for event in [LoadEvent::Corrupt, LoadEvent::Loaded] {
            assert_eq!(installer.reported(part, report(ask, event)), []);
            assert_eq!(
                installer.parts[super::index(part)].state(),
                failed(ErrorKey::VoiceCorrupt),
                "{part:?} after {event:?}"
            );
        }
    }
}

#[test]
fn model_paths_have_one_actionable_failure_after_fetch_startup_and_load() {
    for part in [SpeechInput, SpokenReplies] {
        let mut installer = fresh();
        assert_eq!(installer.install(part), [fetch(part, 5)]);
        assert_eq!(
            installer.fetched(part, 5, Err(DownloadError::ModelPath)),
            []
        );
        assert_eq!(
            installer.parts[super::index(part)].state(),
            failed_absent(ErrorKey::VoiceModelPath)
        );

        let (installer, effects) = Installer::start(
            [
                Durable::Installed,
                Durable::Installed,
                Durable::Absent,
                Durable::Absent,
            ],
            [Err(ErrorKey::VoiceModelPath); VoicePart::COUNT],
            [true, true, false, false],
            &[],
            true,
        );
        assert_eq!(effects, []);
        assert_eq!(
            installer.parts[super::index(part)].state(),
            failed(ErrorKey::VoiceModelPath)
        );

        let mut installer = both_loading();
        let ask = u64::try_from(super::index(part)).unwrap() + 1;
        assert_eq!(
            installer.reported(part, report(ask, LoadEvent::ModelPath)),
            []
        );
        assert_eq!(
            installer.parts[super::index(part)].state(),
            failed(ErrorKey::VoiceModelPath)
        );
        assert_eq!(installer.reported(part, report(ask, LoadEvent::Loaded)), []);
        assert_eq!(
            installer.parts[super::index(part)].state(),
            failed(ErrorKey::VoiceModelPath)
        );
        assert_eq!(
            installer.remove(part, super::Folder::Present),
            (super::RemoveAnswer::Intent { token: 5 }, vec![])
        );
    }
}

#[test]
fn an_unavailable_owner_keeps_its_phase_and_models_and_cannot_be_revived_or_deleted() {
    use super::{Folder, RemoveAnswer, index};

    for stage in 0..4 {
        let mut installer = both_loading();
        if stage > 0 {
            assert_eq!(
                installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
                []
            );
        }
        if stage > 1 {
            assert_eq!(
                installer.remove(SpeechInput, Folder::Present),
                (RemoveAnswer::Intent { token: 5 }, vec![])
            );
        }
        if stage > 2 {
            assert_eq!(
                installer.intended(SpeechInput, 5, Ok(())),
                [Effect::Unload {
                    part: SpeechInput,
                    ask: 1
                }]
            );
        }
        let phase = installer.parts[index(SpeechInput)].phase;
        let token = installer.parts[index(SpeechInput)].token;
        assert_eq!(
            installer.reported(SpeechInput, report(101, LoadEvent::Unavailable)),
            []
        );
        assert!(installer.parts[index(SpeechInput)].available);
        assert_eq!(
            installer.reported(SpeechInput, report(1, LoadEvent::Unavailable)),
            []
        );
        assert_eq!(installer.view().speech_input, PartState::Unavailable);
        assert!(!installer.ready(SpeechInput));
        assert_eq!(installer.install(SpeechInput), []);
        assert_eq!(installer.reload_input(), []);
        assert_eq!(installer.cancel(), []);
        for event in [
            LoadEvent::Loaded,
            LoadEvent::Lost,
            LoadEvent::Unloaded,
            LoadEvent::Failed,
            LoadEvent::ModelPath,
        ] {
            assert_eq!(installer.reported(SpeechInput, report(1, event)), []);
            assert_eq!(installer.view().speech_input, PartState::Unavailable);
        }
        assert_eq!(
            installer.remove(SpeechInput, Folder::Present),
            (RemoveAnswer::Refused, vec![])
        );
        let entry = &installer.parts[index(SpeechInput)];
        assert_eq!(entry.models, [1]);
        assert_eq!(entry.phase, phase);
        assert_eq!(entry.token, token);
    }
}

/// Both parts installed, whole and with their handles; each is loading.
fn both_loading() -> Installer {
    let (installer, loads) = Installer::start(
        [
            Durable::Installed,
            Durable::Installed,
            Durable::Absent,
            Durable::Absent,
        ],
        [true, true, false, false].map(Ok),
        [true, true, false, false],
        &[],
        true,
    );
    assert_eq!(
        loads,
        [
            Effect::Load {
                part: SpeechInput,
                ask: 1
            },
            Effect::Load {
                part: SpokenReplies,
                ask: 2
            }
        ]
    );
    installer
}

#[test]
fn an_idle_unloaded_part_removes_without_an_extra_unload_or_reload() {
    use super::{Folder, RemoveAnswer};

    let mut installer = both_loading();
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(installer.view().speech_input, PartState::Unloaded);
    assert_eq!(
        installer.remove(SpeechInput, Folder::Present),
        (RemoveAnswer::Intent { token: 5 }, vec![])
    );
    assert_eq!(
        installer.intended(SpeechInput, 5, Ok(())),
        [Effect::Delete {
            part: SpeechInput,
            token: 5
        }]
    );
    assert_eq!(installer.install(SpeechInput), []);
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(installer.view().speech_input, PartState::NotInstalled);
}

#[test]
fn key_down_reloads_only_after_the_matching_idle_report_with_a_fresh_ask() {
    let mut installer = both_loading();
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.reported(SpokenReplies, report(2, LoadEvent::Loaded)),
        []
    );
    assert_eq!(installer.reload_input(), []);
    assert_eq!(
        installer.reported(SpeechInput, report(11, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(installer.reload_input(), []);
    assert_eq!(installer.view(), view(PartState::Ready, PartState::Ready));
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(
        installer.reload_input(),
        [Effect::Load {
            part: SpeechInput,
            ask: 5
        }]
    );
    assert_eq!(installer.parts[0].durable, Durable::Installed);
    assert_eq!(installer.parts[0].models, [5]);
    assert_eq!(installer.view(), view(PartState::Loading, PartState::Ready));
    assert_eq!(installer.reload_input(), []);
    assert_eq!(installer.next_token, 6);
    assert_eq!(
        installer.reported(SpeechInput, report(5, LoadEvent::Loaded)),
        []
    );
    assert_eq!(installer.view(), view(PartState::Ready, PartState::Ready));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one state sequence checks reload suppression through removal and shutdown"
)]
fn ineligible_key_down_never_queues_an_install_or_replays_after_removal() {
    use super::{Folder, RemoveAnswer};

    fn dropped(installer: &mut Installer) {
        let before = installer.view();
        let token = installer.parts[0].token;
        let next = installer.next_token;
        assert_eq!(installer.reload_input(), []);
        assert_eq!(installer.view(), before);
        assert_eq!(installer.parts[0].token, token);
        assert_eq!(installer.next_token, next);
        assert!(!installer.parts[0].install_after);
    }

    for (durable, whole, available, expected) in [
        (Durable::Absent, true, true, PartState::NotInstalled),
        (
            Durable::Installed,
            false,
            true,
            failed(ErrorKey::VoiceCorrupt),
        ),
        (
            Durable::Installed,
            true,
            false,
            failed(ErrorKey::VoiceUnavailable),
        ),
        (Durable::Installed, true, true, PartState::Loading),
    ] {
        let (mut installer, _) = Installer::start(
            [durable, Durable::Absent, Durable::Absent, Durable::Absent],
            [whole, true, false, false].map(Ok),
            [available, true, false, false],
            &[],
            true,
        );
        assert_eq!(installer.view(), view(expected, PartState::NotInstalled));
        dropped(&mut installer);
    }

    let mut cancelling = both_loading();
    assert_eq!(
        cancelling.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        cancelling.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(
        cancelling.reload_input(),
        [Effect::Load {
            part: SpeechInput,
            ask: 5
        }]
    );
    assert_eq!(
        cancelling.cancel(),
        [Effect::Unload {
            part: SpeechInput,
            ask: 5
        }]
    );
    dropped(&mut cancelling);

    for committed in [false, true] {
        let mut installer = both_loading();
        assert_eq!(
            installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
            []
        );
        assert_eq!(
            installer.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
            []
        );
        assert_eq!(
            installer.remove(SpeechInput, Folder::Present),
            (RemoveAnswer::Intent { token: 5 }, vec![])
        );
        assert_eq!(installer.view().speech_input, PartState::Unloaded);
        dropped(&mut installer);
        if committed {
            assert_eq!(
                installer.intended(SpeechInput, 5, Ok(())),
                [Effect::Delete {
                    part: SpeechInput,
                    token: 5
                }]
            );
            dropped(&mut installer);
            assert_eq!(
                installer.deleted(SpeechInput, 5, Folder::Missing),
                [Effect::Clear { part: SpeechInput }]
            );
            dropped(&mut installer);
            assert_eq!(installer.cleared(SpeechInput, Ok(())), []);
            assert_eq!(installer.view().speech_input, PartState::NotInstalled);
            dropped(&mut installer);
        } else {
            assert_eq!(
                installer.intended(SpeechInput, 5, Err(ErrorKey::SettingsRefused)),
                []
            );
            assert_eq!(installer.view().speech_input, PartState::Unloaded);
            assert_eq!(
                installer.reload_input(),
                [Effect::Load {
                    part: SpeechInput,
                    ask: 6
                }]
            );
            assert_eq!(
                installer.reported(SpeechInput, report(6, LoadEvent::Failed)),
                []
            );
            assert_eq!(installer.view().speech_input, failed(ErrorKey::VoiceLoad));
            dropped(&mut installer);
        }
    }

    let mut removing = both_loading();
    assert_eq!(
        removing.remove(SpeechInput, Folder::Present),
        (RemoveAnswer::Intent { token: 5 }, vec![])
    );
    assert_eq!(
        removing.intended(SpeechInput, 5, Ok(())),
        [Effect::Unload {
            part: SpeechInput,
            ask: 1
        }]
    );
    dropped(&mut removing);
    assert_eq!(
        removing.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
        [Effect::Delete {
            part: SpeechInput,
            token: 5
        }]
    );
    assert_eq!(removing.deleted(SpeechInput, 5, Folder::Present), []);
    dropped(&mut removing);
    assert_eq!(
        removing.view().speech_input,
        failed_absent(ErrorKey::VoiceStorage)
    );

    let mut quitting = both_loading();
    assert_eq!(
        quitting.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        quitting.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(quitting.quit(), []);
    dropped(&mut quitting);
    assert_eq!(quitting.view().speech_input, PartState::Unloaded);
}

#[test]
fn cancelling_an_explicit_idle_reload_waits_for_release_and_fences_late_success() {
    let mut installer = both_loading();
    assert_eq!(installer.cancel(), []);
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(
        installer.reload_input(),
        [Effect::Load {
            part: SpeechInput,
            ask: 5
        }]
    );
    assert_eq!(
        installer.cancel(),
        [Effect::Unload {
            part: SpeechInput,
            ask: 5
        }]
    );
    assert_eq!(installer.parts[0].durable, Durable::Installed);
    assert_eq!(installer.parts[0].models, [5]);
    assert_eq!(installer.view().speech_input, PartState::Loading);
    assert_eq!(installer.cancel(), []);
    assert_eq!(
        installer.reported(SpeechInput, report(5, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(installer.parts[0].models, [5]);
    assert!(!installer.ready(SpeechInput));
    assert_eq!(installer.view().speech_input, PartState::Loading);
    assert_eq!(installer.install(SpeechInput), []);
    assert_eq!(
        installer.reported(SpeechInput, report(5, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(installer.parts[0].models, Vec::<u64>::new());
    assert_eq!(installer.parts[0].durable, Durable::Installed);
    assert_eq!(installer.view().speech_input, PartState::Unloaded);
    assert_eq!(
        installer.reload_input(),
        [Effect::Load {
            part: SpeechInput,
            ask: 6
        }]
    );
    assert_eq!(
        installer.reported(SpeechInput, report(5, LoadEvent::Loaded)),
        []
    );
    assert_eq!(installer.view().speech_input, PartState::Loading);
    assert_eq!(installer.parts[0].models, [6]);
    assert_eq!(
        installer.reported(SpeechInput, report(6, LoadEvent::Loaded)),
        []
    );
    assert_eq!(installer.view().speech_input, PartState::Ready);
}

#[test]
fn idle_release_during_a_refused_remove_is_replayed_before_a_later_reload() {
    use super::{Folder, RemoveAnswer};

    let mut installer = both_loading();
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.remove(SpeechInput, Folder::Present),
        (RemoveAnswer::Intent { token: 5 }, vec![])
    );
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(installer.view().speech_input, PartState::Ready);
    assert_eq!(
        installer.intended(SpeechInput, 5, Err(ErrorKey::SettingsRefused)),
        []
    );
    assert_eq!(installer.view().speech_input, PartState::Unloaded);
    assert_eq!(
        installer.reload_input(),
        [Effect::Load {
            part: SpeechInput,
            ask: 6
        }]
    );
    assert_eq!(installer.install(SpeechInput), []);
    assert_eq!(
        installer.reported(SpeechInput, report(6, LoadEvent::Failed)),
        []
    );
    assert_eq!(installer.view().speech_input, failed(ErrorKey::VoiceLoad));
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(installer.view().speech_input, failed(ErrorKey::VoiceLoad));
}

#[test]
fn quit_does_not_reload_a_dormant_installed_model() {
    let mut installer = both_loading();
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Unloaded)),
        []
    );
    assert_eq!(installer.quit(), []);
    assert_eq!(installer.install(SpeechInput), []);
    assert_eq!(installer.view().speech_input, PartState::Unloaded);
}

#[test]
fn start_up_loads_each_whole_installed_part_and_nothing_else() {
    let (installer, loads) = Installer::start(
        [
            Durable::Installed,
            Durable::Absent,
            Durable::Absent,
            Durable::Absent,
        ],
        [true, false, false, false].map(Ok),
        [true, true, false, false],
        &[],
        true,
    );
    assert_eq!(
        loads,
        [Effect::Load {
            part: SpeechInput,
            ask: 1
        }]
    );
    assert_eq!(
        installer.view(),
        view(PartState::Loading, PartState::NotInstalled)
    );
    assert!(!installer.ready(SpeechInput));
}

#[test]
fn a_part_with_a_short_file_is_corrupt_and_never_loads() {
    let (mut installer, loads) = Installer::start(
        [
            Durable::Installed,
            Durable::Installed,
            Durable::Absent,
            Durable::Absent,
        ],
        [false, true, false, false].map(Ok),
        [true, true, false, false],
        &[],
        true,
    );
    assert_eq!(
        loads,
        [Effect::Load {
            part: SpokenReplies,
            ask: 2
        }]
    );
    assert_eq!(
        installer.view(),
        view(failed(ErrorKey::VoiceCorrupt), PartState::Loading)
    );
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.view().speech_input,
        failed(ErrorKey::VoiceCorrupt)
    );
}

#[test]
fn a_handle_that_didnt_start_cannot_be_retried_in_the_same_session() {
    let (mut installer, loads) = Installer::start(
        [
            Durable::Installed,
            Durable::Absent,
            Durable::Absent,
            Durable::Absent,
        ],
        [true, true, false, false].map(Ok),
        [false, false, false, false],
        &[],
        true,
    );
    assert_eq!(loads, []);
    let fixed = view(
        failed(ErrorKey::VoiceUnavailable),
        failed_absent(ErrorKey::VoiceUnavailable),
    );
    assert_eq!(installer.view(), fixed);
    for part in [SpeechInput, SpokenReplies] {
        assert_eq!(installer.install(part), []);
        for ask in 1..=2 {
            assert_eq!(installer.reported(part, report(ask, LoadEvent::Loaded)), []);
        }
    }
    assert_eq!(installer.view(), fixed, "never Loading or Ready");
}

#[test]
fn removal_cleanup_does_not_make_an_absent_owner_retryable() {
    for result in [Ok(()), Err(ErrorKey::VoiceStorage)] {
        let (mut installer, _) = Installer::start(
            [
                Durable::Absent,
                Durable::Removing,
                Durable::Absent,
                Durable::Absent,
            ],
            [true; VoicePart::COUNT].map(Ok),
            [true, false, false, false],
            &[],
            true,
        );
        let unavailable = failed_absent(ErrorKey::VoiceUnavailable);
        assert_eq!(installer.view().spoken_replies, unavailable);
        assert_eq!(installer.cleared(SpokenReplies, result), []);
        assert_eq!(installer.view().spoken_replies, unavailable);
        assert_eq!(installer.install(SpokenReplies), []);
    }
}

#[test]
fn a_loaded_part_is_ready_and_the_other_part_waits_for_its_own_report() {
    let mut installer = both_loading();
    assert_eq!(
        installer.reported(SpokenReplies, report(2, LoadEvent::Loaded)),
        []
    );
    assert!(installer.ready(SpokenReplies));
    assert!(!installer.ready(SpeechInput));
    assert_eq!(installer.view(), view(PartState::Loading, PartState::Ready));
}

#[test]
fn a_failed_load_is_a_load_failure_of_an_installed_part() {
    for event in [LoadEvent::Failed, LoadEvent::Discarded, LoadEvent::Unloaded] {
        let mut installer = both_loading();
        assert_eq!(installer.reported(SpeechInput, report(1, event)), []);
        assert_eq!(
            installer.view(),
            view(failed(ErrorKey::VoiceLoad), PartState::Loading),
            "{event:?}"
        );
    }
}

#[test]
fn a_loss_reloads_once_and_a_second_loss_is_a_load_failure() {
    for ready in [false, true] {
        let mut installer = both_loading();
        if ready {
            installer.reported(SpeechInput, report(1, LoadEvent::Loaded));
        }
        assert_eq!(
            installer.reported(SpeechInput, report(1, LoadEvent::Lost)),
            [Effect::Load {
                part: SpeechInput,
                ask: 5
            }]
        );
        assert_eq!(installer.view().speech_input, PartState::Loading);
        installer.reported(SpeechInput, report(5, LoadEvent::Loaded));
        for event in [LoadEvent::Lost, LoadEvent::Loaded, LoadEvent::Failed] {
            assert_eq!(installer.reported(SpeechInput, report(1, event)), []);
            assert_eq!(installer.view().speech_input, PartState::Ready);
            assert!(installer.ready(SpeechInput));
        }
        assert_eq!(
            installer.reported(SpeechInput, report(5, LoadEvent::Lost)),
            []
        );
        assert_eq!(
            installer.view(),
            view(failed(ErrorKey::VoiceLoad), PartState::Loading)
        );
    }
}

#[test]
fn a_loss_while_loading_reloads_too_and_each_part_has_its_own_allowance() {
    let mut installer = both_loading();
    assert_eq!(
        installer.reported(SpeechInput, report(1, LoadEvent::Lost)),
        [Effect::Load {
            part: SpeechInput,
            ask: 5
        }]
    );
    assert_eq!(
        installer.reported(SpokenReplies, report(2, LoadEvent::Lost)),
        [Effect::Load {
            part: SpokenReplies,
            ask: 6
        }]
    );
    assert_eq!(
        installer.view(),
        view(PartState::Loading, PartState::Loading)
    );
}

#[test]
fn a_held_install_downloads_nothing_until_the_erase_lets_go() {
    let mut installer = fresh();
    assert_eq!(installer.hold_fetches(), []);
    assert_eq!(installer.install(SpeechInput), [], "queued, not fetched");
    assert!(!installer.fetching());
    assert_eq!(installer.release_fetches(), [fetch(SpeechInput, 5)]);
    assert!(installer.fetching());
}

/// Neither part installed, both handles started; the next token is 3.
fn fresh() -> Installer {
    let (installer, effects) = Installer::start(
        [Durable::Absent; VoicePart::COUNT],
        [true; VoicePart::COUNT].map(Ok),
        [true; VoicePart::COUNT],
        &[],
        true,
    );
    assert_eq!(effects, []);
    installer
}

fn fetch(part: VoicePart, token: u64) -> Effect {
    Effect::Fetch { part, token }
}

fn load(part: VoicePart, ask: u64) -> Effect {
    Effect::Load { part, ask }
}

#[test]
fn a_fresh_install_verifies_downloads_loads_and_is_ready_only_once_written() {
    for (part, downloading) in [(SpeechInput, true), (SpokenReplies, false)] {
        let mut installer = fresh();
        let expected_view = |state| match part {
            SpeechInput => offered(state, PartState::NotInstalled),
            _ => offered(PartState::NotInstalled, state),
        };
        assert_eq!(installer.install(part), [fetch(part, 5)]);
        assert_eq!(installer.view(), expected_view(PartState::Verifying));
        let (phase, done, expected) = if downloading {
            (
                FetchPhase::Downloading,
                3,
                PartState::Downloading { done: 3, total: 9 },
            )
        } else {
            (FetchPhase::Verifying, 9, PartState::Verifying)
        };
        installer.progress(
            part,
            5,
            Progress {
                phase,
                done,
                total: 9,
            },
        );
        assert_eq!(installer.view(), expected_view(expected));
        assert_eq!(installer.fetched(part, 5, Ok(())), [load(part, 5)]);
        assert_eq!(installer.view(), expected_view(PartState::Loading));
        assert_eq!(
            installer.reported(part, report(5, LoadEvent::Loaded)),
            [Effect::Activate { part, token: 5 }]
        );
        assert_eq!(installer.cancel(), []);
        assert_eq!(
            installer.view(),
            expected_view(PartState::Loading),
            "not before the write"
        );
        assert!(!installer.ready(part));
        assert_eq!(installer.activated(part, 5, Ok(())), []);
        assert_eq!(installer.view(), expected_view(PartState::Ready));
        assert!(installer.ready(part));
    }
}

#[test]
fn the_graphics_card_voice_can_retry_after_a_missing_runtime_without_loading() {
    let mut installer = fresh();
    let gpu = VoicePart::SpokenRepliesGpu;
    assert_eq!(installer.install(gpu), [fetch(gpu, 5)]);
    assert_eq!(
        installer.fetched(gpu, 5, Err(DownloadError::RuntimeMissing)),
        []
    );
    assert_eq!(
        installer.view().gpu.unwrap().state,
        failed_absent(ErrorKey::VoiceRuntimeMissing)
    );
    assert_eq!(installer.install(gpu), [fetch(gpu, 6)]);
}

#[test]
fn a_failed_fetch_shows_its_key_and_loads_nothing() {
    for (error, key) in [
        (DownloadError::NoSpace { needed: 1 }, ErrorKey::VoiceNoSpace),
        (DownloadError::Refused, ErrorKey::VoiceDownload),
        (DownloadError::Timeout, ErrorKey::VoiceDownload),
        (DownloadError::Transport, ErrorKey::VoiceDownload),
        (DownloadError::Cancelled, ErrorKey::VoiceDownload),
        (DownloadError::Size, ErrorKey::VoiceCorrupt),
        (DownloadError::Hash, ErrorKey::VoiceCorrupt),
        (DownloadError::Io, ErrorKey::VoiceStorage),
    ] {
        let mut installer = fresh();
        installer.install(SpeechInput);
        assert_eq!(
            installer.fetched(SpeechInput, 5, Err(error)),
            [],
            "{error:?}"
        );
        assert_eq!(
            installer.view().speech_input,
            failed_absent(key),
            "{error:?}"
        );
    }
}

#[test]
fn a_fresh_install_that_fails_to_load_is_not_installed_and_writes_nothing() {
    let mut installer = fresh();
    installer.install(SpeechInput);
    installer.fetched(SpeechInput, 5, Ok(()));
    assert_eq!(
        installer.reported(SpeechInput, report(5, LoadEvent::Failed)),
        []
    );
    assert_eq!(
        installer.view().speech_input,
        failed_absent(ErrorKey::VoiceLoad)
    );
}

#[test]
fn a_refused_activate_unloads_and_fails_uninstalled() {
    let mut installer = fresh();
    installer.install(SpokenReplies);
    installer.fetched(SpokenReplies, 5, Ok(()));
    installer.reported(SpokenReplies, report(5, LoadEvent::Loaded));
    assert_eq!(
        installer.activated(SpokenReplies, 5, Err(ErrorKey::SettingsRefused)),
        [Effect::Unload {
            part: SpokenReplies,
            ask: 5
        }]
    );
    assert_eq!(
        installer.view().spoken_replies,
        failed_absent(ErrorKey::SettingsRefused)
    );
    assert!(!installer.ready(SpokenReplies));
}

#[test]
fn a_loss_during_a_refused_activate_fails_and_writes_nothing_more() {
    let mut installer = fresh();
    installer.install(SpokenReplies);
    installer.fetched(SpokenReplies, 5, Ok(()));
    installer.reported(SpokenReplies, report(5, LoadEvent::Loaded));
    assert_eq!(
        installer.reported(SpokenReplies, report(5, LoadEvent::Lost)),
        []
    );
    assert_eq!(
        installer.activated(SpokenReplies, 5, Err(ErrorKey::SettingsRefused)),
        [Effect::Unload {
            part: SpokenReplies,
            ask: 5
        }]
    );
    assert_eq!(
        installer.reported(SpokenReplies, report(6, LoadEvent::Loaded)),
        []
    );
    assert_eq!(
        installer.view().spoken_replies,
        failed_absent(ErrorKey::SettingsRefused)
    );
    assert!(!installer.ready(SpokenReplies));
}

#[test]
fn a_loss_during_the_activate_reloads_once_it_commits() {
    let mut installer = fresh();
    installer.install(SpokenReplies);
    installer.fetched(SpokenReplies, 5, Ok(()));
    installer.reported(SpokenReplies, report(5, LoadEvent::Loaded));
    installer.reported(SpokenReplies, report(5, LoadEvent::Lost));
    assert_eq!(
        installer.activated(SpokenReplies, 5, Ok(())),
        [load(SpokenReplies, 6)]
    );
    assert_eq!(
        installer.reported(SpokenReplies, report(6, LoadEvent::Loaded)),
        []
    );
    assert!(installer.ready(SpokenReplies));
}

#[test]
fn a_loss_during_the_activate_does_not_reload_after_quit() {
    let mut installer = fresh();
    installer.install(SpokenReplies);
    installer.fetched(SpokenReplies, 5, Ok(()));
    installer.reported(SpokenReplies, report(5, LoadEvent::Loaded));
    installer.reported(SpokenReplies, report(5, LoadEvent::Lost));
    assert_eq!(installer.quit(), []);
    assert_eq!(installer.activated(SpokenReplies, 5, Ok(())), []);
    assert_eq!(installer.view().spoken_replies, failed(ErrorKey::VoiceLoad));
    assert!(!installer.ready(SpokenReplies));
}

#[test]
fn a_second_install_waits_for_the_first_fetch() {
    let mut installer = fresh();
    assert_eq!(installer.install(SpeechInput), [fetch(SpeechInput, 5)]);
    assert_eq!(installer.install(SpokenReplies), []);
    assert_eq!(
        installer.view(),
        offered(PartState::Verifying, PartState::Verifying)
    );
    assert_eq!(
        installer.fetched(SpeechInput, 5, Ok(())),
        [load(SpeechInput, 5), fetch(SpokenReplies, 6)]
    );
    assert_eq!(
        installer.fetched(SpeechInput, 5, Ok(())),
        [],
        "a repeated completion is stale"
    );
}

#[test]
fn a_cancelled_fetch_ends_before_the_next_one_starts() {
    let mut installer = fresh();
    installer.install(SpeechInput);
    assert_eq!(installer.cancel(), [Effect::CancelFetch]);
    assert_eq!(installer.view().speech_input, PartState::NotInstalled);
    assert_eq!(
        installer.install(SpeechInput),
        [],
        "the cancelled fetch still holds the part's files"
    );
    assert_eq!(installer.view().speech_input, PartState::Verifying);
    assert_eq!(
        installer.fetched(SpeechInput, 5, Err(DownloadError::Cancelled)),
        [fetch(SpeechInput, 7)]
    );
}

#[test]
fn a_cancelled_load_goes_back_and_its_late_success_is_dropped() {
    let mut installer = fresh();
    installer.install(SpeechInput);
    installer.fetched(SpeechInput, 5, Ok(()));
    assert_eq!(
        installer.cancel(),
        [Effect::Unload {
            part: SpeechInput,
            ask: 5
        }]
    );
    assert_eq!(installer.view().speech_input, PartState::NotInstalled);
    assert_eq!(installer.install(SpeechInput), []);
    assert_eq!(
        installer.reported(SpeechInput, report(5, LoadEvent::Loaded)),
        [],
        "a stale success sends nothing, not even an unload"
    );
    assert_eq!(
        installer.reported(SpeechInput, report(5, LoadEvent::Discarded)),
        [fetch(SpeechInput, 7)]
    );
    assert_eq!(installer.view().speech_input, PartState::Verifying);
    installer.fetched(SpeechInput, 7, Ok(()));
    installer.reported(SpeechInput, report(7, LoadEvent::Loaded));
    installer.activated(SpeechInput, 7, Ok(()));
    assert!(installer.ready(SpeechInput));
}

#[test]
fn a_speech_input_reinstall_waits_for_the_cancelled_workers_exit() {
    reinstall_waits_for_the_workers_exit(SpeechInput);
}

#[test]
fn a_gpu_reinstall_waits_for_the_cancelled_workers_exit() {
    reinstall_waits_for_the_workers_exit(VoicePart::SpokenRepliesGpu);
}

#[test]
fn a_multilingual_reinstall_waits_for_the_cancelled_workers_exit() {
    reinstall_waits_for_the_workers_exit(VoicePart::SpokenRepliesMultilingual);
}

fn reinstall_waits_for_the_workers_exit(part: VoicePart) {
    let (mut installer, startup) = Installer::start(
        [Durable::Absent; VoicePart::COUNT],
        [Ok(false); VoicePart::COUNT],
        [true; VoicePart::COUNT],
        &[],
        true,
    );
    assert_eq!(startup, []);
    assert_eq!(installer.install(part), [fetch(part, 5)]);
    assert_eq!(
        installer.fetched(part, 5, Ok(())),
        [Effect::Load { part, ask: 5 }]
    );
    assert_eq!(installer.cancel(), [Effect::Unload { part, ask: 5 }]);
    assert_eq!(installer.install(part), []);
    assert_eq!(installer.reported(part, report(5, LoadEvent::Loaded)), []);
    assert_eq!(
        installer.reported(part, report(5, LoadEvent::Unloaded)),
        [fetch(part, 7)]
    );
}

#[test]
fn a_ready_gpu_voice_that_gives_way_fails_without_a_reload() {
    let gpu = VoicePart::SpokenRepliesGpu;
    let (mut installer, startup) = Installer::start(
        [
            Durable::Absent,
            Durable::Absent,
            Durable::Installed,
            Durable::Absent,
        ],
        [Ok(false), Ok(false), Ok(true), Ok(false)],
        [true; VoicePart::COUNT],
        &[],
        true,
    );
    let [Effect::Load { ask, .. }] = startup[..] else {
        panic!("one load: {startup:?}");
    };
    installer.reported(gpu, report(ask, LoadEvent::Loaded));
    assert!(installer.ready(gpu));
    assert_eq!(installer.reported(gpu, report(ask, LoadEvent::Failed)), []);
    assert!(!installer.ready(gpu));
}

/// The GPU voice installed and asked to load at start, and that ask.
fn gpu_loading() -> (Installer, u64) {
    let (installer, startup) = Installer::start(
        [
            Durable::Absent,
            Durable::Absent,
            Durable::Installed,
            Durable::Absent,
        ],
        [Ok(false), Ok(false), Ok(true), Ok(false)],
        [true; VoicePart::COUNT],
        &[],
        true,
    );
    let [Effect::Load { ask, .. }] = startup[..] else {
        panic!("one load: {startup:?}");
    };
    (installer, ask)
}

fn asked(effects: &[Effect]) -> u64 {
    let [
        Effect::Load {
            part: VoicePart::SpokenRepliesGpu,
            ask,
        },
    ] = effects[..]
    else {
        panic!("one GPU load: {effects:?}");
    };
    ask
}

#[test]
fn a_gpu_voice_the_card_has_no_room_for_is_asked_for_again() {
    let gpu = VoicePart::SpokenRepliesGpu;
    let (mut installer, mut ask) = gpu_loading();
    assert_eq!(installer.reload_gpu(), [], "a load is under way");
    for _ in 0..3 {
        assert_eq!(installer.reported(gpu, report(ask, LoadEvent::NoRoom)), []);
        assert!(!installer.ready(gpu));
        ask = asked(&installer.reload_gpu());
    }
    installer.reported(gpu, report(ask, LoadEvent::Loaded));
    assert!(installer.ready(gpu));
    assert_eq!(installer.reload_gpu(), [], "it's loaded");

    assert_eq!(installer.reported(gpu, report(ask, LoadEvent::NoRoom)), []);
    assert!(!installer.ready(gpu), "a quiet voice gave way");
    asked(&installer.reload_gpu());
}

#[tokio::test]
async fn a_reloaded_gpu_voice_can_miss_its_first_opening_but_not_its_second() {
    use crate::voice::gpu::tests::{Command, resident};

    let gpu = VoicePart::SpokenRepliesGpu;
    let (mut installer, ask) = gpu_loading();
    installer.reported(gpu, report(ask, LoadEvent::Loaded));
    let reload = asked(&installer.reported(gpu, report(ask, LoadEvent::Lost)));
    let rig = crate::supervise::fixture::start();
    let (commands, mut events) = tokio::sync::mpsc::unbounded_channel();
    let mut voice = resident(&rig, &commands);
    std::sync::Arc::get_mut(&mut voice).unwrap().ask = reload;
    installer.reported(gpu, report(reload, LoadEvent::Loaded));

    voice.missed_opening();
    assert!(voice.usable() && installer.ready(gpu));
    assert!(events.is_empty());
    voice.missed_opening();
    assert!(!voice.usable());
    let Command::Stop(ask, event) = events.try_recv().unwrap() else {
        panic!("two misses retire the worker");
    };
    assert_eq!((ask, event), (reload, LoadEvent::Lost));
    assert_eq!(installer.reported(gpu, report(ask, event)), []);
    assert!(!installer.ready(gpu), "the reload was already spent");
    rig.actor.abort();
}

/// A reload that had no room is given back, but no other refusal earns one.
#[test]
fn a_refused_reload_leaves_the_one_reload_unused() {
    let gpu = VoicePart::SpokenRepliesGpu;
    let (mut installer, ask) = gpu_loading();
    installer.reported(gpu, report(ask, LoadEvent::Loaded));
    let ask = asked(&installer.reported(gpu, report(ask, LoadEvent::Lost)));
    installer.reported(gpu, report(ask, LoadEvent::NoRoom));

    let ask = asked(&installer.reload_gpu());
    installer.reported(gpu, report(ask, LoadEvent::Loaded));
    let ask = asked(&installer.reported(gpu, report(ask, LoadEvent::Lost)));
    installer.reported(gpu, report(ask, LoadEvent::Loaded));
    installer.reported(gpu, report(ask, LoadEvent::NoRoom));
    let ask = asked(&installer.reload_gpu());
    installer.reported(gpu, report(ask, LoadEvent::NoRoom));
    let ask = asked(&installer.reload_gpu());
    installer.reported(gpu, report(ask, LoadEvent::Loaded));
    assert_eq!(installer.reported(gpu, report(ask, LoadEvent::Lost)), []);
    assert_eq!(installer.reload_gpu(), [], "off after a second loss");
}

#[test]
fn a_fresh_gpu_install_is_kept_when_the_card_has_no_room() {
    let gpu = VoicePart::SpokenRepliesGpu;
    let mut installer = fresh();
    assert_eq!(installer.install(gpu), [fetch(gpu, 5)]);
    assert_eq!(installer.fetched(gpu, 5, Ok(())), [load(gpu, 5)]);
    assert_eq!(
        installer.reported(gpu, report(5, LoadEvent::NoRoom)),
        [Effect::Activate {
            part: gpu,
            token: 5
        }]
    );
    assert_eq!(installer.reload_gpu(), [], "not on record yet");
    assert_eq!(installer.activated(gpu, 5, Ok(())), []);
    assert!(!installer.ready(gpu));
    asked(&installer.reload_gpu());
}

#[test]
fn cancel_sends_every_install_back_to_where_it_was() {
    let mut installer = fresh();
    installer.install(SpeechInput);
    installer.fetched(SpeechInput, 5, Err(DownloadError::Timeout));
    assert_eq!(installer.install(SpeechInput), [fetch(SpeechInput, 6)]);
    assert_eq!(installer.install(SpokenReplies), []);
    assert_eq!(installer.cancel(), [Effect::CancelFetch]);
    assert_eq!(
        installer.view(),
        offered(
            failed_absent(ErrorKey::VoiceDownload),
            PartState::NotInstalled
        )
    );
    assert_eq!(
        installer.fetched(SpeechInput, 6, Err(DownloadError::Cancelled)),
        [],
        "nothing is left queued"
    );
}

#[test]
fn a_fresh_install_lost_twice_is_not_installed_and_a_retry_gets_a_new_reload() {
    let mut installer = fresh();
    installer.install(SpeechInput);
    installer.fetched(SpeechInput, 5, Ok(()));
    assert_eq!(
        installer.reported(SpeechInput, report(5, LoadEvent::Lost)),
        [load(SpeechInput, 6)]
    );
    assert_eq!(
        installer.reported(SpeechInput, report(6, LoadEvent::Lost)),
        []
    );
    assert_eq!(
        installer.view().speech_input,
        failed_absent(ErrorKey::VoiceLoad)
    );
    assert_eq!(installer.install(SpeechInput), [fetch(SpeechInput, 8)]);
    installer.fetched(SpeechInput, 8, Ok(()));
    assert_eq!(
        installer.reported(SpeechInput, report(8, LoadEvent::Lost)),
        [load(SpeechInput, 9)]
    );
}

#[test]
fn a_retry_of_an_installed_part_is_ready_without_a_write() {
    let (mut installer, effects) = Installer::start(
        [
            Durable::Installed,
            Durable::Absent,
            Durable::Absent,
            Durable::Absent,
        ],
        [false, true, false, false].map(Ok),
        [true, true, false, false],
        &[],
        true,
    );
    assert_eq!(effects, []);
    assert_eq!(installer.install(SpeechInput), [fetch(SpeechInput, 5)]);
    installer.fetched(SpeechInput, 5, Ok(()));
    assert_eq!(
        installer.reported(SpeechInput, report(5, LoadEvent::Loaded)),
        []
    );
    assert!(installer.ready(SpeechInput));
}

#[test]
fn a_removal_whose_last_write_fails_stays_removing_and_installs_nothing() {
    let (mut installer, effects) = Installer::start(
        [
            Durable::Removing,
            Durable::Absent,
            Durable::Absent,
            Durable::Absent,
        ],
        [true, true, false, false].map(Ok),
        [true, true, false, false],
        &[],
        true,
    );
    assert_eq!(effects, []);
    assert_eq!(installer.view().speech_input, PartState::NotInstalled);
    assert_eq!(
        installer.cleared(SpeechInput, Err(ErrorKey::SettingsRefused)),
        []
    );
    assert_eq!(
        installer.view().speech_input,
        failed_absent(ErrorKey::VoiceStorage)
    );
    assert_eq!(
        installer.install(SpeechInput),
        [Effect::Delete {
            part: SpeechInput,
            token: 5
        }],
        "the cleanup is retried before anything fetches"
    );
    assert_eq!(installer.view().speech_input, PartState::NotInstalled);
}

#[test]
fn an_install_during_a_removals_last_write_starts_once_it_commits() {
    let (mut installer, _) = Installer::start(
        [
            Durable::Removing,
            Durable::Absent,
            Durable::Absent,
            Durable::Absent,
        ],
        [true, true, false, false].map(Ok),
        [true, true, false, false],
        &[],
        true,
    );
    assert_eq!(installer.install(SpeechInput), []);
    assert_eq!(installer.view().speech_input, PartState::NotInstalled);
    assert_eq!(
        installer.cleared(SpeechInput, Ok(())),
        [fetch(SpeechInput, 5)]
    );
    assert_eq!(installer.view().speech_input, PartState::Verifying);
}

/// L2: both parts waiting behind a cancelled fetch start in the order they were asked for, not in
/// part order.
#[test]
fn installs_waiting_behind_a_cancelled_fetch_start_in_request_order() {
    let mut installer = fresh();
    assert_eq!(installer.install(SpeechInput), [fetch(SpeechInput, 5)]);
    assert_eq!(installer.cancel(), [Effect::CancelFetch]);
    assert_eq!(installer.install(SpokenReplies), []);
    assert_eq!(installer.install(SpeechInput), []);
    assert_eq!(
        installer.view(),
        offered(PartState::Verifying, PartState::Verifying)
    );
    assert_eq!(
        installer.fetched(SpeechInput, 5, Err(DownloadError::Cancelled)),
        [fetch(SpokenReplies, 7)]
    );
    assert_eq!(
        installer.fetched(SpokenReplies, 7, Ok(())),
        [load(SpokenReplies, 7), fetch(SpeechInput, 8)]
    );
}

/// A brain that never started the other languages' voice doesn't offer it, while one that can't
/// confirm its worker ended still says so.
#[test]
fn the_other_languages_voice_shows_only_where_this_brain_started_it() {
    let start = |available| {
        let mut durable = [Durable::Absent; VoicePart::COUNT];
        durable[3] = Durable::Installed;
        Installer::start(durable, [Ok(true); VoicePart::COUNT], available, &[], true)
    };
    let (installer, _) = start([true, true, true, false]);
    assert_eq!(installer.view().multilingual, None);
    let (mut installer, effects) = start([true; VoicePart::COUNT]);
    let part = VoicePart::SpokenRepliesMultilingual;
    let ask = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Load { part: loading, ask } if *loading == part => Some(*ask),
            _ => None,
        })
        .expect("an installed voice loads");
    assert_eq!(installer.view().multilingual, Some(PartState::Loading));
    installer.reported(part, report(ask, LoadEvent::Unavailable));
    assert_eq!(installer.view().multilingual, Some(PartState::Unavailable));
}

#[expect(clippy::fn_params_excessive_bools, reason = "whether the card fits")]
fn card_installer(durable: Durable, fits: bool) -> Installer {
    let part = index(VoicePart::SpokenRepliesGpu);
    let mut parts = [Durable::Absent; VoicePart::COUNT];
    parts[part] = durable;
    let mut available = [true; VoicePart::COUNT];
    available[part] = fits;
    Installer::start(parts, [Ok(false); VoicePart::COUNT], available, &[], true).0
}

/// A computer that can't run the voice offers nothing, unless there are files to remove, and then
/// only that: an install asked for anyway fetches nothing.
#[test]
fn files_of_a_card_taken_out_can_only_be_removed() {
    let part = VoicePart::SpokenRepliesGpu;
    for (durable, installed) in [(Durable::Absent, false), (Durable::Installed, true)] {
        let mut installer = card_installer(durable, false);
        assert_eq!(installer.view().gpu, None);

        installer.found_files(part, true);
        let leftover = CardVoice {
            state: PartState::Failed {
                key: ErrorKey::VoiceUnavailable,
                installed,
            },
            setup: false,
            files: true,
        };
        assert_eq!(installer.view().gpu, Some(leftover));
        assert_eq!(installer.install(part), []);

        let (answer, _) = installer.remove(part, Folder::Present);
        let RemoveAnswer::Intent { token } = answer else {
            panic!("the removal is accepted")
        };
        assert_eq!(installer.view().gpu, None);
        let delete = installer.intended(part, token, Ok(()));
        let [Effect::Delete { token, .. }] = delete[..] else {
            panic!("the folder is deleted: {delete:?}")
        };
        assert_eq!(
            installer.deleted(part, token, Folder::Missing),
            [Effect::Clear { part }]
        );
        assert_eq!(installer.cleared(part, Ok(())), []);
        assert_eq!(installer.view().gpu, None);
    }
}

#[test]
fn a_cancelled_first_install_leaves_files_to_remove() {
    let part = VoicePart::SpokenRepliesGpu;
    let mut installer = card_installer(Durable::Absent, true);
    let shown = |state, files| Some(card(state, files));
    assert_eq!(installer.view().gpu, shown(PartState::NotInstalled, false));
    let fetch = installer.install(part);
    let [Effect::Fetch { token, .. }] = fetch[..] else {
        panic!("the files are fetched: {fetch:?}")
    };
    installer.cancel();
    installer.found_files(part, true);
    installer.fetched(part, token, Err(DownloadError::Cancelled));
    assert_eq!(installer.view().gpu, shown(PartState::NotInstalled, true));
    let (answer, _) = installer.remove(part, Folder::Present);
    assert!(matches!(answer, RemoveAnswer::Intent { .. }), "{answer:?}");
}

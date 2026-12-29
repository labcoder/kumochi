//! The Voice settings' microphone row, as every system's adapter fills it: access read without
//! prompting, then the input devices, mapped onto the row's one shared `Observation`. Each
//! system supplies only its reads and its privacy settings link. Never opens a stream.

use std::fmt;

use async_channel::Sender;
use kumochi_protocol::message::MicrophoneId;
use kumochi_shell_core::settings::{MicrophoneAccess, MicrophoneDevice};

use crate::platform::shell::NativeEvent;
use crate::platform::shell::voice_settings::{Observation, PrivacyLaunch, Work};

/// What the system says of this app's microphone access, read without prompting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// Refused: the row blocks and lists nothing.
    Denied,
    /// Not refused: the devices are listed, with what the system said of access.
    Listed(MicrophoneAccess),
}

/// An input device as its system lists it: an opaque ID stable across launches, and its name.
pub(crate) struct Device {
    pub(crate) id: String,
    pub(crate) name: String,
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Device").finish_non_exhaustive()
    }
}

/// The row for `access` and the devices `list` reads, which runs only when access isn't denied.
/// A list that failed, or held no device the row can keep, is `Unknown`, never absence; a device
/// list says nothing of access, so only an allowed read verifies it.
pub(crate) fn observation(
    access: Access,
    list: impl FnOnce() -> Option<Vec<Device>>,
) -> Observation {
    let Access::Listed(access) = access else {
        return Observation::Blocked;
    };
    let Some(listed) = list() else {
        return Observation::Unknown;
    };
    if listed.is_empty() {
        return Observation::Unavailable;
    }
    let devices: Vec<_> = listed
        .into_iter()
        .filter(|device| !device.name.trim().is_empty())
        .filter_map(|device| {
            // Capture looks the saved ID up exactly, so one that saving would change isn't offered.
            let id = MicrophoneId::new(&device.id).ok()?;
            (id.as_str() == device.id).then_some(MicrophoneDevice {
                id,
                name: device.name,
            })
        })
        .collect();
    if devices.is_empty() {
        return Observation::Unknown;
    }
    Observation::Available {
        devices: devices.into(),
        access,
    }
}

/// Carries out `work` on its own thread, off the UI and engine threads, and tells `natives` once:
/// `observe` for a check, `open_privacy` for the settings link, which re-reads access itself.
pub(crate) fn run(
    natives: &Sender<NativeEvent>,
    work: Work,
    observe: fn() -> Observation,
    open_privacy: fn() -> bool,
) {
    let report = natives.clone();
    let started = std::thread::Builder::new()
        .name("microphone-settings".into())
        .spawn(move || {
            drop(report.try_send(match work {
                Work::Observe(ticket) => NativeEvent::MicrophoneObserved(ticket, observe()),
                Work::Privacy(ticket) => NativeEvent::MicrophonePrivacy(
                    ticket,
                    if open_privacy() {
                        PrivacyLaunch::Opened
                    } else {
                        PrivacyLaunch::Unavailable
                    },
                ),
            }));
        });
    if started.is_err() {
        drop(natives.try_send(match work {
            Work::Observe(ticket) => NativeEvent::MicrophoneObserved(ticket, Observation::Unknown),
            Work::Privacy(ticket) => {
                NativeEvent::MicrophonePrivacy(ticket, PrivacyLaunch::Unavailable)
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
        }
    }

    fn mic(id: &str, name: &str) -> MicrophoneDevice {
        MicrophoneDevice {
            id: MicrophoneId::new(id).expect("a valid id"),
            name: name.into(),
        }
    }

    /// Mutations: let a listing stand in for access, call an undecided read a refusal, or an
    /// unasked one a failure.
    #[test]
    fn only_allowed_access_verifies_a_listing() {
        for (access, listed) in [
            (
                Access::Listed(MicrophoneAccess::Allowed),
                MicrophoneAccess::Allowed,
            ),
            (
                Access::Listed(MicrophoneAccess::Unasked),
                MicrophoneAccess::Unasked,
            ),
            (
                Access::Listed(MicrophoneAccess::Unverified),
                MicrophoneAccess::Unverified,
            ),
        ] {
            assert_eq!(
                observation(access, || Some(vec![device(
                    "BuiltInMicrophoneDevice",
                    "MacBook Pro Microphone"
                )])),
                Observation::Available {
                    devices: vec![mic("BuiltInMicrophoneDevice", "MacBook Pro Microphone")].into(),
                    access: listed,
                },
                "{access:?}"
            );
        }
    }

    /// Mutation: list devices while access is denied.
    #[test]
    fn denied_access_is_blocked_without_listing() {
        assert_eq!(
            observation(Access::Denied, || panic!("a denied read lists nothing")),
            Observation::Blocked
        );
    }

    /// Mutations: read a failed list as no microphone, or an empty one as unknown.
    #[test]
    fn a_failed_list_is_unknown_and_an_empty_one_unavailable() {
        assert_eq!(
            observation(Access::Listed(MicrophoneAccess::Allowed), || None),
            Observation::Unknown
        );
        assert_eq!(
            observation(Access::Listed(MicrophoneAccess::Allowed), || Some(
                Vec::new()
            )),
            Observation::Unavailable
        );
    }

    /// Mutations: keep a nameless device or one whose id saving would refuse or change, or call a
    /// list of only those absent.
    #[test]
    fn only_devices_the_row_can_show_and_save_are_kept() {
        let too_long = "u".repeat(1025);
        assert_eq!(
            observation(Access::Listed(MicrophoneAccess::Allowed), || Some(vec![
                device("AppleUSBAudioEngine:1", "USB Mic"),
                device("AppleUSBAudioEngine:1 ", "Padded id"),
                device("AppleUSBAudioEngine:2", " "),
                device("", "No id"),
                device(&too_long, "Long id"),
            ])),
            Observation::Available {
                devices: vec![mic("AppleUSBAudioEngine:1", "USB Mic")].into(),
                access: MicrophoneAccess::Allowed,
            }
        );
        assert_eq!(
            observation(Access::Listed(MicrophoneAccess::Allowed), || Some(vec![
                device("", "No id")
            ])),
            Observation::Unknown
        );
    }

    #[test]
    fn device_metadata_does_not_enter_debug_output() {
        let listed = device("sentinel-endpoint", "sentinel-friendly-name");
        assert_eq!(format!("{listed:?}"), "Device { .. }");
        assert_eq!(
            format!(
                "{:?}",
                observation(Access::Listed(MicrophoneAccess::Allowed), || Some(vec![
                    listed
                ]))
            ),
            "Available(1)"
        );
    }
}

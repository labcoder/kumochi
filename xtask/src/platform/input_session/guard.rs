//! Raw keyboard and mouse input, classified without keeping which key it was.

use anyhow::{Result, ensure};
use kumochi_protocol::constants::FOCUS_INPUT_MARKER;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, MOUSE_MOVE_RELATIVE, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTDEVICE_FLAGS, RAWINPUTHEADER, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
    RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{RI_MOUSE_HWHEEL, RI_MOUSE_WHEEL};

use super::{MARKER, size};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InputClass {
    Keyboard,
    MouseMove { dx: i32, dy: i32 },
    Button,
    Wheel,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PhysicalInput {
    pub(super) class: InputClass,
    pub(super) marker: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Observation {
    pub(super) input: PhysicalInput,
    pub(super) exempt: bool,
}

pub(super) fn raw_devices(root: HWND, flags: RAWINPUTDEVICE_FLAGS) -> Result<()> {
    let devices = [
        RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 6,
            dwFlags: flags,
            hwndTarget: root,
        },
        RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: flags,
            hwndTarget: root,
        },
    ];
    // SAFETY: only this process's registrations change; removal uses a null target as required.
    unsafe { RegisterRawInputDevices(&devices, size::<RAWINPUTDEVICE>()) }?;
    Ok(())
}

pub(super) fn read_input(param: LPARAM) -> Result<Observation> {
    let mut raw = RAWINPUT::default();
    let mut bytes = size::<RAWINPUT>();
    // SAFETY: RAWINPUT is aligned and writable for its stated size; the message owns this raw-input handle.
    let read = unsafe {
        GetRawInputData(
            HRAWINPUT(std::ptr::with_exposed_provenance_mut(
                param.0.cast_unsigned(),
            )),
            RID_INPUT,
            Some((&raw mut raw).cast()),
            &raw mut bytes,
            size::<RAWINPUTHEADER>(),
        )
    };
    ensure!(
        read != u32::MAX && read >= size::<RAWINPUTHEADER>() && bytes <= size::<RAWINPUT>(),
        "raw-input guard could not read an event"
    );
    let required = match raw.header.dwType {
        value if value == RIM_TYPEKEYBOARD.0 => size_of::<windows::Win32::UI::Input::RAWKEYBOARD>(),
        value if value == RIM_TYPEMOUSE.0 => size_of::<windows::Win32::UI::Input::RAWMOUSE>(),
        _ => 0,
    };
    ensure!(
        usize::try_from(read)? >= size_of::<RAWINPUTHEADER>() + required,
        "raw-input guard read a truncated event"
    );
    classify(&raw)
}

#[cfg(test)]
pub(super) fn physical_event(raw: &RAWINPUT) -> Result<Option<PhysicalInput>> {
    let observation = classify(raw)?;
    Ok((!observation.exempt).then_some(observation.input))
}

fn classify(raw: &RAWINPUT) -> Result<Observation> {
    let (class, marker, focus_motion) = match raw.header.dwType {
        value if value == RIM_TYPEKEYBOARD.0 => {
            // SAFETY: the header identifies the keyboard union member; no key identity is retained.
            (
                InputClass::Keyboard,
                Some(unsafe { raw.data.keyboard }.ExtraInformation),
                false,
            )
        }
        value if value == RIM_TYPEMOUSE.0 => {
            // SAFETY: the header identifies the mouse union member.
            let mouse = unsafe { raw.data.mouse };
            let marker = mouse.ulExtraInformation;
            // SAFETY: both union views describe the same initialized button flags/data bytes.
            let buttons = unsafe { mouse.Anonymous.ulButtons };
            let focus_motion = usize::try_from(marker)? == FOCUS_INPUT_MARKER
                && mouse.usFlags == MOUSE_MOVE_RELATIVE
                && mouse.lLastX == 0
                && mouse.lLastY == 0
                && buttons == 0
                && mouse.ulRawButtons == 0;
            let class = if buttons & (RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL) != 0 {
                InputClass::Wheel
            } else if buttons != 0 || mouse.ulRawButtons != 0 {
                InputClass::Button
            } else if mouse.lLastX != 0 || mouse.lLastY != 0 {
                InputClass::MouseMove {
                    dx: mouse.lLastX,
                    dy: mouse.lLastY,
                }
            } else {
                InputClass::Other
            };
            (class, Some(marker), focus_motion)
        }
        _ => (InputClass::Other, None, false),
    };
    Ok(Observation {
        input: PhysicalInput { class, marker },
        exempt: focus_motion || marker.map(usize::try_from).transpose()? == Some(MARKER),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::{RAWKEYBOARD, RAWMOUSE, RAWMOUSE_0, RIM_TYPEHID};

    fn mouse(mouse: RAWMOUSE) -> PhysicalInput {
        let mut raw = RAWINPUT::default();
        raw.header.dwType = RIM_TYPEMOUSE.0;
        raw.data.mouse = mouse;
        physical_event(&raw).unwrap().unwrap()
    }

    #[test]
    fn classification_keeps_signed_motion_and_marker_but_no_key_identity() {
        assert_eq!(
            mouse(RAWMOUSE {
                lLastX: -71,
                lLastY: 29,
                ulExtraInformation: 123,
                ..Default::default()
            }),
            PhysicalInput {
                class: InputClass::MouseMove { dx: -71, dy: 29 },
                marker: Some(123)
            }
        );
        for (buttons, class) in [
            (1, InputClass::Button),
            (0x400, InputClass::Wheel),
            (0x800, InputClass::Wheel),
        ] {
            assert_eq!(
                mouse(RAWMOUSE {
                    Anonymous: RAWMOUSE_0 { ulButtons: buttons },
                    ulExtraInformation: 9,
                    ..Default::default()
                }),
                PhysicalInput {
                    class,
                    marker: Some(9)
                }
            );
        }
        assert_eq!(
            mouse(RAWMOUSE::default()),
            PhysicalInput {
                class: InputClass::Other,
                marker: Some(0)
            }
        );
        let mut raw = RAWINPUT::default();
        raw.header.dwType = RIM_TYPEKEYBOARD.0;
        for code in [0, 12, u16::MAX] {
            raw.data.keyboard = RAWKEYBOARD {
                MakeCode: code,
                VKey: code,
                ExtraInformation: 43,
                ..Default::default()
            };
            assert_eq!(
                physical_event(&raw).unwrap(),
                Some(PhysicalInput {
                    class: InputClass::Keyboard,
                    marker: Some(43)
                })
            );
        }
        raw.header.dwType = RIM_TYPEHID.0;
        assert_eq!(
            physical_event(&raw).unwrap(),
            Some(PhysicalInput {
                class: InputClass::Other,
                marker: None
            })
        );
    }

    #[test]
    fn session_tagged_keyboard_and_mouse_never_stop_the_guard() {
        let mut raw = RAWINPUT::default();
        raw.header.dwType = RIM_TYPEKEYBOARD.0;
        raw.data.keyboard = RAWKEYBOARD {
            ExtraInformation: u32::try_from(MARKER).unwrap(),
            ..Default::default()
        };
        assert_eq!(physical_event(&raw).unwrap(), None);
        assert_eq!(
            classify(&raw).unwrap(),
            Observation {
                input: PhysicalInput {
                    class: InputClass::Keyboard,
                    marker: Some(u32::try_from(MARKER).unwrap())
                },
                exempt: true,
            }
        );
        raw.header.dwType = RIM_TYPEMOUSE.0;
        raw.data.mouse = RAWMOUSE {
            lLastX: -5,
            Anonymous: RAWMOUSE_0 { ulButtons: 1 },
            ulExtraInformation: u32::try_from(MARKER).unwrap(),
            ..Default::default()
        };
        assert_eq!(physical_event(&raw).unwrap(), None);
        assert_eq!(
            classify(&raw).unwrap(),
            Observation {
                input: PhysicalInput {
                    class: InputClass::Button,
                    marker: Some(u32::try_from(MARKER).unwrap())
                },
                exempt: true,
            }
        );
        raw.data.mouse = RAWMOUSE {
            ulExtraInformation: u32::try_from(FOCUS_INPUT_MARKER).unwrap(),
            ..Default::default()
        };
        assert_eq!(
            classify(&raw).unwrap(),
            Observation {
                input: PhysicalInput {
                    class: InputClass::Other,
                    marker: Some(u32::try_from(FOCUS_INPUT_MARKER).unwrap())
                },
                exempt: true,
            }
        );
    }
}

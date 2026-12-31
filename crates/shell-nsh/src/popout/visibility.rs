use nsh_core::JsonValue;

pub(in crate::platform) const SAMPLE: &str = "popoutVisibility";
/// The Mac marker's report of whether the system says any of its window shows.
pub(in crate::platform) const SHOWING: &str = "popoutShowing";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::platform) enum Sight {
    Hidden,
    Minimized,
    Visible,
    Focused,
}

impl Sight {
    #[cfg(any(test, target_os = "windows", target_os = "macos"))]
    pub(in crate::platform) fn reply(self, serial: u64) -> JsonValue {
        let sight = match self {
            Self::Hidden => "hidden",
            Self::Minimized => "minimized",
            Self::Visible => "visible",
            Self::Focused => "focused",
        };
        JsonValue::Array(vec![serial.into(), sight.into()])
    }

    pub(super) fn read(data: &JsonValue) -> Option<(u64, Self)> {
        let [serial, sight] = data.as_array()?.as_slice() else {
            return None;
        };
        let sight = match sight.as_str()? {
            "hidden" => Self::Hidden,
            "minimized" => Self::Minimized,
            "visible" => Self::Visible,
            "focused" => Self::Focused,
            _ => return None,
        };
        Some((serial.as_u64()?, sight))
    }
}

//! A Windows monitor's name in a release. A monitor's rectangle and its number both pass to
//! whichever monitor takes its place, so its name is made of what Windows calls the monitor. Plain
//! data, no operating-system calls: the shell and the screen worker each read Windows themselves
//! and pass the same two strings here.

use super::DisplayId;

/// The name of the monitor on the display device `device` (`\\.\DISPLAY1`) at the device interface
/// `path`, which says its model and connector; each ends at its first NUL. A monitor Windows gives
/// no path has an empty one and goes by its device alone. None with no device.
#[must_use]
pub fn name(device: &[u16], path: &[u16]) -> Option<DisplayId> {
    let (device, path) = (half(device), half(path));
    if device == 0 {
        return None;
    }
    DisplayId::new(u64::from(device) << 32 | u64::from(path))
}

/// Whether both names can be one monitor's. Their paths decide when both have one, and their
/// devices otherwise, so a path that couldn't be read once doesn't make two of one monitor.
#[must_use]
pub fn same(one: DisplayId, other: DisplayId) -> bool {
    const PATH: u64 = 0xffff_ffff;
    let [one, other] = [one, other].map(|name| name.0.get());
    if one & PATH != 0 && other & PATH != 0 {
        one & PATH == other & PATH
    } else {
        one >> 32 == other >> 32
    }
}

/// `text` up to its first NUL in 32 bits (FNV-1a), never zero unless it's empty.
fn half(text: &[u16]) -> u32 {
    let mut text = text.iter().take_while(|&&unit| unit != 0).peekable();
    if text.peek().is_none() {
        return 0;
    }
    text.flat_map(|unit| unit.to_le_bytes())
        .fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        })
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = r"\\.\DISPLAY1";
    const SECOND: &str = r"\\.\DISPLAY2";
    const DESK: &str = r"\\?\DISPLAY#AAA0001#5&1a2b3c4d&0&UID4352#{e6f07b5f}";
    const WALL: &str = r"\\?\DISPLAY#AAA0001#5&1a2b3c4d&0&UID4353#{e6f07b5f}";

    /// The name read from buffers as long as Windows fills, with what an earlier call left past
    /// the end.
    fn read(device: &str, path: &str) -> DisplayId {
        let filled = |text: &str, len| {
            let mut units: Vec<u16> = text.encode_utf16().chain([0]).collect();
            units.resize(len, 0x7a);
            units
        };
        name(&filled(device, 32), &filled(path, 128)).expect("a device")
    }

    /// Mutations: hash past the NUL; compare the devices though both paths were read; compare only
    /// the paths.
    #[test]
    fn two_names_are_one_monitors_by_path_and_by_device_when_a_path_is_missing() {
        let bare: Vec<u16> = FIRST.encode_utf16().collect();
        for (one, other, one_monitor) in [
            ((FIRST, DESK), (FIRST, DESK), true),
            // Another monitor took its place, down to the display device.
            ((FIRST, DESK), (FIRST, WALL), false),
            // Windows numbered its devices again, and the monitor is the same.
            ((FIRST, DESK), (SECOND, DESK), true),
            ((FIRST, DESK), (FIRST, ""), true),
            ((FIRST, ""), (FIRST, DESK), true),
            ((FIRST, ""), (FIRST, ""), true),
            ((FIRST, ""), (SECOND, ""), false),
            ((FIRST, ""), (SECOND, DESK), false),
        ] {
            assert_eq!(
                same(read(one.0, one.1), read(other.0, other.1)),
                one_monitor,
                "{one:?} {other:?}"
            );
        }
        assert!(name(&bare, &[]).is_some_and(|name| same(name, read(FIRST, ""))));
        assert_eq!(name(&[], &[]), None);
        assert_eq!(name(&[0, 0x41], &bare), None);
    }
}

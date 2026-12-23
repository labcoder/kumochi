//! What the perch reads about another app's top-level window, as plain data, and the reads
//! themselves: the window under a point, one window again, a watch on it, and the order that
//! puts a window of ours directly above it. The system's side is in `host.rs` and `above.rs`
//! under `platform/windows/` and `platform/macos/`; the caption rules that use the facts live in
//! `presence/perch/`. Every call is the UI thread's, except [`app_name`], which is never made there.

use std::fmt;

use kumochi_protocol::message::AppName;

/// A rectangle in physical screen pixels, half-open: `[left, right) × [top, bottom)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhysicalRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PhysicalRect {
    /// Nonempty and ordered.
    pub(crate) fn usable(self) -> bool {
        self.left < self.right && self.top < self.bottom
    }

    pub(crate) fn contains(self, inner: Self) -> bool {
        inner.left >= self.left
            && inner.top >= self.top
            && inner.right <= self.right
            && inner.bottom <= self.bottom
    }

    /// The overlap, which may be unusable when there's none.
    pub(crate) fn intersect(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    pub(crate) fn offset(self, [x, y]: [i32; 2]) -> Self {
        Self {
            left: self.left + x,
            top: self.top + y,
            right: self.right + x,
            bottom: self.bottom + y,
        }
    }
}

/// Which window a target is: the handle, process and thread. A handle can be reused on the same
/// thread, so only a watch proves the window is still the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostId {
    pub window: usize,
    pub process: u32,
    pub thread: u32,
}

/// One watch's generation, minted by Presence and never reused in the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WatchGen(pub(crate) u64);

/// What a watched host did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostChange {
    /// It moved, resized or came forward, or what a fresh [`read`] of it says may have changed
    /// another way. A window of ours placed above it may be under it now: [`place_above`] again.
    Moved,
    /// It was destroyed, hidden, minimized or cloaked.
    Gone,
}

/// The raw caption reads for one window, in physical pixels unless noted. The rules that turn
/// them into a caption are in `presence/perch/caption.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    /// The calling thread really is per-monitor aware v2, so every rectangle is physical.
    pub per_monitor_v2: bool,
    /// `(style & WS_CAPTION) == WS_CAPTION`.
    pub captioned: bool,
    /// The raw window rectangle.
    pub bounds: PhysicalRect,
    /// The visible frame.
    pub frame: PhysicalRect,
    /// The work area of the frame's monitor.
    pub work_area: PhysicalRect,
    /// The DPI the host lays itself out at.
    pub layout_dpi: u32,
    /// The effective DPI of the frame's monitor.
    pub monitor_dpi: u32,
    /// The visible title bar, as reported, in screen coordinates.
    pub title_bar: Option<PhysicalRect>,
    /// The caption buttons as reported, relative to `bounds`' top-left, in unpinned units.
    pub buttons: Option<PhysicalRect>,
    /// The standard top inset for the host's style, in host units; a resizable window's when
    /// it has no caption.
    pub top_inset: i32,
    /// One standard caption button's width, in host units.
    pub button_width: i32,
}

/// The window under the pointer, as read. Its `Debug` never prints the title.
///
/// On Windows every rectangle is in physical screen pixels. On the Mac they are in the Mac
/// dock's units, desktop points times the primary display's scale on every display, and both
/// DPIs are 96 times that scale: the units [`host_at`] takes its point in. On a display of
/// another scale those aren't its pixels, so Mac facts are never compared with
/// `Desktop::physical`, the pointer read from it, or the screen worker's pixels.
#[derive(Clone, Copy)]
pub struct HostFacts {
    pub id: HostId,
    pub caption: Facts,
    pub label: Label,
}

impl fmt::Debug for HostFacts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostFacts")
            .field("id", &self.id)
            .field("caption", &self.caption)
            .field("label", &self.label)
            .finish()
    }
}

/// What a fresh read of a watched window found.
#[derive(Clone, Copy, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "one is read per change and passed on as the facts themselves are, by value"
)]
pub enum Reading {
    /// He can show on it, if the facts have room.
    Seen(HostFacts),
    /// Nothing of him should show for now, but the window is still that window: it isn't on
    /// screen here, or is sliding off with its Space. A [`HostChange::Moved`] follows under its
    /// watch when that ends.
    Covered,
}

/// A host's watch couldn't be installed, or as many as the system's side keeps are alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("can't watch the host window")]
pub struct WatchError;

/// Our window couldn't be put directly above the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("can't place the window above the host window")]
pub struct AboveError;

#[cfg(target_os = "macos")]
use super::macos::{above, host as native, host::app_name as native_name};
#[cfg(windows)]
use super::windows::{above, app_name::app_name as native_name, host as native};
#[cfg(any(windows, target_os = "macos"))]
pub use native::HostWatch;

/// No system here has other apps' windows to watch.
#[cfg(not(any(windows, target_os = "macos")))]
#[derive(Debug)]
pub struct HostWatch(std::convert::Infallible);

/// The topmost window of another app under `point`, which is in the units [`HostFacts`] are
/// given in: physical screen pixels on Windows, the Mac dock's units on the Mac. None over the
/// desktop, the system's own bars, or a window whose facts can't be read.
#[must_use]
pub fn host_at(point: [i32; 2]) -> Option<HostFacts> {
    #[cfg(any(windows, target_os = "macos"))]
    return native::host_at(point);
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _: [i32; 2] = point;
        None
    }
}

/// Window `id`, read again: none once it's gone or no longer provably that window.
#[must_use]
pub fn read(id: HostId) -> Option<Reading> {
    #[cfg(any(windows, target_os = "macos"))]
    return native::read(id);
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _: HostId = id;
        None
    }
}

/// The name of the app window `id` belongs to, as its system shows it, for a task to be linked to.
/// Never the window's title: none when the window is gone, or its app has no name or one
/// [`AppName`] refuses. It can wait on a file, so it's never the UI thread's to call.
#[must_use]
pub fn app_name(id: HostId) -> Option<AppName> {
    #[cfg(any(windows, target_os = "macos"))]
    return AppName::new(&native_name(id)?).ok();
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _: HostId = id;
        None
    }
}

/// Tells `heard` what host `id` does, tagged `w`, on the UI thread, until the watch drops. A
/// listener may drop its own watch. Nothing runs while no watch is alive.
///
/// # Errors
/// [`WatchError`] when the watch can't be installed; nothing is left watching.
pub fn watch_host(
    id: HostId,
    w: WatchGen,
    heard: impl Fn(WatchGen, HostChange) + 'static,
) -> Result<HostWatch, WatchError> {
    #[cfg(any(windows, target_os = "macos"))]
    return native::watch_host(id, w, heard);
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _: (HostId, WatchGen) = (id, w);
        drop(heard);
        Err(WatchError)
    }
}

/// Puts our own windows `own`, front to back (handles on Windows, window numbers on the Mac),
/// directly above host `id` in the stacking order and each other, so whatever covers the host
/// covers them too. It never activates or focuses a window, and does nothing when ours are
/// already there; on the Mac that is while they are in front of the host in this order, whatever
/// the system keeps between them. Ours must be ordinary windows, not floating above the others.
/// The system doesn't keep them there when the host comes forward: the watch tells a
/// [`HostChange::Moved`] then, and this is called again.
///
/// # Errors
/// [`AboveError`] when one of ours or the host isn't found, or `own` is empty, and then all stay
/// where they were; and when the order can't be confirmed after ordering, when any may have moved.
pub fn place_above(own: &[usize], id: HostId) -> Result<(), AboveError> {
    #[cfg(any(windows, target_os = "macos"))]
    return above::place_above(own, id);
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _: (&[usize], HostId) = (own, id);
        Err(AboveError)
    }
}

/// Whether our windows `own` stand above host `id` as [`place_above`] puts them, read afresh. Only
/// the Mac needs asking: there `place_above` doesn't confirm an order it made, which `AppKit` holds
/// back until its transaction is committed, so commit that first.
#[cfg(target_os = "macos")]
pub fn stands_above(own: &[usize], id: HostId) -> bool {
    above::stands_above(own, id)
}

/// UTF-16 units a label keeps.
pub const LABEL_UNITS: usize = 64;

/// Another app's window title, screen text. It's kept inline, so reading one allocates
/// nothing, and its `Debug` prints only its length. It goes to the drop label and nowhere else.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Label {
    units: [u16; LABEL_UNITS],
    len: u8,
}

impl Label {
    /// The first [`LABEL_UNITS`] units of `title`, without a trailing half of a surrogate pair.
    pub fn new(title: &[u16]) -> Self {
        let mut len = title.len().min(LABEL_UNITS);
        if len > 0 && (0xD800..0xDC00).contains(&title[len - 1]) {
            len -= 1;
        }
        let mut units = [0; LABEL_UNITS];
        units[..len].copy_from_slice(&title[..len]);
        Self {
            units,
            len: u8::try_from(len).unwrap_or(0),
        }
    }

    pub fn units(&self) -> &[u16] {
        &self.units[..usize::from(self.len)]
    }
}

impl fmt::Debug for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Label({} units)", self.len)
    }
}

#[cfg(any(test, feature = "test-support"))]
#[expect(
    clippy::missing_assert_message,
    clippy::missing_panics_doc,
    reason = "the fixture's asserts are test assertions, built outside cfg(test) for the shell's tests"
)]
pub mod fixture;

#[cfg(test)]
mod tests {
    use super::fixture::{assert_no_sentinel, sentinel};
    use super::{
        AboveError, Facts, HostFacts, HostId, LABEL_UNITS, Label, PhysicalRect, Reading, WatchError,
    };

    #[test]
    fn a_label_keeps_at_most_its_units_and_never_half_a_pair() {
        let long: Vec<u16> = "a".repeat(70).encode_utf16().collect();
        assert_eq!(Label::new(&long).units(), &long[..LABEL_UNITS]);
        let mut cut: Vec<u16> = "a".repeat(63).encode_utf16().collect();
        cut.extend("😀".encode_utf16());
        assert_eq!(
            Label::new(&cut).units(),
            &cut[..63],
            "the high half is dropped"
        );
        let mut whole: Vec<u16> = "a".repeat(62).encode_utf16().collect();
        whole.extend("😀".encode_utf16());
        assert_eq!(
            Label::new(&whole).units(),
            &whole[..],
            "a whole pair at the end stays"
        );
        assert_eq!(Label::new(&[]).units().len(), 0);
    }

    #[test]
    fn no_title_reaches_debug() {
        let facts = HostFacts {
            id: HostId {
                window: 1,
                process: 2,
                thread: 3,
            },
            caption: Facts {
                per_monitor_v2: true,
                captioned: true,
                bounds: PhysicalRect::default(),
                frame: PhysicalRect::default(),
                work_area: PhysicalRect::default(),
                layout_dpi: 96,
                monitor_dpi: 96,
                title_bar: None,
                buttons: None,
                top_inset: 31,
                button_width: 36,
            },
            label: sentinel(),
        };
        let text = format!("{facts:?} {:?}", facts.label);
        assert_no_sentinel(&text);
        let other = HostFacts {
            label: Label::new(&[u16::from(b'X'); super::fixture::SENTINEL.len()]),
            ..facts
        };
        assert_eq!(text, format!("{other:?} {:?}", other.label));
        assert_no_sentinel(&format!("{:?}", Reading::Seen(facts)));
        assert_eq!(WatchError.to_string(), "can't watch the host window");
        assert_eq!(
            AboveError.to_string(),
            "can't place the window above the host window"
        );
    }
}

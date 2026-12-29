//! The gesture dispatch contract; only the platform's key reader can attach a keyboard layout.

use std::time::Instant;

use crate::input::{Event, TalkHeld};

/// Which check refused to re-arm a blocked shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The event came with no exact key-state read.
    Unread,
    /// A key other than the chord's was down, or a chord key wasn't.
    #[cfg(any(windows, target_os = "macos"))]
    Chord,
    /// The foreground changed during the read.
    #[cfg(windows)]
    Foreground,
    /// The event's layout is no longer the foreground's.
    Layout,
}

impl Refusal {
    /// A gate run's diagnostic line for this refusal; it names no key.
    pub fn line(self) -> &'static str {
        match self {
            Self::Unread => "rearm refused check=unread",
            #[cfg(any(windows, target_os = "macos"))]
            Self::Chord => "rearm refused check=chord",
            #[cfg(windows)]
            Self::Foreground => "rearm refused check=foreground",
            Self::Layout => "rearm refused check=layout",
        }
    }
}

#[cfg(not(windows))]
#[cfg(any(test, feature = "test-support"))]
pub use super::unsupported::detached_layout;

/// The keyboard layout an event was read in: a token only the platform's key reader makes, and
/// only its layout check compares.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct KeyLayout(pub(super) usize);

/// The gesture's time and the native callback that carried it.
#[derive(Clone, Copy)]
pub struct EventTime {
    /// When the event occurred, for tap and hold timing.
    pub instant: Instant,
    /// When the native callback began, on the same clock as cursor reads.
    pub heard_at: Instant,
    /// The talk chord's keys still held, as the release of one of them saw them.
    pub held: TalkHeld,
    /// The default chord's sided keys at a native deadline. None on other events, when
    /// secure input hides the keys, or when the caller supplies no sample.
    pub default_down: Option<[bool; 2]>,
    /// Whether the event repeats a modifier that was already down.
    pub repeated_modifier: bool,
    /// Whether the edge gives back the talk keys' Esc hotkey, so ending waits for it.
    pub defer_terminal: bool,
    /// When a left modifier's press was queued, in keyboard ticks, when known. The unit differs by
    /// platform, so ticks are only ordered against each other, never added to.
    pub queued_press: Option<u64>,
    /// Which surface owns a plain Esc.
    pub speech_escape_owner: crate::escape::SpeechEscapeOwner,
    /// A focused drawing picker that took this plain Esc before any other owner.
    pub dismiss_escape: Option<u64>,
    /// The exact key-state read a re-arm runs, when the event came with one.
    pub(crate) read_chord: Option<fn(Instant) -> Result<Instant, Refusal>>,
    /// The keyboard layout the event was read in, when the platform reads one.
    pub(crate) layout: Option<KeyLayout>,
}

// The layout's low word is the language and the press tick is input timing, so neither is shown.
impl std::fmt::Debug for EventTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventTime").finish_non_exhaustive()
    }
}

impl EventTime {
    /// An event whose callback began at `instant`, with nothing else known yet.
    pub fn new(instant: Instant) -> Self {
        Self {
            instant,
            heard_at: instant,
            held: TalkHeld::default(),
            default_down: None,
            repeated_modifier: false,
            defer_terminal: false,
            queued_press: None,
            speech_escape_owner: crate::escape::SpeechEscapeOwner::Outside,
            dismiss_escape: None,
            read_chord: None,
            layout: None,
        }
    }

    /// Date the gesture from its queued event, never later than the callback.
    #[must_use]
    pub fn with_occurrence(mut self, occurred: Instant) -> Self {
        self.instant = occurred.min(self.heard_at);
        self
    }

    /// Whether the layout the event was read in is still current, as the platform judges it.
    pub fn layout_current(self) -> bool {
        super::layout_current(self.layout)
    }

    /// The time an exact key-state read re-arms at.
    ///
    /// # Errors
    /// The check that refused: no read came with the event, the read refused, or the layout moved.
    pub fn recovery_time(self) -> Result<Instant, Refusal> {
        let now = self.read_chord.ok_or(Refusal::Unread)?(self.instant)?;
        if self.layout_current() {
            Ok(now)
        } else {
            Err(Refusal::Layout)
        }
    }

    /// The event with `read` as its exact key-state read.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_keyboard_read(mut self, read: fn(Instant) -> Result<Instant, Refusal>) -> Self {
        self.read_chord = Some(read);
        self
    }

    /// The event with a press queued at `at` keyboard ticks.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_queued_press(mut self, at: u64) -> Self {
        self.queued_press = Some(at);
        self
    }
}

/// Reduces one gesture event at its callback time and returns the next deadline to arm.
pub type Deliver = Box<dyn Fn(Event, EventTime) -> Option<Instant>>;

#[cfg(all(test, windows))]
mod tests {
    use std::time::Instant;

    use super::{EventTime, KeyLayout, Refusal};

    #[test]
    fn an_event_read_in_no_layout_is_current() {
        assert!(EventTime::new(Instant::now()).layout_current());
    }

    #[test]
    fn a_refused_rearm_names_the_check_that_refused() {
        let at = EventTime::new(Instant::now());
        assert_eq!(at.recovery_time(), Err(Refusal::Unread));
        assert_eq!(
            at.with_keyboard_read(|_| Err(Refusal::Chord))
                .recovery_time(),
            Err(Refusal::Chord)
        );
        let mut read = at.with_keyboard_read(Ok);
        assert_eq!(read.recovery_time(), Ok(at.instant));
        read.layout = Some(KeyLayout(usize::MAX));
        assert_eq!(read.recovery_time(), Err(Refusal::Layout));
    }
}

#[cfg(all(test, not(windows)))]
mod layout_tests {
    use std::time::Instant;

    use super::{EventTime, detached_layout};

    #[test]
    fn an_event_read_in_no_layout_is_current_only_on_the_mac_or_under_a_fixture() {
        const MAC: bool = cfg!(target_os = "macos");
        let at = EventTime::new(Instant::now());
        assert_eq!(at.layout_current(), MAC);
        detached_layout(|| true);
        assert!(at.layout_current());
        detached_layout(|| false);
        assert_eq!(at.layout_current(), MAC);
    }
}

#[cfg(test)]
mod debug_tests {
    use std::time::Instant;

    use super::{EventTime, KeyLayout};

    #[test]
    fn debug_shows_no_layout_or_press_tick() {
        const PRESS: u64 = 0x5EC4_E7D0_0D1E_A51D;
        let at = EventTime {
            layout: Some(KeyLayout(0x5EC4_E7D1)),
            ..EventTime::new(Instant::now()).with_queued_press(PRESS)
        };
        let shown = format!("{at:?}");
        assert_eq!(shown, "EventTime { .. }", "only the type name");
        for marker in [
            PRESS.to_string(),
            format!("{PRESS:x}"),
            "5ec4e7d1".to_owned(),
        ] {
            assert!(!shown.contains(&marker), "marker shown as text");
        }
        for marker in [PRESS.to_le_bytes(), PRESS.to_be_bytes()] {
            assert!(
                !shown.as_bytes().windows(8).any(|bytes| bytes == marker),
                "marker shown as bytes"
            );
        }
    }
}

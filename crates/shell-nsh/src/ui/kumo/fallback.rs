//! Static Skylight art for mounts without the shader. It uses the presenter's mood, not its clock.

use std::sync::OnceLock;

use kumochi_protocol::message::ReplyMood;
use kumochi_shell_core::presence::geometry::peek::KUMO_UNITS;
use kumochi_shell_core::presence::kumo::Mood;
use nsh_core::PointerEvents;
use nsh_core::element::{
    Accessible, Memo, Painter, ParentElement, Signal, Styled, View, canvas, computed, dark,
    view as container,
};

use super::{NOBODY, Place, Words};

mod art;
use art::Art;

/// A still body and an optional override for its eyes, independent of GPU pose words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pose {
    mood: Mood,
    eyes: Eyes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Eyes {
    Base,
    Averted,
    Happy,
    Sad,
    Excited,
    QuietExcited,
}

impl Pose {
    /// Private-field focus takes precedence over a reply without changing the body.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the attention's private-field flag"
    )]
    pub(super) const fn new(mood: Mood, reply: ReplyMood, averted: bool) -> Self {
        let eyes = if averted {
            Eyes::Averted
        } else {
            match reply {
                ReplyMood::Neutral => Eyes::Base,
                ReplyMood::Happy => Eyes::Happy,
                ReplyMood::Sad => Eyes::Sad,
                ReplyMood::Excited if matches!(mood, Mood::Quiet) => Eyes::QuietExcited,
                ReplyMood::Excited => Eyes::Excited,
            }
        };
        Self { mood, eyes }
    }

    const fn body(self) -> &'static str {
        match self.mood {
            Mood::Ready => "ready",
            Mood::Listening => "listening",
            Mood::Thinking => "thinking",
            Mood::Speaking => "speaking",
            Mood::Working => "working",
            Mood::Done => "done",
            Mood::NeedsYou => "needs-you",
            Mood::Failed => "failed",
            Mood::Offline => "offline",
            Mood::Quiet => "quiet",
        }
    }

    const fn eyes(self) -> Option<&'static str> {
        Some(match self.eyes {
            Eyes::Base => return None,
            Eyes::Averted => "averted",
            Eyes::Happy => "happy",
            Eyes::Sad => "sad",
            Eyes::Excited => "excited",
            Eyes::QuietExcited => "quiet-excited",
        })
    }
}

static ART: OnceLock<Option<Art>> = OnceLock::new();

/// Load the paths on the first fallback mount. Invalid base art leaves the caller's plain view.
pub(super) fn view(place: Memo<Option<Place>>, words: Signal<Words>) -> Option<View> {
    let art = ART.get_or_init(Art::bundled).as_ref()?;
    let pose = computed(move || words.with(|words| words.fallback));
    let placed = computed(move || place.get().and_then(floor));
    Some(
        container()
            .size_full()
            .pointer_events(PointerEvents::None)
            .accessibility_elements_hidden(true)
            .child(
                canvas(move || match (placed.get(), pose.get()) {
                    (Some(floor), Some(pose)) => art.draw(floor, pose, dark()),
                    _ => Painter::new(),
                })
                .size_full(),
            ),
    )
}

fn floor(place: Place) -> Option<[f32; 3]> {
    let [x, y, unit, _] = place.k;
    (place.drawn() && x > NOBODY && unit > 0.0).then_some([x, y, unit * KUMO_UNITS])
}

#[cfg(test)]
mod tests {
    use super::{NOBODY, Place, floor};

    #[test]
    fn the_fallback_uses_the_local_floor_and_hides_a_vacated_perch() {
        let place = Place {
            frame: [100.0, 200.0, 80.0, 80.0],
            k: [27.0, 46.0, 22.0, 0.0],
            ..Place::default()
        };
        let [x, y, width] = floor(place).expect("the mount has room for its body");
        assert!((x - 27.0).abs() < f32::EPSILON, "local floor x");
        assert!((y - 46.0).abs() < f32::EPSILON, "local floor y");
        assert!((width - 40.04).abs() < 0.001, "width in layout points");
        assert_eq!(
            floor(Place {
                k: [NOBODY, 46.0, 22.0, 0.0],
                ..place
            }),
            None,
            "a trail-only dock must not leave another body behind"
        );
        assert_eq!(floor(Place::default()), None, "no room to draw");
    }
}

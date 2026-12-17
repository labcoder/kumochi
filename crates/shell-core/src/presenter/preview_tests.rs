use std::time::Instant;

use kumochi_protocol::message::{DataToShell, MAX_VISIBLE_SCENES, SceneId, ThreadId};
use kumochi_scene::{SceneEvent, deferred::Deferred, record::Surface};

use super::super::fixture::{self, LIVE, Shaper};
use super::super::snapshot::Source;
use super::*;
use crate::threads::DrawingKey;

const STORED: SceneId = SceneId(7);
const REQUEST: u32 = 11;

fn stored() -> StoredDrawing {
    StoredDrawing {
        key: DrawingKey {
            thread: ThreadId(3),
            scene: STORED,
        },
        request: REQUEST,
        source: Deferred::new(
            Source {
                scene: STORED,
                header: fixture::header(),
                revision: 1,
                committed: 1,
                log: vec![SceneEvent::Step {
                    revision: 1,
                    step: Arc::new(fixture::rect("stored")),
                }],
            },
            0,
        ),
    }
}

/// A live presenter showing the stored drawing's still.
fn shown() -> (Presenter, Instant) {
    let (mut presenter, now) = fixture::live();
    let job = fixture::recovery(presenter.show_preview(stored()).expect("idle"));
    let effects = presenter
        .completed(job.run(&mut Shaper), now)
        .expect("the replay answers");
    assert!(effects.is_empty(), "nothing reaches the brain");
    assert!(presenter.preview_shown());
    (presenter, now)
}

fn visible(presenter: &mut Presenter, now: Instant) -> bool {
    let (sample, effects) = presenter.sample_at(now).expect("a sample");
    assert!(effects.is_empty());
    sample.visible
}

/// An idle host replays the stored drawing off the UI thread and paints its still, which is never
/// live membership. Mutations: leave it out of the sample; count it on screen.
#[test]
fn an_idle_host_shows_the_stored_drawing_outside_live_membership() {
    let (mut presenter, now) = shown();
    assert_eq!(presenter.preview(), Some(REQUEST));
    assert!(visible(&mut presenter, now));
    presenter.frames.borrow_mut().shown = true;
    assert_eq!(presenter.on_screen(), [None; MAX_VISIBLE_SCENES]);
    assert!(!presenter.holds_scenes());
}

/// Live work owns the host: a stored drawing is refused while a scene is up, and a live scene's
/// first frame ends one shown. Mutations: skip the idle check; keep the preview on a live frame.
#[test]
fn live_work_refuses_or_ends_a_stored_drawing() {
    let (mut presenter, now) = fixture::live();
    fixture::begin(&mut presenter, LIVE, now);
    assert_eq!(
        presenter.show_preview(stored()).err(),
        Some(PreviewRefused::Busy)
    );
    assert_eq!(presenter.preview(), None);

    let (mut presenter, now) = shown();
    let frame = DataToShell::SceneBegin {
        scene: LIVE,
        header: fixture::header(),
    };
    fixture::data(&mut presenter, frame, now).expect("a live scene");
    assert_eq!(presenter.preview(), None);
    assert_eq!(fixture::scene_ids(&presenter), [LIVE]);
}

/// Clear and the connection's end take a shown drawing down, and a replay answered after its end
/// installs nothing. Mutations: drop either end; install a stale answer.
#[test]
fn clear_disconnect_and_a_late_answer_leave_nothing_shown() {
    let (mut presenter, now) = shown();
    presenter.clear(now).expect("clear");
    assert_eq!(presenter.preview(), None);
    assert!(!visible(&mut presenter, now));

    let (mut presenter, now) = shown();
    presenter.disconnected();
    assert_eq!(presenter.preview(), None);
    assert!(!visible(&mut presenter, now));

    let (mut presenter, now) = fixture::live();
    let job = fixture::recovery(presenter.show_preview(stored()).expect("idle"));
    presenter.end_preview();
    presenter
        .completed(job.run(&mut Shaper), now)
        .expect("a late answer");
    assert_eq!(presenter.preview(), None);
    assert!(!visible(&mut presenter, now));
}

/// Only a settled overlay of this layout is replayed. Mutations: skip either check.
#[test]
fn another_layout_or_surface_is_unshowable() {
    let (mut presenter, _) = fixture::live();
    let mut old = stored();
    old.source.header.layout_version = LAYOUT_VERSION + 1;
    assert_eq!(
        presenter.show_preview(old).err(),
        Some(PreviewRefused::Unshowable)
    );
    let mut screen = stored();
    screen.source.header.begin.surface = Surface::Screen;
    assert_eq!(
        presenter.show_preview(screen).err(),
        Some(PreviewRefused::Unshowable)
    );
    assert_eq!(presenter.preview(), None);
}

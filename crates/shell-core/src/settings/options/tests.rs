use kumochi_protocol::message::{DockPosition, ErrorKey, MaxFrameRate, UserError};

use super::Settings;
use crate::settings::{Update, tests::view};

#[test]
fn the_checked_dock_cell_follows_saved_pending_and_refused_choices() {
    for (position, index) in [
        (DockPosition::TopLeft, 0),
        (DockPosition::TopCenter, 1),
        (DockPosition::TopRight, 2),
        (DockPosition::MiddleLeft, 3),
        (DockPosition::Center, 4),
        (DockPosition::MiddleRight, 5),
        (DockPosition::BottomLeft, 6),
        (DockPosition::BottomCenter, 7),
        (DockPosition::BottomRight, 8),
    ] {
        let mut model = Settings::default();
        assert_eq!(model.dock_position_index(), None);
        let mut snapshot = view("Kumo", None);
        snapshot.dock_position = position;
        model.set_view(snapshot, Update::Unsolicited);
        assert_eq!(model.dock_position_index(), Some(index));
        model.send_dock_position(DockPosition::BottomLeft, |_| true);
        assert_eq!(model.dock_position_index(), Some(6));
        model.send_dock_position(DockPosition::Center, |_| true);
        assert_eq!(model.dock_position_index(), Some(4));
        let mut answer = view("Kumo", None);
        answer.dock_position = DockPosition::BottomLeft;
        model.set_view(answer.clone(), Update::Answer);
        assert_eq!(model.dock_position_index(), Some(4));
        model.error(UserError::from(ErrorKey::SettingsRefused));
        assert_eq!(model.dock_position_index(), Some(6));
        model.set_view(answer, Update::Answer);
        assert_eq!(model.dock_position_index(), Some(6));
    }
}

#[test]
fn along_positions_check_the_nearest_named_cell_without_changing_the_choice() {
    use kumochi_protocol::message::{DockEdge, Permille};

    let mut model = Settings::default();
    for (edge, permille, index) in [
        (DockEdge::Top, 250, 0),
        (DockEdge::Top, 251, 1),
        (DockEdge::Top, 750, 1),
        (DockEdge::Top, 751, 2),
        (DockEdge::Bottom, 250, 6),
        (DockEdge::Bottom, 750, 7),
        (DockEdge::Bottom, 1000, 8),
        (DockEdge::Left, 0, 3),
        (DockEdge::Left, 1000, 3),
        (DockEdge::Right, 0, 5),
        (DockEdge::Right, 1000, 5),
    ] {
        let position = DockPosition::Along {
            edge,
            permille: Permille::new(permille).expect("a test permille is within the span"),
        };
        let mut view = view("Kumo", None);
        view.dock_position = position;
        model.set_view(view, Update::Unsolicited);
        assert_eq!(model.dock_position_choice(), Some(position));
        assert_eq!(model.dock_position_index(), Some(index), "{position:?}");
    }
}

#[test]
fn a_quick_reversal_lands_on_an_unchecked_radio() {
    assert_eq!(
        Settings::frame_rate_options()
            .map(MaxFrameRate::fps)
            .collect::<Vec<_>>(),
        [None, Some(30), Some(60), Some(72), Some(120), Some(144)]
    );
    let mut model = Settings::default();
    assert_eq!(
        model.set_view(view("Kumo", None), Update::Unsolicited),
        None
    );
    assert_eq!(model.frame_rate_index(), 0);
    let rate = Settings::frame_rate_at(5).expect("a radio");
    assert_eq!(rate.fps(), Some(144));
    assert!(model.send_max_frame_rate(rate, |_| true));
    assert_eq!(
        model.frame_rate_index(),
        5,
        "144 shows checked before the answer"
    );
    let automatic = Settings::frame_rate_at(0).expect("a radio");
    assert_ne!(
        model.frame_rate_index(),
        0,
        "so Automatic is unchecked and takes the click"
    );
    assert!(model.send_max_frame_rate(automatic, |_| true));
    assert_eq!(model.frame_rate_index(), 0);
    assert_eq!(Settings::frame_rate_at(6), None);
}

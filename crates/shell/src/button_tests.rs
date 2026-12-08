use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Modifiers, Render, TestAppContext, VisualTestContext};
use gpui_kit::Context;

use super::*;

const MS: fn(u64) -> Duration = Duration::from_millis;

fn pose(state: State) -> Pose {
    Pose::of(&DAY, Kind::Primary, state, Pace::Full)
}

/// A motion settled at rest at `t0`.
fn at_rest(t0: Instant) -> Motion {
    let mut motion = Motion::default();
    assert_eq!(
        motion.step(State::Rest, pose(State::Rest), Pace::Full, t0),
        (pose(State::Rest), false)
    );
    motion
}

#[test]
fn the_curves_match_css() {
    assert_eq!(bezier(motion::EASE_OUT, 0.0), 0.0);
    assert_eq!(bezier(motion::EASE_OUT, 1.0), 1.0);
    assert!((bezier(motion::EASE_OUT, 0.25) - 0.775_38).abs() < 1e-3);
    assert!((bezier(motion::EASE_OUT, 0.5) - 0.965_98).abs() < 1e-3);
    let peak = (0..=1000_u16)
        .map(|i| bezier(motion::RELEASE_EASE, f32::from(i) / 1000.0))
        .fold(0.0, f32::max);
    assert!((peak - 1.043_14).abs() < 1e-3, "{peak}");
}

#[test]
fn a_button_at_rest_stays_still() {
    let t0 = Instant::now();
    let mut motion = at_rest(t0);
    for later in [MS(16), MS(1000)] {
        assert_eq!(
            motion.step(State::Rest, pose(State::Rest), Pace::Full, t0 + later),
            (pose(State::Rest), false)
        );
    }
}

#[test]
fn hover_eases_in_over_its_time_and_then_stops() {
    let t0 = Instant::now();
    let mut motion = at_rest(t0);
    let (start, moving) = motion.step(State::Hover, pose(State::Hover), Pace::Full, t0);
    assert!(moving);
    assert_eq!(start, pose(State::Rest));
    let (mid, moving) = motion.step(State::Hover, pose(State::Hover), Pace::Full, t0 + MS(60));
    assert!(moving);
    // Halfway in time is most of the way there: 0xC9 to 0xB1 eased by 0.966 is 0xB2.
    assert_eq!(mid.face.fill, Rgba(0x3128_B2FF));
    assert_eq!(
        motion.step(State::Hover, pose(State::Hover), Pace::Full, t0 + MS(120)),
        (pose(State::Hover), false)
    );
}

#[test]
fn leaving_takes_longer_than_arriving() {
    assert_eq!(
        Timing::of(State::Rest, State::Hover, Pace::Full).ms,
        motion::HOVER_IN_MS
    );
    assert_eq!(
        Timing::of(State::Hover, State::Rest, Pace::Full).ms,
        motion::HOVER_OUT_MS
    );
    let t0 = Instant::now();
    let mut motion = at_rest(t0);
    motion.step(State::Hover, pose(State::Hover), Pace::Full, t0);
    motion.step(State::Rest, pose(State::Rest), Pace::Full, t0 + MS(120));
    assert!(
        motion
            .step(State::Rest, pose(State::Rest), Pace::Full, t0 + MS(300))
            .1
    );
    assert_eq!(
        motion.step(State::Rest, pose(State::Rest), Pace::Full, t0 + MS(320)),
        (pose(State::Rest), false)
    );
}

#[test]
fn an_interrupted_change_turns_back_from_what_is_on_screen() {
    let t0 = Instant::now();
    let mut motion = at_rest(t0);
    motion.step(State::Hover, pose(State::Hover), Pace::Full, t0);
    let (shown, _) = motion.step(State::Hover, pose(State::Hover), Pace::Full, t0 + MS(30));
    let (turned, moving) = motion.step(State::Rest, pose(State::Rest), Pace::Full, t0 + MS(30));
    assert!(moving);
    assert_eq!(turned, shown);
    assert_ne!(turned, pose(State::Hover));
    assert_ne!(turned, pose(State::Rest));
}

#[test]
fn a_press_sinks_and_the_release_springs_past_rest() {
    assert_eq!(pose(State::Pressed).scale, motion::PRESS_SCALE);
    let t0 = Instant::now();
    let mut motion = at_rest(t0);
    motion.step(State::Hover, pose(State::Hover), Pace::Full, t0);
    motion.step(
        State::Pressed,
        pose(State::Pressed),
        Pace::Full,
        t0 + MS(200),
    );
    let release = Timing::of(State::Pressed, State::Hover, Pace::Full);
    assert_eq!(
        release,
        Timing {
            ms: motion::RELEASE_MS,
            ease: motion::RELEASE_EASE
        }
    );
    motion.step(State::Hover, pose(State::Hover), Pace::Full, t0 + MS(400));
    let peak = (0..22)
        .map(|i| {
            motion
                .step(
                    State::Hover,
                    pose(State::Hover),
                    Pace::Full,
                    t0 + MS(400 + i * 10),
                )
                .0
                .scale
        })
        .fold(0.0, f32::max);
    // cubic-bezier(0.34, 1.36, 0.64, 1) peaks near 1.0431, so 0.97 springs to about 1.0013.
    assert!((peak - 1.0013).abs() < 0.0002, "{peak}");
}

#[test]
fn with_less_motion_a_press_lands_at_once_and_never_scales() {
    let reduced = Pose::of(&DAY, Kind::Primary, State::Pressed, Pace::Reduced);
    assert_eq!(reduced.scale, 1.0);
    assert_eq!(reduced.face, pose(State::Pressed).face);
    assert_eq!(
        Timing::of(State::Hover, State::Pressed, Pace::Reduced).ms,
        0.0
    );
    assert_eq!(
        Timing::of(State::Pressed, State::Hover, Pace::Reduced).ms,
        motion::STATE_MS
    );
    let t0 = Instant::now();
    let mut motion = at_rest(t0);
    motion.step(State::Pressed, reduced, Pace::Reduced, t0);
    assert_eq!(
        motion.step(State::Pressed, reduced, Pace::Reduced, t0),
        (reduced, false)
    );
}

#[test]
fn a_disabled_button_ignores_the_pointer() {
    let mut motion = Motion {
        hovered: true,
        pressed: true,
        ..Motion::default()
    };
    assert_eq!(motion.state(Availability::Disabled), State::Disabled);
    assert_eq!(motion.state(Availability::Loading), State::Rest);
    assert_eq!(motion.state(Availability::Ready), State::Pressed);
    motion.hovered = false;
    assert_eq!(motion.state(Availability::Ready), State::Rest);
}

#[test]
fn a_clear_fill_fades_in_its_own_colour_not_through_black() {
    let tint = Rgba(0x4F48_C938);
    assert_eq!(mix(Rgba::CLEAR, tint, 0.5), Rgba(0x4F48_C91C));
    assert_eq!(mix(tint, Rgba::CLEAR, 1.0), Rgba(0x4F48_C900));
    let lift = shadow_toward(
        Shadow::NONE,
        Shadow {
            color: Rgba(0x3027_B161),
            y: 4.0,
            blur: 12.0,
        },
        0.5,
    );
    assert_eq!(
        lift,
        Shadow {
            color: Rgba(0x3027_B131),
            y: 4.0,
            blur: 12.0
        }
    );
}

struct Host;

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        // Away from the corner the test pointer starts in.
        div()
            .size_full()
            .p(px(100.0))
            .child(Button::new("save", "Save", Kind::Primary).debug_selector(|| "save".into()))
    }
}

struct Counted {
    loading: bool,
    clicks: Rc<Cell<usize>>,
}

impl Render for Counted {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        let clicks = Rc::clone(&self.clicks);
        div().size_full().p(px(100.0)).child(
            Button::new("save", "Save", Kind::Primary)
                .debug_selector(|| "save".into())
                .when(self.loading, Button::loading)
                .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
        )
    }
}

#[gpui::test]
fn a_loading_button_takes_no_click(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let clicks = Rc::new(Cell::new(0));
    let (view, cx) = cx.add_window_view(|_, _| Counted {
        loading: true,
        clicks: Rc::clone(&clicks),
    });
    cx.run_until_parked();
    let save = cx
        .debug_bounds("save")
        .expect("the button is drawn")
        .center();
    cx.simulate_click(save, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(clicks.get(), 0);
    view.update(cx, |view, cx| {
        view.loading = false;
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_click(save, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(clicks.get(), 1);
}

fn frames(cx: &mut VisualTestContext) -> usize {
    cx.update(Window::simulate_next_frame)
}

/// Delivers frames and draws until nothing asks for another; how many that took.
fn settle(cx: &mut VisualTestContext) -> usize {
    let mut delivered = 0;
    while frames(cx) > 0 {
        delivered += 1;
        assert!(delivered < 4, "still asking for frames");
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    delivered
}

struct Plain;

impl Render for Plain {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        div().size_full()
    }
}

#[gpui::test]
fn a_button_requests_frames_only_while_a_change_runs(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_, plain) = cx.add_window_view(|_, _| Plain);
    plain.run_until_parked();
    let opening = settle(plain);
    let (_, cx) = cx.add_window_view(|_, _| Host);
    cx.run_until_parked();
    // A window with a button at rest asks for no more frames than an empty one.
    assert_eq!(settle(cx), opening);
    assert_eq!(frames(cx), 0);
    let save = cx.debug_bounds("save").expect("the button is drawn");
    cx.simulate_mouse_move(save.center(), None, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(frames(cx), 1);
    // Past the hover's 120 ms the frame already asked for finds it settled, and none follows.
    cx.executor().advance_clock(MS(250));
    assert_eq!(settle(cx), 1);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(frames(cx), 0);
}

#[test]
fn a_link_is_its_label_alone_and_never_sinks() {
    let pressed = Pose::of(&DAY, Kind::Link, State::Pressed, Pace::Full);
    assert_eq!(pressed.scale, 1.0);
    assert_eq!(pressed.face, DAY.link.pressed);
    let disabled = Pose::of(&DAY, Kind::Link, State::Disabled, Pace::Full);
    assert_eq!(disabled.face.edge, Rgba::CLEAR);
    assert_eq!(disabled.face.label, DAY.disabled);
}

struct Spoken {
    names: Rc<Cell<[Option<String>; 3]>>,
}

impl Render for Spoken {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        let names = Rc::clone(&self.names);
        gpui::canvas(
            move |_, window, cx| {
                let mut name = |button: Button| {
                    let mut node = gpui_kit::accesskit::Node::new(gpui_kit::Role::Button);
                    let element =
                        RenderOnce::render(RenderOnce::render(button, window, cx), window, cx)
                            .into_element();
                    gpui::Element::write_a11y_info(&element, &mut node);
                    node.label().map(str::to_owned)
                };
                names.set([
                    name(Button::new("ready", "Settings", Kind::Secondary)),
                    name(
                        Button::new("named", "Retry", Kind::Quiet)
                            .accessibility_label("Retry voice"),
                    ),
                    name(Button::new("busy", "Save", Kind::Primary).loading()),
                ]);
            },
            |_, (), _, _| {},
        )
        .size_full()
    }
}

#[gpui::test]
fn every_button_names_itself_to_accessibility(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let names = Rc::new(Cell::new([None, None, None]));
    let (_, cx) = cx.add_window_view(|_, _| Spoken {
        names: Rc::clone(&names),
    });
    cx.run_until_parked();
    assert_eq!(
        names.take(),
        [
            Some("Settings".to_owned()),
            Some("Retry voice".to_owned()),
            Some("Save".to_owned()),
        ]
    );
}

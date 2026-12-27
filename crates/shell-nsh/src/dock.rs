//! The pill, peek and panel share one overlay, placement and reversible reveal.

use std::time::Instant;

use kumochi_protocol::message::AppearanceSettings;
use kumochi_shell_core::presence::geometry::peek::{DockArea, TextSize, Widths};
use kumochi_shell_core::presence::kumo::Mood;
use kumochi_shell_core::voice::level::VoiceLevel;
use nsh_base::theme;
use nsh_core::element::{
    AdaptiveColor, BoxShadow, Memo, NativeView, ParentElement, Signal, Styled, View, color, effect,
    font_scale, px, run_on_main_thread, signal, spawn, timer_until, untracked, view,
};
use nsh_core::time::now;

use crate::platform::shell::peek::sizes_changed;
use crate::platform::shell::pull::KumoPull;
use crate::platform::shell::{DockGeometry, PeekCopy, Told};
use crate::platform::{Dock, Os};
use crate::ui::kumo::{self, Preset};
use crate::ui::theme::{Backdrop, Tone};
use crate::ui::{card, motion};

fn project(told: Told, now: Instant) -> (Mood, Option<Instant>) {
    let end = told.then.map(|(at, _)| at).filter(|at| *at > now);
    (told.at(now).mood(now), end)
}

/// One root-owned projection for the bar and tray, independent of the peek's mount.
pub(super) fn mood(
    facts: Memo<Told>,
    preset: Option<Preset>,
    expired: impl Fn() + Clone + 'static,
) -> Signal<Mood> {
    let state = signal(project(untracked(|| facts.get()), now()).0);
    effect(move || {
        let told = facts.get();
        let (mood, end) = project(told, now());
        let show = move |mood| {
            if state.get_untracked() != mood {
                state.set(mood);
            }
        };
        show(mood);
        if let Some(end) = end {
            let expired = expired.clone();
            // A newer report or disposal cancels this effect's sole outstanding wake.
            spawn(async move {
                timer_until(end).await;
                show(project(told, now()).0);
                if preset.is_none() {
                    expired();
                }
            });
        } else if told.then.is_some() && preset.is_none() {
            expired();
        }
    });
    state
}

/// Changes what the dock is sized for, and places it again when that is new. The UI thread keeps it,
/// where every Place reads it.
fn place_for(change: impl FnOnce(&mut DockArea) + Send + 'static) {
    drop(run_on_main_thread(move || {
        if sizes_changed(change) {
            Os::place_again();
        }
    }));
}

fn light(mood: Mood) -> Option<(Tone, f32)> {
    match mood {
        Mood::Ready | Mood::Offline | Mood::Quiet => None,
        Mood::Listening | Mood::Working => Some((Tone::LightListen, 0.65)),
        Mood::Speaking | Mood::Thinking => Some((Tone::LightSpeak, 0.65)),
        Mood::Done => Some((Tone::LightAttention, 0.70)),
        Mood::NeedsYou => Some((Tone::LightAttention, 0.90)),
        Mood::Failed => Some((Tone::LightError, 0.50)),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the dock's one view reads each root-owned signal it draws"
)]
pub(super) fn content(
    marker: NativeView,
    geometry: Signal<Option<DockGeometry>>,
    facts: Memo<Told>,
    preset: Option<Preset>,
    mood: Signal<Mood>,
    copy: Signal<PeekCopy>,
    reveal: motion::Reveal,
    (backdrop, appearance): (Memo<Backdrop>, Signal<AppearanceSettings>),
    voices: (Signal<VoiceLevel>, VoiceLevel),
    chords: Signal<u64>,
    pulls: KumoPull,
) -> View {
    effect(move || {
        let text = TextSize::new(font_scale());
        let widths = appearance.with(|a| Widths::from(a.dock_width));
        place_for(move |sizes| {
            sizes.text = text;
            sizes.widths = widths;
        });
    });
    let hint = move || {
        if preset.is_some() {
            PeekCopy::preset(Mood::Ready).hint
        } else {
            copy.with(|c| c.hint.clone())
        }
    };
    let pill = view()
        .size_full()
        .style_with(move |s| {
            let radius = geometry
                .get()
                .map_or(0.0, |g| g.local_shape(g.shapes.pill())[4]);
            s.rounded(px(radius))
        })
        .border_1()
        .style_with(move |s| {
            let mood = mood.get();
            let palette = theme();
            let ring = if mood == Mood::NeedsYou {
                palette.color(Tone::BarAttentionRing.token())
            } else {
                None
            };
            let s = s.border_color(ring.unwrap_or(AdaptiveColor::TRANSPARENT));
            let s = if reveal.reduced() {
                s.transition_none()
            } else {
                s.transition().duration(motion::LIGHT_MS).ease_out()
            };
            let Some((tone, strength)) = light(mood) else {
                return s;
            };
            let tint = palette.color(tone.token()).unwrap_or(palette.primary);
            s.shadow([BoxShadow {
                blur: px(6.0),
                spread: px(1.0),
                color: color(tint.opacity(strength)).into(),
                ..BoxShadow::default()
            }])
        });
    let pill = view()
        .absolute()
        .bg(|| theme().background)
        .style_with(move |s| {
            let Some(g) = geometry.get().filter(|g| g.visibility.is_some()) else {
                return s.hidden();
            };
            let fraction = reveal.visible();
            let opacity = if reveal.reduced() {
                1.0 - fraction
            } else {
                (1.0 - fraction / 0.4).max(0.0)
            };
            if opacity <= 0.0 {
                return s.hidden();
            }
            if kumochi_protocol::constants::GATE_IDENTITY {
                Os::pill_visible();
            }
            let [left, top, width, height, radius] = g.local_shape(g.shapes.pill());
            s.left(px(left))
                .top(px(top))
                .w(px(width))
                .h(px(height))
                .rounded(px(radius))
                .opacity(opacity)
        })
        .child(pill);
    view()
        .child(marker.absolute().w(px(0.)).h(px(0.)))
        .children([
            card::ground(reveal, backdrop),
            pill,
            card::contact(geometry, reveal),
            card::measured_hint(geometry, hint, |taller| {
                place_for(move |sizes| sizes.taller = taller);
            }),
        ])
        .children(kumo::view::on_peek(
            facts,
            geometry,
            preset,
            reveal,
            copy,
            appearance,
            <Os as Dock>::peek_action,
            voices,
            chords,
            pulls,
        ))
}

#[cfg(test)]
mod tests {
    use crate::words::catalog;
    use std::time::{Duration, SystemTime};

    use kumochi_protocol::message::DockWidth;
    use kumochi_shell_core::presence::geometry::Position;
    use kumochi_shell_core::presence::geometry::peek::Visibility;
    use kumochi_shell_core::presence::kumo::{Facts, Run};
    use nsh_core::element::{
        Component, IntoElement, NoEvent, Root, Scope, SignalEquals, computed, native,
        set_color_scheme, signal_with, timer,
    };
    use nsh_core::platform::Appearance;
    use nsh_core::time::Clock;
    use nsh_core::{ApproxTextEngine, Core, MountItem, Points, Size};

    use super::*;
    use crate::platform::shell::peek::sized;

    struct RestingDock;

    impl Component for RestingDock {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            set_color_scheme(Appearance::Dark);
            let geometry = signal(None);
            spawn(async move {
                timer(Duration::from_millis(100)).await;
                set_color_scheme(Appearance::Light);
                geometry.set(DockGeometry::new(
                    Position::TopCenter,
                    [0, 0, 1600, 900],
                    1.0,
                    Some(Visibility::Rest),
                ));
            });
            content(
                native("marker"),
                geometry,
                computed(|| Told::only(Facts::READY)),
                None,
                signal(Mood::Ready),
                signal(PeekCopy::default()),
                motion::Reveal::new(geometry, None),
                (
                    computed(|| Backdrop::Solid),
                    signal(AppearanceSettings::default()),
                ),
                (
                    signal_with(VoiceLevel::default(), SignalEquals::Never),
                    VoiceLevel::default(),
                ),
                signal(0),
                KumoPull::default(),
            )
        }
    }

    #[test]
    fn the_first_visible_day_pill_does_not_paint_the_previous_dark_fill() {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        clock.advance_to(clock.now() + Duration::from_secs(3600));
        let _time = clock.enter();
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_tokens(crate::ui::theme::tokens().expect("the theme reads"));
        core.mount_root(&Root::new::<RestingDock>(|| ()));
        let first = core.commit().expect("the overlay mounts").items;
        core.run_component_tasks();
        clock.advance_to(clock.now() + Duration::from_millis(100));
        core.run_component_tasks();
        let placed = core.commit().expect("the pill is placed").items;
        let (fill, mut style) = placed
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewStyle { id, style }
                    if !style.hidden
                        && style.border_radius.0 > 0.0
                        && style.background_color.0 == 0xFAF9_FFFF =>
                {
                    Some((*id, style.clone()))
                }
                _ => None,
            })
            .expect("the pill is placed in Day");
        let old = first
            .iter()
            .rev()
            .find_map(|item| match item {
                MountItem::ViewStyle { id, style } if *id == fill => Some(style),
                _ => None,
            })
            .expect("the hidden overlay already has the dark fill");
        assert_eq!(old.background_color.0, 0x1413_1CFF);
        drop(nsh_core::transition::restyle(old, &mut style, false));
        assert_eq!(style.background_color.0, 0xFAF9_FFFF);
    }

    /// The dock as mounted, then with Large and with Small saved, 100 ms apart.
    struct Widened;

    impl Component for Widened {
        type Props = ();
        type Event = NoEvent;

        fn view((): (), _: Scope<NoEvent>) -> impl IntoElement {
            let geometry = signal(None);
            let appearance = signal(AppearanceSettings::default());
            spawn(async move {
                for dock_width in [DockWidth::Large, DockWidth::Small] {
                    timer(Duration::from_millis(100)).await;
                    appearance.update(|a| a.dock_width = dock_width);
                }
            });
            content(
                native("marker"),
                geometry,
                computed(|| Told::only(Facts::READY)),
                None,
                signal(Mood::Ready),
                signal(PeekCopy::default()),
                motion::Reveal::new(geometry, None),
                (computed(|| Backdrop::Solid), appearance),
                (
                    signal_with(VoiceLevel::default(), SignalEquals::Never),
                    VoiceLevel::default(),
                ),
                signal(0),
                KumoPull::default(),
            )
        }
    }

    /// What the UI thread sizes the dock for follows each saved choice with nothing reopened.
    /// Mutations: read the choice once, at the mount; keep the usual widths until one is picked.
    #[test]
    fn a_saved_width_sizes_the_dock_at_once() {
        let clock = Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let mut core = Core::new(ApproxTextEngine, Size::new(Points(584.0), Points(656.0)));
        core.set_tokens(crate::ui::theme::tokens().expect("the theme reads"));
        core.mount_root(&Root::new::<Widened>(|| ()));
        let sized = [0, 100, 100].map(|after| {
            clock.advance_to(clock.now() + Duration::from_millis(after));
            for _ in 0..3 {
                core.run_component_tasks();
                drop(core.commit());
                for task in core.take_main_thread_tasks() {
                    task.run();
                }
            }
            let Widths { peek, panel } = sized([0, 0, 2560, 1392]).widths;
            [peek, panel]
        });
        assert_eq!(sized, [[480, 720], [600, 900], [340, 520]]);
    }

    #[test]
    fn the_tooltip_shows_only_the_product_and_localized_state() {
        use kumochi_protocol::constants::ProductIdentity;

        let app = ProductIdentity::ACTIVE.display_name;
        let strings = catalog();
        assert_eq!(
            strings.dock_tooltip(Mood::NeedsYou.word()),
            format!("{app} · Needs you")
        );
        assert_eq!(
            strings.dock_tooltip(Mood::Failed.word()),
            format!("{app} · Something failed")
        );
    }

    #[test]
    fn done_arms_one_deadline_then_projects_the_standing_notice() {
        let now = Instant::now();
        let end = now + Duration::from_millis(1500);
        let done = Preset::parse("done")
            .expect("a known preset")
            .facts_at_mount(now);
        assert_eq!(done.facts.run, Run::Done(now));
        assert_eq!(project(done, now), (Mood::Done, Some(end)));
        assert_eq!(project(done, end), (Mood::Ready, None));

        let told = Told {
            facts: Facts {
                run: Run::Done(now),
                ..Facts::READY
            },
            then: Some((
                end,
                Facts {
                    run: Run::NeedsYou(now),
                    ..Facts::READY
                },
            )),
        };
        assert_eq!(
            project(told, now + Duration::from_millis(1499)),
            (Mood::Done, Some(end))
        );
        assert_eq!(project(told, end), (Mood::NeedsYou, None));
    }

    #[test]
    fn settled_lights_match_the_face_and_attention_is_the_strongest() {
        for mood in [Mood::Ready, Mood::Quiet, Mood::Offline] {
            assert_eq!(light(mood), None);
        }
        assert_eq!(
            light(Mood::Working).map(|(tone, _)| tone),
            Some(Tone::LightListen)
        );
        assert_eq!(
            light(Mood::Thinking).map(|(tone, _)| tone),
            Some(Tone::LightSpeak)
        );
        let (tone, strength) = light(Mood::NeedsYou).expect("attention lights the pill");
        assert_eq!(tone, Tone::LightAttention);
        let (tone, low) = light(Mood::Failed).expect("failure lights the pill");
        assert_eq!(tone, Tone::LightError);
        assert!(low < strength);
    }
}

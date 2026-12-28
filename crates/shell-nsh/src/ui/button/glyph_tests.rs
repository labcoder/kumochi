use nsh_core::canvas::{CanvasOp, Damage, DamageScan, Paint};
use nsh_core::element::{AnyElement, Component, IntoElement, NoEvent, Root, Scope, Styled, canvas};
use nsh_core::{ApproxTextEngine, Core, MountItem, Size};

use super::{Kind, compact_icon, glyph, key_eye, px, theme};

type Sample = (&'static str, fn() -> AnyElement);

const ICONS: [Sample; 8] = [
    ("Show key", || {
        key_eye("Show key".into(), || false, || false).into_element()
    }),
    ("Hide key", || {
        key_eye("Show key".into(), || true, || false).into_element()
    }),
    ("Open as window", || {
        compact_icon(
            "Open as window".into(),
            glyph::AS_WINDOW,
            Kind::Quiet,
            || false,
        )
        .into_element()
    }),
    ("Dismiss one", || {
        compact_icon(
            "Dismiss one".into(),
            glyph::DISMISS_ONE,
            Kind::Quiet,
            || false,
        )
        .into_element()
    }),
    ("Screen", || {
        canvas(|| glyph::screen(nsh_base::theme().foreground))
            .size(px(14.0))
            .into_element()
    }),
    ("Picture", || {
        canvas(|| glyph::picture(nsh_base::theme().foreground))
            .size(px(14.0))
            .into_element()
    }),
    ("Remove", || {
        canvas(|| glyph::cross(nsh_base::theme().foreground))
            .size(px(14.0))
            .into_element()
    }),
    ("Busy", || glyph::spinner().into_element()),
];

#[derive(Clone, PartialEq, nsh_core::element::Props)]
struct Icon {
    index: usize,
}

struct Fixture;

impl Component for Fixture {
    type Props = Icon;
    type Event = NoEvent;

    fn view(Icon { index }: Icon, _: Scope<NoEvent>) -> impl IntoElement {
        ICONS[index].1()
    }
}

#[test]
fn shell_glyphs_paint_without_the_svg_image_decoder() {
    for look in [theme::Look::Day, theme::Look::Dusk] {
        let drawings: Vec<_> = ICONS
            .iter()
            .enumerate()
            .map(|(index, (name, _))| {
                let mut core = Core::new(ApproxTextEngine, Size::new(px(40.0), px(40.0)));
                core.set_tokens(theme::tokens().expect("shell theme"));
                core.set_appearance(theme::appearance(look));
                core.mount_root(&Root::new::<Fixture>(move || Icon { index }));
                let drawing = core
                    .commit()
                    .expect("mounted glyph")
                    .items
                    .into_iter()
                    .find_map(|item| match item {
                        MountItem::Canvas { drawing, .. } => Some(drawing),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("{look:?} {name}: no canvas"));
                assert!(
                    matches!(
                        DamageScan::default().painted_after(&drawing.ops, 0, |_| 0.0),
                        Damage::Rect(_)
                    ) && drawing.ops.iter().any(|op| matches!(op,
                        CanvasOp::StrokeStyle(Paint::Color(ink)) if !ink.is_transparent()
                    )),
                    "{look:?} {name}: no visible stroke"
                );
                drawing
            })
            .collect();
        assert_ne!(
            drawings[0].ops, drawings[1].ops,
            "{look:?}: both eyes are the same"
        );
    }
}

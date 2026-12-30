//! The bundled path and paint tables, decoded on demand into reusable canvas values.

use std::collections::HashMap;
use std::sync::Arc;

use nsh_core::canvas::{CanvasGradient, FillRule, Path, PathOp, svg_path};
use nsh_core::color::Rgba;
use nsh_core::element::{Painter, point, px};
use nsh_core::geometry::percentage;
use nsh_core::{Color, JsonValue};

use super::Pose;

const BASE: &str = include_str!("native.json");
const GRADIENTS: &str = include_str!("native-gradients.json");

type GradientPair = [Arc<CanvasGradient>; 2];
type GradientRecipes = HashMap<String, GradientPair>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Body,
    Shading,
    LeftEye,
    RightEye,
    Other,
}

struct Layer {
    role: Role,
    path: Path,
    paints: [Color; 2],
}

struct Recipe {
    layers: Vec<Layer>,
    gradients: [Option<GradientPair>; 2],
}

pub(super) struct Art {
    floor: [f32; 2],
    body_width: f32,
    recipes: HashMap<String, Recipe>,
}

impl Art {
    pub(super) fn bundled() -> Option<Self> {
        let gradients = gradient_recipes(GRADIENTS);
        if gradients.is_none() {
            tracing::warn!("Skylight gradients are invalid; using solid fills");
        }
        let art = Self::load(BASE, gradients.as_ref());
        if art.is_none() {
            tracing::warn!("Skylight fallback art is invalid; using the plain view");
        }
        art
    }

    fn load(base: &str, gradients: Option<&[GradientRecipes; 2]>) -> Option<Self> {
        let base: JsonValue = base.parse().ok()?;
        if base["version"].as_u64()? != 1 {
            return None;
        }
        let [x, y] = base["floor"].as_array()?.as_slice() else {
            return None;
        };
        let floor = [number(x)?, number(y)?];
        let body_width = number(&base["bodyWidth"])?;
        if body_width <= 0.0 {
            return None;
        }
        let paths = base["paths"]
            .as_array()?
            .iter()
            .map(|data| {
                let path = svg_path(data.as_str()?);
                matches!(&*path, [PathOp::MoveTo(..), .., PathOp::Close]).then_some(path)
            })
            .collect::<Option<Vec<_>>>()?;
        let paints = base["paints"]
            .as_array()?
            .iter()
            .map(paint)
            .collect::<Option<Vec<_>>>()?;
        let recipes = base["recipes"]
            .as_object()?
            .iter()
            .map(|(name, rows)| {
                let layers = rows
                    .as_array()?
                    .iter()
                    .map(|row| layer(row, &paths, &paints))
                    .collect::<Option<Vec<_>>>()?;
                let gradients = std::array::from_fn(|look| gradients?[look].get(name).cloned());
                Some((name.clone(), Recipe { layers, gradients }))
            })
            .collect::<Option<HashMap<_, _>>>()?;
        Some(Self {
            floor,
            body_width,
            recipes,
        })
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the resolved native dark flag"
    )]
    pub(super) fn draw(&self, [x, y, width]: [f32; 3], pose: Pose, dusk: bool) -> Painter {
        let Some(recipe) = self.recipes.get(pose.body()) else {
            return Painter::new();
        };
        let eyes = pose.eyes().and_then(|key| self.recipes.get(key));
        let look = usize::from(dusk);
        let scale = width / self.body_width;
        let [floor_x, floor_y] = self.floor;
        let mut painter = Painter::new().transform([
            scale,
            0.0,
            0.0,
            scale,
            x - floor_x * scale,
            y - floor_y * scale,
        ]);
        for layer in &recipe.layers {
            let path = &layer.path;
            if let Some(pair) = &recipe.gradients[look] {
                match layer.role {
                    Role::Body => {
                        for gradient in pair {
                            painter = painter
                                .fill_style(Arc::clone(gradient))
                                .fill_path(path, FillRule::NonZero);
                        }
                        continue;
                    }
                    Role::Shading => continue,
                    _ => {}
                }
            }
            let path = if matches!(layer.role, Role::LeftEye | Role::RightEye) {
                eyes.and_then(|eyes| eyes.layers.iter().find(|eye| eye.role == layer.role))
                    .map_or(path, |eye| &eye.path)
            } else {
                path
            };
            painter = painter
                .fill_style(layer.paints[look])
                .fill_path(path, FillRule::NonZero);
        }
        painter
    }
}

fn layer(row: &JsonValue, paths: &[Path], paints: &[Rgba]) -> Option<Layer> {
    let row = row.as_array()?;
    let [name, path, day, dusk, opacity @ ..] = row.as_slice() else {
        return None;
    };
    let role = match name.as_str()? {
        "body" => Role::Body,
        "belly" | "crown-light" => Role::Shading,
        "eye-left" => Role::LeftEye,
        "eye-right" => Role::RightEye,
        "contact-shadow" | "mouth" | "rain" => Role::Other,
        _ => return None,
    };
    let path = Arc::clone(paths.get(index(path)?)?);
    let mut day = *paints.get(index(day)?)?;
    let mut dusk = *paints.get(index(dusk)?)?;
    match opacity {
        [] => {}
        [a] => day.a = unit(a)?,
        [a, b] => {
            day.a = unit(a)?;
            dusk.a = unit(b)?;
        }
        _ => return None,
    }
    Some(Layer {
        role,
        path,
        paints: [day.into(), dusk.into()],
    })
}

fn gradient_recipes(source: &str) -> Option<[GradientRecipes; 2]> {
    let manifest: JsonValue = source.parse().ok()?;
    if manifest["version"].as_u64()? != 1 {
        return None;
    }
    let paints = manifest["gradients"]
        .as_array()?
        .iter()
        .map(|entry| gradient(entry).map(Arc::new))
        .collect::<Option<Vec<_>>>()?;
    let recipes = |look: &str| -> Option<GradientRecipes> {
        manifest["recipes"][look]
            .as_object()?
            .iter()
            .map(|(name, pair)| {
                let [linear, radial] = pair.as_array()?.as_slice() else {
                    return None;
                };
                Some((
                    name.clone(),
                    [
                        Arc::clone(paints.get(index(linear)?)?),
                        Arc::clone(paints.get(index(radial)?)?),
                    ],
                ))
            })
            .collect()
    };
    Some([recipes("day")?, recipes("dusk")?])
}

fn gradient(entry: &JsonValue) -> Option<CanvasGradient> {
    let at = |x: &JsonValue, y: &JsonValue| Some(point(px(number(x)?), px(number(y)?)));
    let mut gradient = match entry["kind"].as_str()? {
        "linear" => {
            let [x0, y0, x1, y1] = entry["xy"].as_array()?.as_slice() else {
                return None;
            };
            CanvasGradient::linear(at(x0, y0)?, at(x1, y1)?)
        }
        "radial" => {
            let [x0, y0, r0, x1, y1, r1] = entry["xyr"].as_array()?.as_slice() else {
                return None;
            };
            CanvasGradient::radial(at(x0, y0)?, px(number(r0)?), at(x1, y1)?, px(number(r1)?))
        }
        _ => return None,
    };
    for stop in entry["stops"].as_array()? {
        let [offset, color, opacity] = stop.as_array()?.as_slice() else {
            return None;
        };
        let mut color = paint(color)?;
        color.a = unit(opacity)?;
        gradient = gradient.add_color_stop(percentage(unit(offset)?), color);
    }
    (!gradient.stops.is_empty()).then_some(gradient)
}

fn index(value: &JsonValue) -> Option<usize> {
    usize::try_from(value.as_u64()?).ok()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "NativeShell's points and color channels take f32"
)]
fn number(value: &JsonValue) -> Option<f32> {
    let number = value.as_f64()? as f32;
    number.is_finite().then_some(number)
}

fn unit(value: &JsonValue) -> Option<f32> {
    let value = number(value)?;
    (0.0..=1.0).contains(&value).then_some(value)
}

fn paint(value: &JsonValue) -> Option<Rgba> {
    Rgba::try_from(value.as_str()?).ok()
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::ReplyMood;
    use kumochi_shell_core::presence::kumo::Mood;
    use nsh_core::canvas::{CanvasOp, GradientShape, Num, Paint};
    use nsh_core::color::rgba;

    use super::{Arc, Art, BASE, GRADIENTS, Path, Pose, gradient_recipes};

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "both values of the native dark flag"
    )]
    fn fills(art: &Art, pose: Pose, dusk: bool) -> Vec<(Paint, Path)> {
        art.draw([48.0, 54.0, 64.0], pose, dusk)
            .finish()
            .ops
            .windows(2)
            .filter_map(|ops| match ops {
                [CanvasOp::FillStyle(paint), CanvasOp::Fill(Some(path), _)] => {
                    Some((paint.clone(), Arc::clone(path)))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn both_looks_draw_every_mood_with_an_opaque_body_and_dry_failed_hold() {
        let gradients = gradient_recipes(GRADIENTS).expect("valid gradient manifest");
        let art = Art::load(BASE, Some(&gradients)).expect("valid base manifest");
        let solid = Art::load(BASE, None).expect("the base does not need gradients");
        for mood in [
            Mood::Ready,
            Mood::Listening,
            Mood::Thinking,
            Mood::Speaking,
            Mood::Working,
            Mood::Done,
            Mood::NeedsYou,
            Mood::Failed,
            Mood::Offline,
            Mood::Quiet,
        ] {
            for (dusk, shadow) in [(false, 0x23_49_69_29), (true, 0x03_09_16_52)] {
                let pose = Pose::new(mood, ReplyMood::Neutral, false);
                let lit = fills(&art, pose, dusk);
                let flat = fills(&solid, pose, dusk);
                let mouth = usize::from(mood == Mood::Speaking);
                assert_eq!(lit.len(), 5 + mouth, "{pose:?}, dusk {dusk}");
                assert_eq!(flat.len(), 6 + mouth, "{pose:?}, dusk {dusk}");
                assert_eq!(flat[0].0, Paint::Color(rgba(shadow).into()), "{pose:?}");
                assert_eq!(lit[0].0, flat[0].0, "{pose:?}");
                let Paint::Color(body) = flat[1].0 else {
                    panic!("expected the solid body for {pose:?}");
                };
                assert_eq!(body.0 & 0xff, 0xff, "the card must not show through");
                let [Paint::Gradient(sky), Paint::Gradient(light)] = [&lit[1].0, &lit[2].0] else {
                    panic!("expected both Skylight gradients for {pose:?}");
                };
                assert!(
                    matches!(sky.shape, GradientShape::Linear { .. })
                        && matches!(light.shape, GradientShape::Radial { .. }),
                    "sky must be filled first, then the glow"
                );
                assert!(Arc::ptr_eq(&lit[1].1, &lit[2].1), "same cached body");
                assert_eq!(lit[1].1, flat[1].1, "same silhouette in both modes");
                assert_eq!(lit[3..], flat[4..], "same eyes and mouth in both modes");
            }
        }
    }

    #[test]
    fn replies_replace_only_the_eyes_and_private_focus_wins() {
        let art = Art::load(BASE, None).expect("valid base manifest");
        let draw = |mood, reply, averted| fills(&art, Pose::new(mood, reply, averted), false);
        let speaking = draw(Mood::Speaking, ReplyMood::Neutral, false);
        for reply in [ReplyMood::Happy, ReplyMood::Sad, ReplyMood::Excited] {
            let with_reply = draw(Mood::Speaking, reply, false);
            let ready_reply = draw(Mood::Ready, reply, false);
            assert_eq!(with_reply[..4], speaking[..4], "{reply:?} changes no light");
            assert_eq!(with_reply[4..6], ready_reply[4..6], "{reply:?} eye swap");
            assert_ne!(
                with_reply[4..6],
                speaking[4..6],
                "{reply:?} changes the eyes"
            );
            assert_eq!(with_reply[6], speaking[6], "{reply:?} keeps the mouth");
        }
        let private = draw(Mood::Speaking, ReplyMood::Excited, true);
        assert_eq!(
            private,
            draw(Mood::Speaking, ReplyMood::Neutral, true),
            "private eyes override a reply"
        );
        assert_eq!(private[..4], speaking[..4], "private focus keeps the light");
        assert_ne!(
            private[4..6],
            speaking[4..6],
            "private focus closes both eyes"
        );

        let quiet = draw(Mood::Quiet, ReplyMood::Neutral, false);
        let quiet_excited = draw(Mood::Quiet, ReplyMood::Excited, false);
        assert_eq!(
            quiet_excited[..4],
            quiet[..4],
            "Quiet keeps its dimmer body"
        );
        assert_ne!(
            quiet_excited[4..],
            quiet[4..],
            "Quiet Excited reverses the bend"
        );
        assert_ne!(
            quiet_excited[4..],
            draw(Mood::Ready, ReplyMood::Excited, false)[4..],
            "Quiet Excited does not open the eyes"
        );
    }

    #[test]
    fn the_artboard_floor_stays_anchored_when_the_body_scales() {
        let art = Art::load(BASE, None).expect("valid base manifest");
        let pose = Pose::new(Mood::Ready, ReplyMood::Neutral, false);
        for (width, matrix) in [
            (32.0, [0.5, 0.0, 0.0, 0.5, 6.0, 20.0]),
            (40.0, [0.625, 0.0, 0.0, 0.625, 0.0, 13.25]),
            (48.0, [0.75, 0.0, 0.0, 0.75, -6.0, 6.5]),
            (64.0, [1.0, 0.0, 0.0, 1.0, -18.0, -7.0]),
            (127.0, [1.984_375, 0.0, 0.0, 1.984_375, -65.25, -60.156_25]),
        ] {
            let drawing = art.draw([30.0, 47.0, width], pose, false).finish();
            assert_eq!(
                drawing.ops.first(),
                Some(&CanvasOp::Transform(matrix.map(Num::Const))),
                "the floor is at 30,47 for a {width}pt body"
            );
            assert!(drawing.slots.is_empty(), "fallback should be clockless");
        }
    }

    #[test]
    fn a_broken_path_or_index_rejects_the_base_art() {
        for corrupt in [
            BASE.replacen("27 54 Z", "27 54 X", 1),
            BASE.replacen("[\"body\",1,", "[\"body\",99,", 1),
        ] {
            assert!(
                Art::load(&corrupt, None).is_none(),
                "do not draw partial art"
            );
        }
    }
}

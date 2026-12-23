//! A call played as the product plays it, and what the finished drawing shows: its painted words,
//! shapes and arrows, and its records' cells and points.

use std::collections::BTreeMap;
use std::sync::{Arc, atomic::AtomicBool};

use kumochi_scene::display::{PaintWork, Prim, TextMeasure as _, WideMeasure};
use kumochi_scene::geom::{Rect, Vec2};
use kumochi_scene::layout::{DEFAULT_CANVAS, LayoutState, SurfaceGeometry, recover};
use kumochi_scene::record::{Align, Rgb, Surface, Target};
use kumochi_scene::theme::Theme;
use kumochi_scene::{
    Admission, CallState, ErrorCode, Frame, GlobalBudget, Handle, Op, Others, Record,
    ReplacementAdmission, ReplacementDisposition, SceneEvent, SceneState, SceneView, Step,
    StepError, refuse_three_dimensional, screen,
};
use serde_json::Value;

use super::cases::{Expected, Given, Hue};
use crate::connections::marks_check::{DISPLAY, SCREEN_SIZE, boxes_row};
use crate::dispatch::validate_draw;
use crate::drawing::CallError;

/// How far outside a thing an arrow's end may stop and still touch it, and how far a loose label
/// may sit from its shape or an arrow from its nearest thing, in canvas units.
const TOUCH: f32 = 14.0;
const NEAR: f32 = 48.0;
/// The share of the picture past which a shape is a backdrop, not the thing a label names.
const BACKDROP: f32 = 0.6;

/// Why a call stopped: an error code and a schema field path, never the model's text.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Refusal {
    pub(super) code: String,
    pub(super) field: String,
}

impl From<StepError> for Refusal {
    fn from(error: StepError) -> Self {
        Self {
            code: error.code.to_string(),
            field: error.path.to_string(),
        }
    }
}

impl From<CallError> for Refusal {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Step(error) => error.into(),
            error => Self {
                code: error.to_string(),
                field: "-".to_owned(),
            },
        }
    }
}

/// The drawings on screen, and the budget they share.
#[derive(Default)]
pub(super) struct Stage {
    pub(super) scenes: Vec<SceneState>,
    budget: GlobalBudget,
    calls: u32,
}

/// The scene a call draws in.
enum Bound {
    None,
    /// A new scene, until its first step is admitted.
    New(Box<SceneState>),
    /// One on screen, by its place in [`Stage::scenes`].
    Held(usize),
}

impl Stage {
    /// Plays one complete call through the product's parser, order guard, stamp and admission. A
    /// refusal leaves the steps before it, and a missing `end` is supplied, as the product does.
    pub(super) fn play(&mut self, args: &str, given: Given) -> Result<(), Refusal> {
        let (records, _) = validate_draw(args.as_bytes())?.records.into_parts();
        let mut guard = CallState::default();
        let mut bound = Bound::None;
        self.calls += 1;
        let call = self.calls.to_string();
        for record in records {
            let mut record = record.for_call(1, &call);
            if let (Record::Begin(begin), Bound::None) = (&mut record, &bound) {
                if begin.surface == Surface::Screen {
                    if !matches!(given, Given::Rows | Given::Error | Given::Desk(_)) {
                        return Err(CallError::NoScreenPicture.into());
                    }
                    screen::stamp(begin, SCREEN_SIZE, DISPLAY)?;
                }
                let held = self.scenes.iter().position(|scene| {
                    let header = scene.header();
                    header.scene == begin.scene && header.surface == begin.surface
                });
                bound = match held {
                    Some(at) => Bound::Held(at),
                    None => Bound::New(Box::new(SceneState::begin(begin.clone())?)),
                };
            }
            let header = match &bound {
                Bound::None => return Err(StepError::new(ErrorCode::BeforeBegin).into()),
                Bound::New(scene) => scene.header(),
                Bound::Held(at) => self.scenes[*at].header(),
            };
            guard.accept(&record, header)?;
            if let Record::Step(mut step) = record {
                refuse_three_dimensional(&step)?;
                if header.surface == Surface::Screen {
                    screen::drop_authored_style(&mut step);
                }
                bound = Bound::Held(self.step(bound, &step)?);
            }
        }
        match bound {
            Bound::None => Err(StepError::new(ErrorCode::BeforeBegin).into()),
            Bound::New(_) | Bound::Held(_) => Ok(()),
        }
    }

    /// Whether all that is left on screen is one box over the asked row.
    pub(super) fn boxes_row(&self) -> bool {
        let mut left = self
            .scenes
            .iter()
            .flat_map(|scene| scene.objects().map(move |(id, ..)| (scene, id)));
        let (Some((scene, id)), None) = (left.next(), left.next()) else {
            return false;
        };
        let log = scene.recovery_log().iter();
        scene.header().surface == Surface::Screen
            && log
                .flat_map(|event| match event {
                    SceneEvent::Step { step, .. } => step.put.iter(),
                    SceneEvent::Stop(_) => [].iter(),
                })
                .any(|op| matches!(op, Op::Highlight(mark) if mark.id == *id && boxes_row(mark)))
    }

    /// Every step left on screen that put something, in the order drawn.
    pub(super) fn puts(&self) -> Vec<Put> {
        let steps = self.scenes.iter().flat_map(|scene| {
            let screen = scene.header().surface == Surface::Screen;
            let log = scene.recovery_log().iter();
            log.filter_map(move |event| match event {
                SceneEvent::Step { step, .. } => Some((screen, step)),
                SceneEvent::Stop(_) => None,
            })
        });
        steps
            .filter(|(_, step)| step.put.iter().next().is_some())
            .map(|(screen, step)| Put {
                screen,
                say: step.say.as_ref().map_or("", |say| say.as_str()).to_owned(),
                marks: step
                    .put
                    .iter()
                    .filter_map(|op| match op {
                        Op::Highlight(mark) => match mark.target {
                            Target::Box(bounds) => Some(bounds.map(f32::from)),
                            Target::Anchor(_) => None,
                        },
                        _ => None,
                    })
                    .collect(),
                labels: step
                    .put
                    .iter()
                    .filter_map(|op| match op {
                        Op::Callout(callout) => Some(callout.text.as_str().to_owned()),
                        _ => None,
                    })
                    .collect(),
            })
            .collect()
    }

    /// Commits a step, a new scene's first one with the drawings it replaces, and returns the
    /// scene's place.
    fn step(&mut self, bound: Bound, step: &Step) -> Result<usize, StepError> {
        const KEPT: &str = "nothing moved a scene between its admission and its commit";
        let (at, scene) = match bound {
            Bound::Held(at) => {
                let scene = &mut self.scenes[at];
                if let Admission::New(admitted) = scene.admit_checked(step, &self.budget)? {
                    scene.commit(admitted, &mut self.budget).expect(KEPT);
                }
                return Ok(at);
            }
            Bound::New(scene) => (self.scenes.len(), *scene),
            Bound::None => return Err(StepError::new(ErrorCode::BeforeBegin)),
        };
        let mut victims = match scene.header().others {
            Others::Clear => std::mem::take(&mut self.scenes),
            Others::Keep => Vec::new(),
        };
        let at = at - victims.len();
        let admission = ReplacementAdmission::checked(
            scene,
            step,
            &victims.iter().collect::<Vec<_>>(),
            &self.budget,
        );
        let admission = match admission {
            Ok(admission) => admission,
            Err(error) => {
                self.scenes.append(&mut victims);
                return Err(error);
            }
        };
        let (scene, _) = admission
            .settle(
                &mut victims.iter_mut().collect::<Vec<_>>(),
                &mut self.budget,
                ReplacementDisposition::Install,
            )
            .expect(KEPT)
            .expect("an installed scene comes back");
        self.scenes.push(scene);
        Ok(at)
    }
}

/// A step that put something: where, what it said, the boxes its highlights mark, in the
/// picture's pixels on the screen, and its callouts' text.
pub(super) struct Put {
    pub(super) screen: bool,
    pub(super) say: String,
    pub(super) marks: Vec<[f32; 4]>,
    pub(super) labels: Vec<String>,
}

/// One scene laid out and at rest, as the shell would paint it with the brain's text widths.
pub(super) struct Painted {
    pub(super) frame: Frame,
    layout: LayoutState,
}

impl Painted {
    pub(super) fn of(scene: &SceneState) -> Option<Self> {
        let (scene, layout) = recover(
            scene.header().clone(),
            scene.recovery_log(),
            SurfaceGeometry::Overlay {
                default_canvas: DEFAULT_CANVAS,
            },
            &Arc::new(Theme::default()),
            &mut WideMeasure,
            &AtomicBool::new(false),
            Some(PaintWork::LIMITS),
        )
        .ok()?;
        let mut frame = Frame::new();
        SceneView::new(&layout, scene.activated())
            .frame(0, &mut frame)
            .ok()?;
        Some(Self { frame, layout })
    }

    /// The canvas, grown to hold whatever was painted past its edges.
    pub(super) fn bounds(&self, [width, height]: [f32; 2]) -> Rect {
        let canvas = Rect {
            origin: Vec2::default(),
            size: Vec2::new(width, height),
        };
        self.frame
            .paint_items()
            .flat_map(|(item, _, prims)| {
                prims
                    .iter()
                    .map(move |prim| item.transform.bounds(extent(prim)))
            })
            .fold(canvas, Rect::union)
    }
}

struct Word {
    text: String,
    rect: Rect,
    handle: Handle,
}

struct Shape {
    rect: Rect,
    colors: Vec<Rgb>,
    handle: Handle,
}

struct Arrow {
    from: Vec2,
    to: Vec2,
    step: u32,
}

/// A label and the thing it names: its shape, or the words alone.
struct Named {
    text: String,
    rect: Rect,
    colors: Vec<Rgb>,
    handles: [Handle; 2],
}

/// What the drawings show together.
#[derive(Default)]
pub(super) struct Seen {
    words: Vec<Word>,
    named: Vec<Named>,
    arrows: Vec<Arrow>,
    /// Every rectangle or closed outline painted, for a group's frame.
    frames: Vec<Rect>,
    fading: Vec<Handle>,
    rows: Vec<Row>,
    points: Vec<Point>,
    tables: Vec<Rect>,
    charts: Vec<Rect>,
}

/// A table row's cells, each under its column's heading.
struct Row(Vec<(String, Value)>);

struct Point {
    kind: String,
    /// The category and the series it belongs to.
    names: [String; 2],
    x: Option<f64>,
    y: f64,
}

impl Seen {
    pub(super) fn of(scenes: &[SceneState], painted: &[Painted]) -> Self {
        let mut seen = Self::default();
        for (scene, painted) in scenes.iter().zip(painted) {
            let mut shapes = Vec::new();
            let mut loose = Vec::new();
            for (item, _, prims) in painted.frame.paint_items() {
                seen.item(item, prims, &mut shapes, &mut loose);
            }
            seen.name(&shapes, &loose);
            seen.words.append(&mut loose);
            seen.records(scene, &painted.layout);
        }
        seen
    }

    fn item(
        &mut self,
        item: &kumochi_scene::FrameItem,
        prims: &[Prim],
        shapes: &mut Vec<Shape>,
        loose: &mut Vec<Word>,
    ) {
        let place = |rect: Rect| item.transform.bounds(rect);
        let line = prims.iter().find_map(|prim| match prim {
            Prim::Line {
                points,
                closed: false,
                ..
            } => Some((*points.first()?, *points.last()?)),
            _ => None,
        });
        let heads: Vec<Vec2> = prims
            .iter()
            .filter_map(|prim| match prim {
                Prim::Fill { points, .. } if points.len() == 3 => Some(around(points).center()),
                _ => None,
            })
            .collect();
        let arrow = line.filter(|_| !heads.is_empty());
        if let Some((first, last)) = arrow {
            for head in heads {
                let (from, to) = if apart(head, last) <= apart(head, first) {
                    (first, last)
                } else {
                    (last, first)
                };
                self.arrows.push(Arrow {
                    from: item.transform.point(from),
                    to: item.transform.point(to),
                    step: item.handle.revision(),
                });
            }
        }
        let mut body: Option<Shape> = None;
        for prim in prims {
            let rect = place(extent(prim));
            let colors = match prim {
                Prim::Rect { fill, border, .. } => {
                    let border = border.map(|(paint, _)| paint);
                    fill.iter().chain(&border).map(|paint| paint.rgb).collect()
                }
                Prim::Fill { color, .. }
                | Prim::Line {
                    closed: true,
                    color,
                    ..
                } => vec![color.rgb],
                Prim::Line { .. } => continue,
                Prim::Text { text, .. } => {
                    let word = Word {
                        text: text.as_str().to_lowercase(),
                        rect,
                        handle: item.handle,
                    };
                    if arrow.is_some() {
                        self.words.push(word);
                    } else {
                        loose.push(word);
                    }
                    continue;
                }
            };
            self.frames.push(rect);
            let body = body.get_or_insert(Shape {
                rect,
                colors: Vec::new(),
                handle: item.handle,
            });
            body.rect = body.rect.union(rect);
            body.colors
                .extend(item.color.map_or(colors, |paint| vec![paint.rgb]));
        }
        shapes.extend(body.filter(|_| arrow.is_none()));
    }

    /// Pairs each label with the smallest shape around it, else the nearest one, else itself.
    fn name(&mut self, shapes: &[Shape], words: &[Word]) {
        let rects = || shapes.iter().map(|shape| shape.rect);
        let whole = rects()
            .chain(words.iter().map(|word| word.rect))
            .reduce(Rect::union)
            .map_or(0.0, area);
        for word in words {
            let shape = nearest(
                shapes
                    .iter()
                    .filter(|shape| area(shape.rect) < whole * BACKDROP || shapes.len() == 1),
                |shape| shape.rect,
                word.rect.center(),
                0.0,
            );
            self.named.push(Named {
                text: word.text.clone(),
                rect: shape.map_or(word.rect, |shape| shape.rect),
                colors: shape.map_or_else(Vec::new, |shape| shape.colors.clone()),
                handles: [word.handle, shape.map_or(word.handle, |shape| shape.handle)],
            });
        }
    }

    /// Reads the surviving rows, series and fades from the kept steps, with later changes applied.
    fn records(&mut self, scene: &SceneState, layout: &LayoutState) {
        let live: BTreeMap<&str, Handle> = scene
            .objects()
            .map(|(id, handle, _)| (id.as_str(), handle))
            .collect();
        let mut put: BTreeMap<String, (String, Value)> = BTreeMap::new();
        for event in scene.recovery_log() {
            let SceneEvent::Step { step, .. } = event else {
                continue;
            };
            let step = serde_json::to_value(&**step).unwrap_or_default();
            for (kind, fields) in list(&step["put"])
                .iter()
                .filter_map(Value::as_object)
                .flatten()
            {
                let faded = if kind == "anim" && fields["track"] == "opacity" {
                    &fields["target"]
                } else if fields["enter"] == "fade" {
                    &fields["id"]
                } else {
                    &Value::Null
                };
                self.fading.extend(live.get(id(faded)));
                put.insert(id(&fields["id"]).to_owned(), (kind.clone(), fields.clone()));
            }
            for change in list(&step["set"]) {
                if let Some((_, fields)) = put.get_mut(id(&change["target"])) {
                    for key in ["cells", "data"] {
                        if !change[key].is_null() {
                            fields[key] = change[key].clone();
                        }
                    }
                }
            }
        }
        put.retain(|id, _| live.contains_key(id.as_str()));
        for (id, _, kind) in scene.objects() {
            let Ok(Some(rect)) = layout.bounds(id) else {
                continue;
            };
            match kind {
                "table" => self.tables.push(rect),
                "chart" => self.charts.push(rect),
                _ => {}
            }
        }
        for (kind, fields) in put.values() {
            let Some((_, parent)) = put.get(id(&fields["in"])) else {
                continue;
            };
            match kind.as_str() {
                "row" => self.rows.push(Row(list(&fields["cells"])
                    .iter()
                    .enumerate()
                    .map(|(at, cell)| (text(&parent["cols"][at]), cell.clone()))
                    .collect())),
                "series" => {
                    for (at, point) in list(&fields["data"]).iter().enumerate() {
                        let Some(y) = number(point).or_else(|| number(&point[1])) else {
                            continue;
                        };
                        self.points.push(Point {
                            kind: text(&parent["kind"]),
                            names: [text(&parent["categories"][at]), text(&fields["name"])],
                            x: number(&point[0]),
                            y,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    /// The expected contents that aren't there, as fixed words.
    pub(super) fn missing(&self, want: &Expected) -> Vec<&'static str> {
        let holds = |word: &str| self.words.iter().any(|seen| seen.text.contains(word));
        let checks = [
            ("labels", want.labels.iter().all(|word| holds(word))),
            ("old-label-gone", !want.gone.iter().any(|word| holds(word))),
            ("arrows", self.arrows.len() >= want.arrows),
            (
                "links",
                want.links.iter().all(|&(from, to)| self.linked(from, to)),
            ),
            (
                "colors",
                want.colors.iter().all(|&(name, hue)| {
                    self.things(name)
                        .any(|thing| thing.colors.iter().any(|&rgb| is(rgb, hue)))
                }),
            ),
            ("cells", want.counts.is_empty() || self.tabled(want.counts)),
            ("bars", want.counts.is_empty() || self.barred(want.counts)),
            ("beside", want.counts.is_empty() || self.beside()),
            ("points", !want.parabola || self.parabola()),
            (
                "group",
                want.group
                    .is_none_or(|(title, inside, outside)| self.grouped(title, inside, outside)),
            ),
            (
                "steps",
                want.fades.is_none_or(|name| self.fades_first(name)),
            ),
        ];
        checks
            .into_iter()
            .filter_map(|(name, shown)| (!shown).then_some(name))
            .collect()
    }

    fn things<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Named> {
        self.named
            .iter()
            .filter(move |thing| thing.text.contains(name))
    }

    fn linked(&self, from: &str, to: &str) -> bool {
        self.arrows
            .iter()
            .any(|arrow| self.touches(arrow.from, from) && self.touches(arrow.to, to))
    }

    /// Whether the thing at `end` is the one called `name`.
    fn touches(&self, end: Vec2, name: &str) -> bool {
        nearest(self.named.iter(), |thing| thing.rect, end, TOUCH)
            .is_some_and(|at| self.things(name).any(|thing| thing.rect == at.rect))
    }

    fn tabled(&self, counts: &[(&str, f64)]) -> bool {
        counts.iter().all(|&(name, count)| {
            self.rows.iter().any(|Row(cells)| {
                let named = cells.iter().any(|(_, cell)| text(cell).contains(name));
                cells.iter().any(|(heading, cell)| {
                    number(cell) == Some(count) && (named || heading.contains(name))
                })
            })
        })
    }

    fn barred(&self, counts: &[(&str, f64)]) -> bool {
        let bars = || self.points.iter().filter(|point| point.kind == "bar");
        bars().count() == counts.len()
            && counts.iter().all(|&(name, count)| {
                bars().any(|bar| {
                    (bar.y - count).abs() < f64::EPSILON
                        && bar.names.iter().any(|label| label.contains(name))
                })
            })
    }

    fn beside(&self) -> bool {
        self.tables.iter().any(|table| {
            self.charts
                .iter()
                .any(|chart| table.max().x <= chart.origin.x || chart.max().x <= table.origin.x)
        })
    }

    fn parabola(&self) -> bool {
        let points: Vec<[f64; 2]> = self
            .points
            .iter()
            .filter_map(|point| Some([point.x?, point.y]))
            .collect();
        let reaches = |x: f64| points.iter().any(|point| (point[0] - x).abs() < 0.01);
        points.len() >= 13
            && [-3.0, 0.0, 3.0].into_iter().all(reaches)
            && points
                .iter()
                .all(|[x, y]| x.abs() < 3.01 && (y - x * x).abs() < 0.06)
    }

    fn grouped(&self, title: &str, inside: &[&str], outside: &str) -> bool {
        let within = |frame: Rect, name: &str, slack: f32| {
            self.words
                .iter()
                .filter(|word| word.text.contains(name))
                .any(|word| gap(frame, word.rect.center()) <= slack)
        };
        self.frames.iter().any(|&frame| {
            within(frame, title, TOUCH)
                && inside.iter().all(|name| within(frame, name, 0.0))
                && !within(frame, outside, 0.0)
        })
    }

    fn fades_first(&self, name: &str) -> bool {
        self.things(name).any(|thing| {
            let fades = thing.handles.iter().any(|at| self.fading.contains(at));
            let step = thing.handles[1].revision();
            fades && self.arrows.iter().all(|arrow| arrow.step > step)
        })
    }
}

/// The smallest of `things` that `point` is in or within `touch` of, else the nearest one within
/// [`NEAR`].
fn nearest<'a, T>(
    things: impl Iterator<Item = &'a T> + Clone,
    rect: impl Fn(&T) -> Rect,
    point: Vec2,
    touch: f32,
) -> Option<&'a T> {
    things
        .clone()
        .filter(|thing| gap(rect(thing), point) <= touch)
        .min_by(|a, b| area(rect(a)).total_cmp(&area(rect(b))))
        .or_else(|| {
            things
                .filter(|thing| gap(rect(thing), point) <= NEAR)
                .min_by(|a, b| gap(rect(a), point).total_cmp(&gap(rect(b), point)))
        })
}

/// Where a primitive paints in its item's own units, text by the brain's width estimate.
fn extent(prim: &Prim) -> Rect {
    match prim {
        Prim::Rect { rect, .. } => *rect,
        Prim::Fill { points, .. } | Prim::Line { points, .. } => around(points),
        Prim::Text {
            origin,
            text,
            style,
            max_width,
            align,
            ..
        } => {
            let [width, height] = WideMeasure
                .measure(text.as_str(), *style, *max_width)
                .unwrap_or_default();
            let spare = max_width.map_or(0.0, |max| max - width);
            let left = match align {
                Align::Left => 0.0,
                Align::Center => spare / 2.0,
                Align::Right => spare,
            };
            Rect {
                origin: *origin + Vec2::new(left, 0.0),
                size: Vec2::new(width, height),
            }
        }
    }
}

fn around(points: &[Vec2]) -> Rect {
    points
        .iter()
        .map(|&origin| Rect {
            origin,
            size: Vec2::default(),
        })
        .reduce(Rect::union)
        .unwrap_or_default()
}

fn area(rect: Rect) -> f32 {
    rect.size.x * rect.size.y
}

fn apart(a: Vec2, b: Vec2) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// How far `point` is outside `rect`; zero inside it.
fn gap(rect: Rect, point: Vec2) -> f32 {
    let max = rect.max();
    apart(
        point,
        Vec2::new(
            point.x.clamp(rect.origin.x, max.x),
            point.y.clamp(rect.origin.y, max.y),
        ),
    )
}

/// Whether a colour is plainly `hue`; a washed-out one is no hue at all.
fn is(rgb: Rgb, hue: Hue) -> bool {
    let [_, r, g, b] = rgb.get().to_be_bytes().map(f32::from);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let span = max - min;
    if span < max * 0.35 || span < 24.0 {
        return false;
    }
    let turn = if r >= g && r >= b {
        (g - b) / span
    } else if g >= b {
        2.0 + (b - r) / span
    } else {
        4.0 + (r - g) / span
    };
    let degrees = (turn * 60.0).rem_euclid(360.0);
    match hue {
        Hue::Teal => (160.0..=200.0).contains(&degrees),
        Hue::Blue => (195.0..=248.0).contains(&degrees),
        Hue::Red => !(20.0..=340.0).contains(&degrees),
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// An id as written: unlike [`text`], ids tell capital letters apart.
fn id(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.trim().to_lowercase(),
        value => value.to_string(),
    }
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}

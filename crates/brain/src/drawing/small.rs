use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;

use kumochi_scene::layout::DEFAULT_CANVAS;
use kumochi_scene::limits::{MAX_STEP_OPS, MAX_STEPS};
use kumochi_scene::record::{Edge, Node, NodeShape, Others, Surface};
use kumochi_scene::text::{Bounded, Text};
use kumochi_scene::{Op, SceneEvent, SceneState, WireId};
use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::CallError;
use crate::dispatch::{DrawRecords, MAX_ARGS, validate_draw};

const MAX_ITEMS: usize = 32;

/// A local drawing refusal. Clash names are only formatted for the drawing model.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
pub enum SmallError {
    #[error("Invalid drawing fields.")]
    Invalid,
    #[error("Shapes beside links are not drawn, and some have words no link names.")]
    LooseBox(Vec<Value>),
    #[error(
        "Two marks of the same kind and size are on one spot, so one hides the other. Give each its own position, such as left and right, or top and bottom, and call draw again."
    )]
    SameSpot,
    #[error("Drawing arguments are too large.")]
    TooLarge,
    #[error("Nothing to draw.")]
    Empty,
    #[error(
        "Number stages in order from 1, and call draw again. A box that comes alone first is a link with `from` alone in stage 1."
    )]
    Stage,
    #[error("A redraw needs one current diagram and a nonempty list of links.")]
    Target,
    #[error("This drawing can't take additional boxes or links.")]
    AddTarget,
    #[error("This drawing has details the small form can't keep. It was left unchanged.")]
    Details,
    #[error("A redraw takes only one stage.")]
    RedrawStage,
    #[error("More than one box has that name.")]
    AmbiguousBox,
    #[error("More than one arrow has those endpoints.")]
    AmbiguousLink,
    #[error("These box names do not identify one diagram.")]
    AmbiguousTarget(Vec<Text>),
    #[error(
        "A box name matches an earlier drawing that cannot be changed. Offer a new drawing with different names, or reuse the names after the user dismisses the earlier drawing."
    )]
    EarlierDrawing,
    #[error("The diagram changed while this request was running.")]
    StaleTarget,
    #[error("Drawing is not ready.")]
    Busy,
    #[error("Redraw is not available.")]
    RedrawUnavailable,
    #[error(transparent)]
    Record(#[from] CallError),
}

impl std::fmt::Debug for SmallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl SmallError {
    pub(super) fn call_error(self) -> CallError {
        match self {
            Self::Record(error) => error,
            error => CallError::Small(Box::new(error)),
        }
    }

    pub(super) fn tool_text(&self) -> String {
        match self {
            Self::AmbiguousTarget(names) => {
                let names = serde_json::to_string(names).expect("box names are JSON strings");
                format!("These box names do not identify one diagram: {names}.")
            }
            Self::LooseBox(boxes) => format!(
                "Shapes beside links are not drawn, so a box would be lost. Add {} to links, leave out shapes, and call draw again.",
                Value::from(boxes.as_slice())
            ),
            _ => self.to_string(),
        }
    }
}

#[derive(Debug)]
pub(super) struct Expansion {
    pub(super) plan: Plan,
    pub(super) notes: Vec<&'static str>,
}

#[derive(Debug)]
pub(super) enum Plan {
    Draw(DrawRecords),
    #[cfg(test)]
    Replace(DrawRecords),
    Unchanged,
}

#[derive(Clone, Copy)]
enum Offer {
    CreateAdd,
    #[cfg(test)]
    Redraw,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    alt: Text,
    #[serde(default, deserialize_with = "present")]
    redraw: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    links: Option<Bounded<Link, MAX_STEP_OPS>>,
    #[serde(default, deserialize_with = "present")]
    shapes: Option<Box<RawValue>>,
}

type Shapes = Bounded<Shape, MAX_STEP_OPS>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    from: Text,
    #[serde(default, deserialize_with = "present")]
    to: Option<Text>,
    #[serde(default, deserialize_with = "present")]
    stage: Option<NonZeroUsize>,
}

impl Link {
    fn stage(&self) -> usize {
        self.stage.map_or(1, NonZeroUsize::get)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shape {
    kind: Kind,
    #[serde(default, deserialize_with = "present")]
    color: Option<Color>,
    #[serde(default)]
    position: Position,
    #[serde(default)]
    size: Size,
    #[serde(default, deserialize_with = "present")]
    text: Option<Text>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Circle,
    Square,
    Rectangle,
    Text,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Color {
    Blue,
    Red,
    Orange,
    Green,
    Purple,
    Teal,
    Accent,
    /// What a shape with no color gets, for a model that has to name one.
    Default,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Position {
    #[default]
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

impl Position {
    fn on(self, canvas: [f32; 2]) -> [f32; 2] {
        let [x, y] = canvas.map(|side| side / 2.);
        match self {
            Self::Center => [x, y],
            Self::Left => [x - 260., y],
            Self::Right => [x + 260., y],
            Self::Top => [x, y - 160.],
            Self::Bottom => [x, y + 160.],
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Size {
    Small,
    #[default]
    Normal,
    Large,
}

impl Size {
    fn units(self) -> (f32, f32) {
        match self {
            Self::Small => (72., 14.),
            Self::Normal => (150., 20.),
            Self::Large => (270., 32.),
        }
    }
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Default)]
struct Ids<'a> {
    taken: BTreeSet<&'a str>,
    next: usize,
}

impl Ids<'_> {
    fn fresh(&mut self) -> String {
        loop {
            self.next += 1;
            let id = format!("small-{}", self.next);
            if !self.taken.contains(id.as_str()) {
                return id;
            }
        }
    }
}

#[derive(Default)]
struct Graph<'a> {
    nodes: BTreeMap<&'a str, String>,
    edges: BTreeSet<(String, String)>,
    details: bool,
}

impl<'a> Graph<'a> {
    fn current(scene: &'a SceneState, ids: &mut Ids<'a>) -> Result<Self, SmallError> {
        if scene.header().surface != Surface::Overlay || scene.is_cleared() {
            return Err(SmallError::AddTarget);
        }
        ids.taken.extend(scene.reserved_ids().map(WireId::as_str));
        let mut graph = Self::default();
        for event in scene.recovery_log() {
            let SceneEvent::Step { revision, step } = event else {
                continue;
            };
            let kept = scene.step(revision - 1).is_some();
            if kept
                && step
                    .set
                    .iter()
                    .any(|change| scene.handle(&change.target).is_some())
            {
                return Err(SmallError::Details);
            }
            for op in &*step.put {
                if let Some(id) = authored_id(op) {
                    if !kept || scene.handle(id).is_none() {
                        continue;
                    }
                } else if !kept {
                    continue;
                }
                match op {
                    Op::Node(node) if node.parent.is_none() => {
                        graph.details |= !plain_node(node);
                        if graph
                            .nodes
                            .insert(node.label.as_str(), node.id.as_str().into())
                            .is_some()
                        {
                            return Err(SmallError::AmbiguousBox);
                        }
                    }
                    Op::Edge(edge) if edge.parent.is_none() => {
                        graph.details |= !plain_edge(edge);
                        if !graph
                            .edges
                            .insert((edge.from.as_str().into(), edge.to.as_str().into()))
                        {
                            return Err(SmallError::AmbiguousLink);
                        }
                    }
                    Op::Anim(anim) => graph.details |= scene.handle(&anim.target).is_some(),
                    Op::Mermaid(source) if scene.handle(&source.parent).is_none() => {}
                    _ => return Err(SmallError::Details),
                }
            }
        }
        if graph.nodes.is_empty() {
            return Err(SmallError::AddTarget);
        }
        Ok(graph)
    }

    fn covered_by(&self, links: &[Link]) -> bool {
        let mut names = BTreeSet::new();
        let mut pairs = BTreeSet::new();
        for link in links {
            let from = link.from.as_str();
            names.insert(from);
            if let Some(to) = link.to.as_ref().map(Text::as_str) {
                names.insert(to);
                if let Some((from, to)) = self.nodes.get(from).zip(self.nodes.get(to)) {
                    pairs.insert((from.as_str(), to.as_str()));
                }
            }
        }
        self.nodes.keys().all(|name| names.contains(name))
            && self
                .edges
                .iter()
                .all(|(from, to)| pairs.contains(&(from.as_str(), to.as_str())))
    }

    fn node(
        &mut self,
        label: &'a Text,
        put: &mut Vec<Value>,
        ids: &mut Ids<'_>,
    ) -> Result<String, SmallError> {
        let label = label.as_str();
        if label.is_empty() || label.trim() != label {
            return Err(SmallError::Invalid);
        }
        Ok(self
            .nodes
            .entry(label)
            .or_insert_with(|| {
                let id = ids.fresh();
                put.push(json!({"node":{"id":id,"label":label}}));
                id
            })
            .clone())
    }
}

fn authored_id(op: &Op) -> Option<&WireId> {
    Some(match op {
        Op::Line(line) | Op::Arrow(line) => &line.id,
        Op::Path(path) => &path.id,
        Op::Shape(shape) => &shape.id,
        Op::Text(text) => &text.id,
        Op::Callout(callout) => &callout.id,
        Op::Highlight(highlight) => &highlight.id,
        Op::Diagram(diagram) => &diagram.id,
        Op::Node(node) => &node.id,
        Op::Edge(edge) => &edge.id,
        Op::Table(table) => &table.id,
        Op::Row(row) => &row.id,
        Op::Chart(chart) => &chart.id,
        Op::Series(series) => &series.id,
        Op::View3d(view) => &view.id,
        Op::Solid(solid) => &solid.id,
        Op::Anim(_) | Op::Mermaid(_) => return None,
    })
}

fn plain_node(node: &Node) -> bool {
    matches!(
        node,
        Node {
            id: _,
            parent: None,
            delay: None,
            at_word: None,
            enter: None,
            dur: None,
            color: None,
            opacity: None,
            label: _,
            sub: None,
            shape: NodeShape::Box,
        }
    )
}

fn plain_edge(edge: &Edge) -> bool {
    matches!(
        edge,
        Edge {
            id: _,
            parent: None,
            delay: None,
            at_word: None,
            enter: None,
            dur: None,
            color: None,
            opacity: None,
            from: _,
            to: _,
            label: None,
            dash: false,
            flow: None,
        }
    )
}

#[cfg(test)]
pub(super) fn expand(
    raw: &[u8],
    new_name: &WireId,
    current: Option<&SceneState>,
) -> Result<Expansion, SmallError> {
    expand_inner(
        raw,
        new_name,
        |_| Ok(current),
        Offer::Redraw,
        SameSpot::Drawn,
    )
}

pub(super) struct Diagram<'a> {
    pub(super) state: &'a SceneState,
    pub(super) started_here: bool,
}

/// What becomes of marks that hide one another.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SameSpot {
    Refused,
    Drawn,
}

pub(super) fn create_or_add(
    raw: &[u8],
    new_name: &WireId,
    current: Result<Vec<Diagram<'_>>, SmallError>,
    same_spot: SameSpot,
) -> Result<Expansion, SmallError> {
    expand_inner(
        raw,
        new_name,
        |links| diagram_for(&current?, links),
        Offer::CreateAdd,
        same_spot,
    )
}

pub(super) fn screen_safe(raw: &[u8]) -> bool {
    arguments(raw, Offer::CreateAdd).is_ok_and(|args| {
        args.shapes
            .is_none_or(|shapes| read_shapes(&shapes).is_ok())
    })
}

fn read_shapes(raw: &RawValue) -> Result<Shapes, SmallError> {
    serde_json::from_str(raw.get()).map_err(|_| SmallError::Invalid)
}

fn arguments(raw: &[u8], offer: Offer) -> Result<Args, SmallError> {
    if raw.len() > MAX_ARGS {
        return Err(SmallError::TooLarge);
    }
    if raw.trim_ascii_start().first() != Some(&b'{') {
        return Err(SmallError::Invalid);
    }
    let args: Args = serde_json::from_slice(raw).map_err(|_| SmallError::Invalid)?;
    if args.alt.as_str().trim().is_empty() {
        return Err(SmallError::Invalid);
    }
    if matches!(offer, Offer::CreateAdd) && args.redraw.is_some() {
        return Err(SmallError::RedrawUnavailable);
    }
    Ok(args)
}

fn expand_inner<'a>(
    raw: &[u8],
    new_name: &WireId,
    target: impl FnOnce(&[Link]) -> Result<Option<&'a SceneState>, SmallError>,
    offer: Offer,
    same_spot: SameSpot,
) -> Result<Expansion, SmallError> {
    let Args {
        alt,
        redraw,
        links,
        shapes,
    } = arguments(raw, offer)?;
    let redraw = redraw == Some(true);
    let mut notes = Vec::new();
    let links = nonempty(links, "Ignored empty links.", &mut notes);
    // Links win over shapes, so a shape that doesn't read never refuses them.
    let shapes = match (shapes, &links) {
        (Some(raw), Some(links)) if serde_json::from_str::<[IgnoredAny; 0]>(raw.get()).is_err() => {
            let lost = read_shapes(&raw).map_or_else(|_| Vec::new(), |shapes| lost(&shapes, links));
            if links.len() + lost.len() > MAX_ITEMS {
                return Err(SmallError::TooLarge);
            }
            if !lost.is_empty() {
                return Err(SmallError::LooseBox(lost));
            }
            notes.push("Used links and skipped the shapes.");
            None
        }
        (raw, _) => nonempty(
            raw.map(|raw| read_shapes(&raw)).transpose()?,
            "Ignored empty shapes.",
            &mut notes,
        ),
    };
    let mut ids = Ids::default();
    let (stages, begin, replace) = match (links, shapes) {
        (Some(links), _) => {
            if links.len() > MAX_ITEMS {
                return Err(SmallError::TooLarge);
            }
            let chosen = target(&links)?;
            // An addition may go on with the numbers this answer's drawing began.
            let first = chosen
                .and_then(|_| links.iter().map(Link::stage).min())
                .unwrap_or(1);
            let (graph, begin, replace) =
                link_target(new_name, chosen, &alt, redraw.then_some(&*links), &mut ids)?;
            (link_stages(graph, &links, first, &mut ids)?, begin, replace)
        }
        (None, Some(shapes)) if !redraw => {
            if same_spot == SameSpot::Refused && share_a_spot(&shapes) {
                return Err(SmallError::SameSpot);
            }
            let mut begin = begin(new_name, &alt, Others::Keep);
            let canvas = leaning_canvas(&shapes);
            if let Some(size) = canvas {
                begin["size"] = json!(size);
            }
            let canvas = canvas.unwrap_or(DEFAULT_CANVAS);
            let put = shape_puts(&shapes, canvas, &mut ids, &mut notes)?;
            (vec![put], begin, false)
        }
        (None, Some(_)) => return Err(SmallError::Target),
        (None, None) => return Err(SmallError::Empty),
    };
    let mut records = vec![json!({"begin":begin})];
    for put in stages.into_iter().filter(|put| !put.is_empty()) {
        records.push(json!({"step":{"id":ids.fresh(),"put":put}}));
    }
    if records.len() == 1 {
        notes.push("Links already shown. Nothing changed.");
        return Ok(Expansion {
            plan: Plan::Unchanged,
            notes,
        });
    }
    records.push(json!({"end":{}}));
    let bytes = serde_json::to_vec(&json!({"records":records})).map_err(|_| SmallError::Invalid)?;
    if bytes.len() > MAX_ARGS {
        return Err(SmallError::TooLarge);
    }
    let records = validate_draw(&bytes)?.records;
    if replace {
        #[cfg(test)]
        return Ok(Expansion {
            plan: Plan::Replace(records),
            notes,
        });
        #[cfg(not(test))]
        return Err(SmallError::RedrawUnavailable);
    }
    Ok(Expansion {
        plan: Plan::Draw(records),
        notes,
    })
}

/// A link for each of the shapes' words that no link names, since skipping the shapes would lose them.
/// It's in the last link's stage, because one with no number is refused after a later stage.
fn lost(shapes: &[Shape], links: &[Link]) -> Vec<Value> {
    let stage = links.last().and_then(|link| link.stage);
    let mut lost: Vec<Value> = Vec::new();
    for words in shapes.iter().filter_map(|shape| shape.text.as_ref()) {
        let words = words.as_str().trim();
        let names = |name: &Text| name.as_str() == words;
        let linked = |link: &Link| names(&link.from) || link.to.as_ref().is_some_and(names);
        if words.is_empty() || links.iter().any(linked) {
            continue;
        }
        let link = match stage {
            Some(stage) => json!({"from":words,"stage":stage}),
            None => json!({"from":words}),
        };
        if !lost.contains(&link) {
            lost.push(link);
        }
    }
    lost
}

/// The canvas for marks that lean to one side, which fitting them alone would center. Where they're all
/// in the middle one way, it only holds the largest that way, so they're drawn as large as they can be.
fn leaning_canvas(shapes: &[Shape]) -> Option<[f32; 2]> {
    use Position::{Bottom, Left, Right, Top};
    let [left, right, top, bottom] =
        [Left, Right, Top, Bottom].map(|at| shapes.iter().any(|shape| shape.position == at));
    let largest = shapes.iter().map(|shape| shape.size.units().0);
    let held = largest.fold(0., f32::max) + 48.;
    let [width, height] = DEFAULT_CANVAS;
    (left != right || top != bottom).then_some([
        if left || right { width } else { held },
        if top || bottom { height } else { held },
    ])
}

/// Whether two marks, words aside, have one position, kind and size, so one hides the other.
fn share_a_spot(shapes: &[Shape]) -> bool {
    let mut taken = BTreeSet::new();
    let mut marks = shapes.iter().filter(|shape| shape.kind != Kind::Text);
    marks.any(|mark| !taken.insert((mark.position, mark.kind, mark.size)))
}

fn begin(name: &WireId, alt: &Text, others: Others) -> Value {
    json!({"v":1,"scene":name,"surface":"overlay","alt":alt,"others":others})
}

fn diagram_for<'a>(
    diagrams: &[Diagram<'a>],
    links: &[Link],
) -> Result<Option<&'a SceneState>, SmallError> {
    let names: Vec<_> = diagrams
        .iter()
        .map(|diagram| box_names(diagram.state))
        .collect();
    let known: BTreeMap<_, _> = links
        .iter()
        .flat_map(|link| std::iter::once(&link.from).chain(link.to.as_ref()))
        .map(|name| (name.as_str(), name))
        .filter(|(name, _)| names.iter().any(|boxes| boxes.contains(name)))
        .collect();

    if known.is_empty() {
        let mut eligible = diagrams.iter().filter(|diagram| diagram.started_here);
        return Ok(match (eligible.next(), eligible.next(), links) {
            (Some(only), None, [link]) if link.to.is_none() => Some(only.state),
            _ => None,
        });
    }
    let mut matches = diagrams.iter().zip(&names).filter(|(diagram, boxes)| {
        diagram.started_here && known.keys().all(|name| boxes.contains(name))
    });
    match (matches.next(), matches.next()) {
        (Some((diagram, _)), None) => Ok(Some(diagram.state)),
        (None, _)
            if diagrams.iter().zip(&names).any(|(diagram, boxes)| {
                !diagram.started_here && known.keys().any(|name| boxes.contains(name))
            }) =>
        {
            Err(SmallError::EarlierDrawing)
        }
        _ => Err(SmallError::AmbiguousTarget(
            known.into_values().cloned().collect(),
        )),
    }
}

fn box_names(scene: &SceneState) -> BTreeSet<&str> {
    let mut boxes = BTreeMap::new();
    for event in scene.recovery_log() {
        if let SceneEvent::Step { revision, step } = event
            && scene.step(revision - 1).is_some()
        {
            boxes.extend(step.put.iter().filter_map(|op| match op {
                Op::Node(node) if node.parent.is_none() && scene.handle(&node.id).is_some() => {
                    Some((&node.id, node.label.as_str()))
                }
                _ => None,
            }));
            for change in &*step.set {
                if let (Some(name), Some(label)) = (boxes.get_mut(&change.target), &change.label) {
                    *name = label.as_str();
                }
            }
        }
    }
    boxes.into_values().collect()
}

fn link_target<'a>(
    new_name: &WireId,
    current: Option<&'a SceneState>,
    alt: &Text,
    redraw: Option<&[Link]>,
    ids: &mut Ids<'a>,
) -> Result<(Graph<'a>, Value, bool), SmallError> {
    let Some(current) = current else {
        return if redraw.is_some() {
            Err(SmallError::Target)
        } else {
            Ok((Graph::default(), begin(new_name, alt, Others::Keep), false))
        };
    };
    let graph = Graph::current(current, ids).map_err(|error| match (redraw, error) {
        (Some(_), SmallError::AddTarget) => SmallError::Target,
        (None, SmallError::Details) => SmallError::AddTarget,
        (_, error) => error,
    })?;
    if let Some(links) = redraw {
        if links.iter().any(|link| link.stage() != 1) {
            return Err(SmallError::RedrawStage);
        }
        if !graph.covered_by(links) {
            if graph.details {
                return Err(SmallError::Details);
            }
            if *new_name == current.header().scene {
                return Err(SmallError::Target);
            }
            *ids = Ids::default();
            return Ok((Graph::default(), begin(new_name, alt, Others::Keep), true));
        }
    }
    Ok((graph, json!(current.header()), false))
}

fn nonempty<T, const N: usize>(
    list: Option<Bounded<T, N>>,
    note: &'static str,
    notes: &mut Vec<&'static str>,
) -> Option<Bounded<T, N>> {
    list.filter(|list| {
        if list.is_empty() {
            notes.push(note);
        }
        !list.is_empty()
    })
}

fn link_stages<'a>(
    mut graph: Graph<'a>,
    links: &'a [Link],
    first: usize,
    ids: &mut Ids<'_>,
) -> Result<Vec<Vec<Value>>, SmallError> {
    let mut later = links.iter().skip_while(|link| link.stage() == 1);
    if later.any(|link| link.stage.is_none()) {
        return Err(SmallError::Stage);
    }
    let mut links: Vec<_> = links.iter().collect();
    links.sort_by_key(|link| link.stage());
    let mut stages = Vec::new();
    for link in links {
        let at = link.stage().checked_sub(first).ok_or(SmallError::Stage)?;
        if at == stages.len() && at < MAX_STEPS {
            stages.push(Vec::new());
        } else if at + 1 != stages.len() {
            return Err(SmallError::Stage);
        }
        let put = &mut stages[at];
        let from = graph.node(&link.from, put, ids)?;
        if let Some(to) = &link.to {
            let to = graph.node(to, put, ids)?;
            if graph.edges.insert((from.clone(), to.clone())) {
                put.push(json!({"edge":{"id":ids.fresh(),"from":from,"to":to}}));
            }
        }
    }
    Ok(stages)
}

fn shape_puts(
    shapes: &[Shape],
    canvas: [f32; 2],
    ids: &mut Ids<'_>,
    notes: &mut Vec<&'static str>,
) -> Result<Vec<Value>, SmallError> {
    let mut labels = BTreeMap::new();
    for shape in shapes.iter().filter(|shape| shape.kind != Kind::Text) {
        if let Some(label) = shape
            .text
            .as_ref()
            .filter(|text| !text.as_str().trim().is_empty())
        {
            *labels.entry((shape.position, label.as_str())).or_insert(0) += 1;
        }
    }
    let mut put = Vec::with_capacity(shapes.len());
    for shape in shapes {
        let text = shape.text.as_ref().map(Text::as_str);
        if shape.kind == Kind::Text {
            let text = text
                .filter(|text| !text.trim().is_empty())
                .ok_or(SmallError::Invalid)?;
            if labels.get(&(shape.position, text)) == Some(&1) {
                continue;
            }
        }
        if put.len() == MAX_ITEMS {
            return Err(SmallError::TooLarge);
        }
        let id = ids.fresh();
        let [x, y] = shape.position.on(canvas);
        let (width, font) = shape.size.units();
        let (kind, mut body) = match shape.kind {
            Kind::Text => ("text", json!({"id":id,"at":[x,y],"text":text,"size":font})),
            Kind::Circle => (
                "shape",
                json!({"id":id,"kind":"circle","at":[x,y],"r":width/2.,"label":text}),
            ),
            Kind::Square | Kind::Rectangle => {
                let height = if shape.kind == Kind::Square {
                    width
                } else {
                    width / 2.
                };
                (
                    "shape",
                    json!({"id":id,"kind":"rect","box":[x-width/2.,y-height/2.,width,height],"label":text}),
                )
            }
        };
        if let Some(color) = shape.color.filter(|color| !matches!(color, Color::Default)) {
            body["color"] = json!(color);
        }
        put.push(json!({(kind):body}));
    }
    if put.len() < shapes.len() {
        notes.push("Merged repeated label.");
    }
    Ok(put)
}

#[cfg(test)]
mod tests;

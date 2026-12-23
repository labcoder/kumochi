//! The mesh build: one geometry's primitives, from one or more build input batches in order,
//! into vertex and index buffers reserved once for the format's global caps, tessellated with
//! main's lyon settings. A vertex carries its distance along its stroke's source points, so
//! reveal and dashes change per frame without a rebuild.

mod hold_mask;
pub(crate) use hold_mask::HoldMesh;

use std::{fmt, ops::Range};

use lyon::{
    math::{Point, point},
    path::{ControlPointId, EndpointId, IdEvent, PositionStore},
    tessellation::{
        FillGeometryBuilder, FillTessellator, FillVertex, GeometryBuilder, GeometryBuilderError,
        LineCap, LineJoin, StrokeGeometryBuilder, StrokeOptions, StrokeTessellator, StrokeVertex,
        TessellationResult, VertexId, VertexSource,
    },
};

use super::{
    BuildInput, Card, Color, Cursor, Failure, GeometryId, Part, Record, Shape, index, push,
};
use crate::limits::{
    BACKING_CARDS, BACKING_INDICES, BACKING_PIECES, BACKING_POINTS, BACKING_VERTICES, HALO,
    INPUT_OBJECTS, INPUT_PRIMS, MESH_INDICES, MESH_PIECES, MESH_VERTICES, MITER_LIMIT,
    ROUND_POINTS, ROUND_WIDTH, STROKE_CAP, STROKE_JOIN, TOLERANCE, rounded_point, tessellate_fill,
};

/// A hold's line, as the shell's sampler and the brain paint it: its white edge at its width,
/// then its pink core at the core's share of it. The stage names no shell-core, so a test pins
/// these to its `voice::line`.
pub(crate) const HOLD_LINE: [(u32, f32); 2] = [(0x00FF_FFFF, 1.0), (0x00FF_1493, 0.6)];

/// The width of the line inside a backing card's edge, in stage logical pixels.
const BACKING_LINE: f32 = 1.0;

/// One mesh vertex in primitive space. The picture pipeline interpolates `along`, `reveal`
/// and `weight` across a triangle and reads `skip` flat from the first index. The separate
/// hold mask interpolates `along`, `skip` and `reveal`.
#[derive(Clone, Copy, PartialEq)]
pub struct Vertex {
    /// Position.
    pub at: [f32; 2],
    /// Distance along its stroke's kept points in primitive units; 0 off a stroke. A stroke
    /// pixel's source distance, which dashes and reveal walk, is this interpolated plus
    /// `skip` of its triangle's first vertex. In the hold mask this is the signed cap
    /// offset along the segment, 0 on the strip between its endpoints.
    pub along: f32,
    /// Source length that lyon's merges dropped before this vertex's point, read flat: a stroke
    /// triangle's first index is the vertex at its earliest point. 0 off a picture stroke.
    /// In the hold mask this is the signed lateral offset from the segment's axis.
    pub skip: f32,
    /// In a picture, a border's place in its reveal, 0 to 1, times [`Vertex::weight`];
    /// 0 elsewhere. A picture stroke pixel's reveal is its source distance over
    /// its piece's `length`.
    /// In the hold mask this is the endpoint birth in milliseconds, constant over each
    /// cap and interpolated between the two births on the strip.
    pub reveal: f32,
    /// What a border's interpolated reveal is compared through: 1, except on a band's inner
    /// edge, where it is that edge's length over the outer edge's, so the cut stays straight.
    pub weight: f32,
    /// Its piece, for paint.
    pub piece: u32,
}

/// Positions are drawing content: nothing.
impl fmt::Debug for Vertex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Vertex")
    }
}

/// One painted part of a primitive: a rect has up to two, a fill one, a line one or two.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    /// Its prepared paint.
    pub color: Color,
    /// Painted in dashes.
    pub dashed: bool,
    /// Drawn in by the record's reveal: strokes and borders.
    pub revealed: bool,
    /// A picture stroke's source length, which its reveal divides, or a hold mask layer's
    /// capsule radius. 0 for other pieces.
    pub length: f32,
    /// The return leg of a closed line of two points, drawn over its outward leg: skip it when
    /// the line is drawn whole and undashed, as main draws that leg once.
    pub retrace: bool,
    /// Ink or a backing whose own colour a track fades but doesn't replace.
    pub layer: Layer,
}

/// What a piece paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// The drawing's own ink.
    Ink,
    /// The halo under ink with no backing.
    Halo,
    /// The surface backing under a late label.
    Plate,
}

/// How a stroke's joins and ends are drawn: the scene's, or a hold's pointer path's round ones.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ends {
    Scene,
    Round,
}

/// The caps one mesh reserves and refuses past: a picture's whole geometry, or the backing
/// cards' few small fills.
#[derive(Clone, Copy)]
struct Caps {
    vertices: usize,
    indices: usize,
    pieces: usize,
    /// Primitive headers; the range tables reserve one more for the end.
    prims: usize,
    objects: usize,
}

impl Caps {
    const PICTURE: Self = Self {
        vertices: MESH_VERTICES,
        indices: MESH_INDICES,
        pieces: MESH_PIECES,
        prims: INPUT_PRIMS,
        objects: INPUT_OBJECTS,
    };
    const CARDS: Self = Self {
        vertices: BACKING_VERTICES,
        indices: BACKING_INDICES,
        pieces: BACKING_PIECES,
        prims: 0,
        objects: 0,
    };
}

/// One geometry's mesh, built into buffers reserved once and reused for the next geometry.
pub struct Mesh {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    pieces: Vec<Piece>,
    /// The first index of each primitive, then the end.
    starts: Vec<u32>,
    /// The first primitive of each object.
    objects: Vec<u32>,
    /// How many indices from each primitive's first index are its halo; 0 when it has none.
    /// An object's halos are built under its first primitive of the part.
    halos: Vec<u32>,
    /// The geometry being built and where its next batch starts; none once its last is in.
    building: Option<(GeometryId, Option<Cursor>)>,
    /// The geometry its last finished build holds.
    built: Option<GeometryId>,
    /// What this mesh reserves and refuses past.
    caps: Caps,
    fill: FillTessellator,
    stroke: StrokeTessellator,
}

impl Mesh {
    /// Bytes a picture mesh's buffers reserve, boxed; lyon's own working memory is
    /// `TESSELLATOR_BYTES`.
    pub const BYTES: usize = Self::bytes(Caps::PICTURE);

    /// Bytes the backing cards' mesh reserves: one card set, no range tables.
    pub const CARDS_BYTES: usize = Self::bytes(Caps::CARDS);

    const fn bytes(caps: Caps) -> usize {
        size_of::<Self>()
            + caps.vertices * size_of::<Vertex>()
            + caps.indices * size_of::<u32>()
            + caps.pieces * size_of::<Piece>()
            + if caps.prims > 0 {
                (caps.prims + 1) * size_of::<u32>() + caps.prims * size_of::<u32>()
            } else {
                0
            }
            + caps.objects * size_of::<u32>()
    }

    /// Reserves every buffer at a picture's cap.
    pub fn new() -> Self {
        let mut mesh = Self::caps(Caps::PICTURE);
        mesh.reserve();
        mesh
    }

    /// Reserves only the backing cards' cap: what `hold_backing` builds, and nothing of a
    /// picture's geometry or range tables.
    pub(crate) fn cards() -> Self {
        let mut mesh = Self::caps(Caps::CARDS);
        mesh.reserve();
        mesh
    }

    /// A mesh holding nothing, not even its reservations or lyon's working memory.
    fn caps(caps: Caps) -> Self {
        Self {
            vertices: Vec::new(),
            indices: Vec::new(),
            pieces: Vec::new(),
            starts: Vec::new(),
            objects: Vec::new(),
            halos: Vec::new(),
            building: None,
            built: None,
            caps,
            fill: FillTessellator::new(),
            stroke: StrokeTessellator::new(),
        }
    }

    /// Reserves every buffer at its cap again after [`Mesh::release`]; a reserved mesh is left
    /// as it is.
    pub fn reserve(&mut self) {
        fn at_cap<T>(buffer: &mut Vec<T>, cap: usize) {
            buffer.reserve_exact(cap.saturating_sub(buffer.len()));
        }
        at_cap(&mut self.vertices, self.caps.vertices);
        at_cap(&mut self.indices, self.caps.indices);
        at_cap(&mut self.pieces, self.caps.pieces);
        if self.caps.prims > 0 {
            at_cap(&mut self.starts, self.caps.prims + 1);
            at_cap(&mut self.halos, self.caps.prims);
        }
        at_cap(&mut self.objects, self.caps.objects);
    }

    /// Gives back every buffer, its build and lyon's working memory, for a stage with no host.
    pub fn release(&mut self) {
        *self = Self::caps(self.caps);
    }

    /// Starts building the geometry `id` in place of whatever this mesh held.
    pub fn begin(&mut self, id: GeometryId) {
        self.vertices.clear();
        self.indices.clear();
        self.pieces.clear();
        self.starts.clear();
        self.objects.clear();
        self.halos.clear();
        self.building = Some((id, Some(Cursor::START)));
        self.built = None;
    }

    /// Builds the part of the geometry being built that `input` holds. The batch isn't wiped
    /// here: that is its owner's, on every path.
    ///
    /// # Errors
    /// [`Failure::Order`] when `input` holds no part of that geometry or not the next one;
    /// [`Failure::Build`] when lyon refuses a primitive or the mesh would pass its reservation.
    /// The mesh is then as it was before this batch.
    pub fn extend(&mut self, input: &BuildInput) -> Result<(), Failure> {
        let (id, _) = self.building.ok_or(Failure::Order)?;
        let part = input.part(id).ok_or(Failure::Order)?;
        self.extend_part(input, (id, part))
    }

    pub(super) fn extend_part(
        &mut self,
        input: &BuildInput,
        (id, part): (GeometryId, Part<'_>),
    ) -> Result<(), Failure> {
        if self.building != Some((id, Some(part.from))) {
            return Err(Failure::Order);
        }
        let mark = [
            self.vertices.len(),
            self.indices.len(),
            self.pieces.len(),
            self.starts.len(),
            self.objects.len(),
            self.halos.len(),
        ];
        let built = self.part(input, part);
        if built.is_err() {
            self.vertices.truncate(mark[0]);
            self.indices.truncate(mark[1]);
            self.pieces.truncate(mark[2]);
            self.starts.truncate(mark[3]);
            self.objects.truncate(mark[4]);
            self.halos.truncate(mark[5]);
            return built;
        }
        self.building = Some((id, part.to));
        Ok(())
    }

    /// Ends the build once its last batch is in.
    ///
    /// # Errors
    /// [`Failure::Order`] when no build is open or a batch is still to come; the mesh is then
    /// as it was.
    pub fn finish(&mut self) -> Result<(), Failure> {
        let Some((id, None)) = self.building else {
            return Err(Failure::Order);
        };
        push(
            &mut self.starts,
            self.caps.prims + 1,
            index(self.indices.len())?,
        )?;
        self.building = None;
        self.built = Some(id);
        Ok(())
    }

    /// The geometry its last finished build holds; none before one finishes and from the next
    /// `begin` on.
    pub fn geometry(&self) -> Option<GeometryId> {
        self.built
    }

    /// Drops the build in progress, so no continuation of it is taken until a part from its first
    /// primitive begins it again. A finished build stays.
    pub fn cancel(&mut self) {
        self.building = None;
    }

    /// Whether a build is open, its next batch still to come.
    pub(crate) fn building(&self) -> bool {
        self.building.is_some()
    }

    /// Builds the backing cards over `cards` in place of whatever this mesh held, for the
    /// backing's own slot: no geometry is finished, so none uploads. Answers each card's index
    /// range, in order, for a draw a card.
    ///
    /// # Errors
    /// [`Failure::Build`] past the mesh's caps.
    pub(crate) fn hold_backing(
        &mut self,
        cards: impl Iterator<Item = Card>,
    ) -> Result<[Option<(u32, u32)>; BACKING_CARDS], Failure> {
        self.begin(GeometryId(u64::MAX));
        self.cancel();
        let mut ranges = [None; BACKING_CARDS];
        for (card, range) in cards.zip(ranges.iter_mut()) {
            let [x, y, width, height] = card.rect;
            if ![x, y, width, height, card.radius]
                .iter()
                .all(|value| value.is_finite())
            {
                continue;
            }
            let (width, height) = (width.max(0.0), height.max(0.0));
            let radius = card.radius.max(0.0).min(width.min(height) * 0.5);
            // The card carries the scene's count for its radius; the clamp can only need fewer,
            // and the reserved set bounds what one card may take.
            let segments = card
                .segments
                .min(u32::try_from(BACKING_POINTS / 4).unwrap_or(u32::MAX) - 1);
            let rounded = Rounded {
                rect: [x, y, width, height],
                radius,
                segments,
            };
            let first = index(self.indices.len())?;
            self.fill(rounded.points(), card.color, Layer::Ink)?;
            let inset = BACKING_LINE.min(width.min(height) * 0.5);
            if inset > 0.0 {
                let inner = Rounded {
                    rect: [
                        x + inset,
                        y + inset,
                        width - inset * 2.0,
                        height - inset * 2.0,
                    ],
                    radius: (radius - inset).max(0.0),
                    segments,
                };
                self.card_line(rounded, inner, card.line)?;
            }
            let count = index(self.indices.len())? - first;
            *range = Some((first, count));
        }
        Ok(ranges)
    }

    /// A backing card's line between `outer` and `inner`. It is whole from its first frame, so
    /// neighbouring edges share vertices, where a border that draws on needs [`Mesh::ring`].
    fn card_line(&mut self, outer: Rounded, inner: Rounded, color: Color) -> Result<(), Failure> {
        let piece = self.piece(Piece {
            color,
            dashed: false,
            revealed: false,
            length: 0.0,
            retrace: false,
            layer: Layer::Ink,
        })?;
        let points = outer.len();
        if self.vertices.len() + 2 * points > self.caps.vertices
            || self.indices.len() + 6 * points > self.caps.indices
        {
            return Err(Failure::Build);
        }
        let base = index(self.vertices.len())?;
        let count = index(points)?;
        for at in 0..points {
            self.vertices
                .extend([outer.at(at), inner.at(at)].map(|at| Vertex {
                    at,
                    along: 0.0,
                    skip: 0.0,
                    reveal: 0.0,
                    weight: 1.0,
                    piece,
                }));
        }
        for at in 0..count {
            let [a, b] = [at, (at + 1) % count].map(|at| base + 2 * at);
            self.indices.extend([a, b, b + 1, a, b + 1, a + 1]);
        }
        Ok(())
    }

    /// Builds a hold's line over `points` at `width` in place of whatever this mesh held, for
    /// the line's own slot: no geometry is finished, so none uploads.
    ///
    /// # Errors
    /// [`Failure::Build`] past [`ROUND_POINTS`] or [`ROUND_WIDTH`], or past the mesh's caps.
    pub(crate) fn hold_line(&mut self, points: &[[f32; 2]], width: f32) -> Result<(), Failure> {
        self.begin(GeometryId(u64::MAX));
        self.cancel();
        let line = Polyline {
            points,
            closed: false,
        };
        HOLD_LINE.iter().try_for_each(|&(rgb, share)| {
            let piece = stroke(Color { rgb, opacity: 1.0 }, Layer::Ink);
            self.line(line, width * share, Ends::Round, piece)
        })
    }

    /// Every vertex, in primitive space.
    pub fn vertices(&self) -> &[Vertex] {
        &self.vertices
    }

    /// Triangle corners, three per triangle.
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// The pieces vertices name.
    pub fn pieces(&self) -> &[Piece] {
        &self.pieces
    }

    /// The indices a record draws, if it names primitives of one object of this mesh.
    pub fn range(&self, record: &Record) -> Option<Range<u32>> {
        range(&self.starts, &self.objects, record)
    }

    /// Each primitive's first index then the end, each object's first primitive, and how many
    /// indices from each primitive's first are its halo.
    pub(super) fn tables(&self) -> (&[u32], &[u32], &[u32]) {
        (&self.starts, &self.objects, &self.halos)
    }

    fn part(&mut self, input: &BuildInput, part: Part<'_>) -> Result<(), Failure> {
        for (n, object) in part.objects.iter().enumerate() {
            if n > 0 || part.from.prim == 0 {
                push(
                    &mut self.objects,
                    self.caps.objects,
                    index(self.starts.len())?,
                )?;
            }
            let shapes = input.shapes(object).ok_or(Failure::Build)?;
            for (at, shape) in shapes.iter().enumerate() {
                push(
                    &mut self.starts,
                    self.caps.prims,
                    index(self.indices.len())?,
                )?;
                // An object's halos all go under its first primitive, so none covers its ink.
                // The draw issues every halo before any ink, so a later object's halo stays
                // under an earlier object's ink too, across batches as well.
                let first = index(self.indices.len())?;
                if let Some(halo) = part.halo.filter(|_| at == 0) {
                    for shape in shapes {
                        self.halo(input, *shape, halo)?;
                    }
                }
                let count = index(self.indices.len())? - first;
                push(&mut self.halos, self.caps.prims, count)?;
                self.shape(input, *shape)?;
            }
        }
        Ok(())
    }

    /// The halo under `shape`'s border or stroke, if its part bands or strokes it.
    fn halo(&mut self, input: &BuildInput, shape: Shape, halo: Color) -> Result<(), Failure> {
        match shape {
            Shape::Rect {
                rect,
                radius,
                segments,
                border: Some((_, width, true)),
                ..
            } => {
                let [x, y, w, h] = rect;
                if width.min(w.min(h) / 2.0) <= 0.0 {
                    return Ok(());
                }
                let inset = (width + HALO).min(w.min(h) / 2.0);
                let grown = Rounded {
                    rect: [x - HALO, y - HALO, w + HALO * 2.0, h + HALO * 2.0],
                    radius: if segments == 0 { radius } else { radius + HALO },
                    segments,
                };
                let inner = Rounded {
                    rect: [x + inset, y + inset, w - inset * 2.0, h - inset * 2.0],
                    radius: (radius - inset).max(0.0),
                    segments,
                };
                self.ring(grown, inner, halo, Layer::Halo)
            }
            Shape::Line {
                points,
                closed,
                width,
                dashed,
                round: false,
                halo: true,
                ..
            } => {
                let points = input.points(points).ok_or(Failure::Build)?;
                let piece = Piece {
                    dashed,
                    ..stroke(halo, Layer::Halo)
                };
                self.line(
                    Polyline { points, closed },
                    width + HALO * 2.0,
                    Ends::Scene,
                    piece,
                )
            }
            _ => Ok(()),
        }
    }

    fn shape(&mut self, input: &BuildInput, shape: Shape) -> Result<(), Failure> {
        match shape {
            Shape::Rect {
                rect,
                radius,
                segments,
                fill,
                border,
            } => {
                let outer = Rounded {
                    rect,
                    radius,
                    segments,
                };
                if let Some((color, layer)) = fill {
                    self.fill(outer.points(), color, layer)?;
                }
                if let Some((color, width, _)) = border {
                    let [x, y, w, h] = rect;
                    let width = width.min(w.min(h) / 2.0);
                    if width > 0.0 {
                        let inner = Rounded {
                            rect: [x + width, y + width, w - width * 2.0, h - width * 2.0],
                            radius: (radius - width).max(0.0),
                            segments,
                        };
                        self.ring(outer, inner, color, Layer::Ink)?;
                    }
                }
                Ok(())
            }
            Shape::Fill { points, color } => {
                let points = input.points(points).ok_or(Failure::Build)?;
                self.fill(points.iter().copied(), color, Layer::Ink)
            }
            Shape::Line {
                points,
                closed,
                color,
                width,
                dashed,
                round,
                ..
            } => {
                let points = input.points(points).ok_or(Failure::Build)?;
                let ends = if round { Ends::Round } else { Ends::Scene };
                self.line(
                    Polyline { points, closed },
                    width,
                    ends,
                    Piece {
                        dashed,
                        ..stroke(color, Layer::Ink)
                    },
                )
            }
            Shape::Text { .. } => Ok(()),
        }
    }

    /// Strokes `line` with `piece`, its length set from the line's.
    ///
    /// # Errors
    /// [`Failure::Build`] for round ends past [`ROUND_POINTS`] or [`ROUND_WIDTH`], or past the
    /// mesh's caps.
    fn line(
        &mut self,
        line: Polyline<'_>,
        width: f32,
        ends: Ends,
        piece: Piece,
    ) -> Result<(), Failure> {
        let points = line.points;
        let round = ends == Ends::Round;
        if round && (points.len() > ROUND_POINTS || !(0.0..=ROUND_WIDTH).contains(&width)) {
            return Err(Failure::Build);
        }
        let (join, cap) = if round {
            (LineJoin::Round, LineCap::Round)
        } else {
            (STROKE_JOIN, STROKE_CAP)
        };
        // shortcut: a reveal's moving end bends through a join's miter, not main's butt
        // cut (render.md); emit our own joins when that difference has to go.
        let options = StrokeOptions::default()
            .with_line_width(width)
            .with_line_join(join)
            .with_line_cap(cap)
            .with_miter_limit(MITER_LIMIT)
            .with_tolerance(TOLERANCE);
        let Some((mut walk, turn)) = Walk::new(line, width) else {
            // The brain paints each pair: two points lyon merges still paint a disc.
            return if round && points.len() > 1 {
                self.disc(line, &options, piece.color)
            } else {
                Ok(())
            };
        };
        let piece = Piece {
            length: narrow(walk.total),
            ..piece
        };
        let ends = index(points.len())?;
        let out = self.piece(piece)?;
        self.stroke(walk.events(0..ends), line, &options, out, &mut walk)?;
        let Some(turn) = turn else {
            return Ok(());
        };
        let back = self.piece(Piece {
            retrace: true,
            ..piece
        })?;
        self.stroke(
            walk.events([index(turn)?, ends].into_iter()),
            line,
            &options,
            back,
            &mut walk,
        )
    }

    fn stroke(
        &mut self,
        events: impl IntoIterator<Item = IdEvent>,
        line: Polyline<'_>,
        options: &StrokeOptions,
        piece: u32,
        walk: &mut Walk<'_>,
    ) -> Result<(), Failure> {
        let mut sink = Sink::new(
            &mut self.vertices,
            &mut self.indices,
            self.caps,
            piece,
            Some(walk),
        );
        let result = self
            .stroke
            .tessellate_with_ids(events, &line, None, options, &mut sink);
        finished(&result, &sink)
    }

    /// A round line whose points all merge into its first: lyon caps the empty segment it
    /// leaves round on every side, drawn whole.
    fn disc(
        &mut self,
        line: Polyline<'_>,
        options: &StrokeOptions,
        color: Color,
    ) -> Result<(), Failure> {
        let piece = self.piece(Piece {
            color,
            dashed: false,
            revealed: false,
            length: 0.0,
            retrace: false,
            layer: Layer::Ink,
        })?;
        let last = EndpointId(index(line.points.len())?.saturating_sub(1));
        let events = [
            IdEvent::Begin { at: EndpointId(0) },
            IdEvent::Line {
                from: EndpointId(0),
                to: last,
            },
            IdEvent::End {
                last,
                first: EndpointId(0),
                close: false,
            },
        ];
        let mut sink = Sink::new(
            &mut self.vertices,
            &mut self.indices,
            self.caps,
            piece,
            None,
        );
        let result = self
            .stroke
            .tessellate_with_ids(events, &line, None, options, &mut sink);
        finished(&result, &sink)
    }

    fn piece(&mut self, piece: Piece) -> Result<u32, Failure> {
        let id = index(self.pieces.len())?;
        push(&mut self.pieces, self.caps.pieces, piece)?;
        Ok(id)
    }

    /// A polygon filled nonzero through the one fill the scene's charge counts.
    fn fill(
        &mut self,
        points: impl Iterator<Item = [f32; 2]> + Clone,
        color: Color,
        layer: Layer,
    ) -> Result<(), Failure> {
        let piece = self.piece(Piece {
            color,
            dashed: false,
            revealed: false,
            length: 0.0,
            retrace: false,
            layer,
        })?;
        let mut sink = Sink::new(
            &mut self.vertices,
            &mut self.indices,
            self.caps,
            piece,
            None,
        );
        let result = tessellate_fill(&mut self.fill, points, &mut sink);
        finished(&result, &sink)
    }

    /// The band between a rect's outline and its inset, a quad of its own per outline edge,
    /// revealed along the outer outline from the right end of the top edge as main's border
    /// sector is: its cut joins the same fraction of the outer and the inner edge. The inner
    /// edge is parallel to the outer one, so that fraction is a ratio of two quantities linear
    /// across the quad, carried as `reveal` and `weight`; a corner the inset collapses has an
    /// inner edge of length 0 and weight 0, and every cut there meets at the inner corner.
    fn ring(
        &mut self,
        outer: Rounded,
        inner: Rounded,
        color: Color,
        layer: Layer,
    ) -> Result<(), Failure> {
        let piece = self.piece(Piece {
            color,
            dashed: false,
            revealed: true,
            length: 0.0,
            retrace: false,
            layer,
        })?;
        let points = outer.len();
        if self.vertices.len() + 4 * points > self.caps.vertices
            || self.indices.len() + 6 * points > self.caps.indices
        {
            return Err(Failure::Build);
        }
        let edge = |at: usize| length(outer.at(at), outer.at((at + 1) % points));
        let total: f64 = (0..points).map(edge).sum();
        let mut along = 0.0;
        for at in 0..points {
            let next = (at + 1) % points;
            let span = edge(at);
            let [a, b, c, d] = [outer.at(at), outer.at(next), inner.at(at), inner.at(next)];
            let outward = [b[0] - a[0], b[1] - a[1]];
            let square = outward[0] * outward[0] + outward[1] * outward[1];
            if span <= 0.0 || square <= 0.0 {
                continue;
            }
            let weight =
                ((outward[0] * (d[0] - c[0]) + outward[1] * (d[1] - c[1])) / square).max(0.0);
            let [start, end] = [along, along + span].map(|at| narrow(at / total));
            let base = index(self.vertices.len())?;
            for (corner, reveal, weight) in [
                (a, start, 1.0),
                (b, end, 1.0),
                (d, end * weight, weight),
                (c, start * weight, weight),
            ] {
                self.vertices.push(Vertex {
                    at: corner,
                    along: 0.0,
                    skip: 0.0,
                    reveal,
                    weight,
                    piece,
                });
            }
            self.indices
                .extend([0, 1, 2, 0, 2, 3].map(|corner| base + corner));
            along += span;
        }
        Ok(())
    }

    /// Primitive `prim`'s halo indices, empty when it has none.
    #[cfg(test)]
    pub(crate) fn halo_range(&self, prim: u32) -> Range<u32> {
        let at = usize::try_from(prim).ok();
        let start = at.and_then(|at| self.starts.get(at)).copied();
        let count = at.and_then(|at| self.halos.get(at)).copied();
        match (start, count) {
            (Some(start), Some(count)) => start..start + count,
            _ => 0..0,
        }
    }

    /// The ink ranges a record draws, its primitives' halo prefixes left out.
    #[cfg(test)]
    pub(crate) fn ink_ranges(&self, record: &Record) -> Option<Vec<Range<u32>>> {
        let span = span(&self.starts, &self.objects, record)?;
        Some(self::ink_ranges(&self.starts, &self.halos, span).collect())
    }

    /// The bytes its buffers really reserve.
    #[cfg(test)]
    pub(crate) fn reserved(&self) -> usize {
        size_of::<Self>()
            + self.vertices.capacity() * size_of::<Vertex>()
            + self.indices.capacity() * size_of::<u32>()
            + self.pieces.capacity() * size_of::<Piece>()
            + self.starts.capacity() * size_of::<u32>()
            + self.objects.capacity() * size_of::<u32>()
            + self.halos.capacity() * size_of::<u32>()
    }
}

impl Default for Mesh {
    fn default() -> Self {
        Self::new()
    }
}

/// Counts only: the vertices are the drawing's geometry.
impl fmt::Debug for Mesh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mesh")
            .field("vertices", &self.vertices.len())
            .field("indices", &self.indices.len())
            .field("pieces", &self.pieces.len())
            .field("objects", &self.objects.len())
            .finish_non_exhaustive()
    }
}

/// The indices `record` draws from a geometry's range tables, if it names primitives of one
/// of its objects.
pub(super) fn range(starts: &[u32], objects: &[u32], record: &Record) -> Option<Range<u32>> {
    let span = span(starts, objects, record)?;
    let start = *starts.get(usize::try_from(span.start).ok()?)?;
    Some(start..*starts.get(usize::try_from(span.end).ok()?)?)
}

/// The primitives `record` names, numbered across the geometry, if they are one of its
/// objects'.
pub(super) fn span(starts: &[u32], objects: &[u32], record: &Record) -> Option<Range<u32>> {
    let object = usize::try_from(record.object).ok()?;
    let first = objects.get(object)?.checked_add(record.first)?;
    let end = first.checked_add(record.count)?;
    let next = match objects.get(object + 1) {
        Some(next) => *next,
        None => index(starts.len().checked_sub(1)?).ok()?,
    };
    (end <= next).then_some(first..end)
}

/// The ink index ranges of `span`, skipping each primitive's halo prefix and coalescing
/// neighbouring primitives with no halo between them.
pub(crate) fn ink_ranges<'a>(
    starts: &'a [u32],
    halos: &'a [u32],
    span: Range<u32>,
) -> impl Iterator<Item = Range<u32>> + 'a {
    let mut next = span.start;
    std::iter::from_fn(move || {
        while next < span.end {
            let first = usize::try_from(next).ok()?;
            next += 1;
            let start = starts.get(first)?.checked_add(*halos.get(first)?)?;
            let mut end = *starts.get(first + 1)?;
            while next < span.end {
                let at = usize::try_from(next).ok()?;
                if *halos.get(at)? != 0 {
                    break;
                }
                end = *starts.get(at + 1)?;
                next += 1;
            }
            if start < end {
                return Some(start..end);
            }
        }
        None
    })
}

fn finished(result: &TessellationResult, sink: &Sink<'_, '_>) -> Result<(), Failure> {
    if result.is_err() || sink.full {
        return Err(Failure::Build);
    }
    Ok(())
}

/// A stroke's piece before its length is known.
fn stroke(color: Color, layer: Layer) -> Piece {
    Piece {
        color,
        dashed: false,
        revealed: true,
        length: 0.0,
        retrace: false,
        layer,
    }
}

/// A stroke's source points as lyon endpoints; endpoint `points.len()` is the first point again.
#[derive(Clone, Copy)]
struct Polyline<'a> {
    points: &'a [[f32; 2]],
    /// Drawn back to its first point.
    closed: bool,
}

impl Polyline<'_> {
    fn at(self, id: usize) -> [f32; 2] {
        self.points[id % self.points.len()]
    }
}

impl PositionStore for Polyline<'_> {
    fn get_endpoint(&self, id: EndpointId) -> Point {
        let [x, y] = self.at(id.to_usize());
        point(x, y)
    }

    fn get_control_point(&self, _: ControlPointId) -> Point {
        self.get_endpoint(EndpointId(0))
    }
}

/// Where a stroke vertex sits against a closed line's seam.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Seam {
    Away,
    /// At the first point, closing the last edge.
    Closing,
    /// At the first point, opening the first edge: lyon emits these after every closing vertex.
    Opening,
}

/// A stroke's distances over the points lyon keeps. lyon drops a point closer than its merge
/// distance to the last one kept, and decides closure from the kept count, so this walk keeps
/// the same points. A kept point's `L` sums each kept edge's source length, from the last
/// point merged into the one before to this one; its `G` is the source length its own merged
/// run adds. So an edge arriving at a point reaches `L + G` of the point before, and an edge
/// leaving it starts at its own `L + G`: both main's source distances there.
struct Walk<'a> {
    line: Polyline<'a>,
    /// lyon's squared merge distance.
    merge: f32,
    /// Endpoints lyon is given, the return to the first point included when there is one.
    ends: usize,
    /// Whether lyon closes it: three or more kept points of a closed line.
    close: bool,
    /// The source length, closing edge included.
    total: f64,
    /// The last source distance summed, `(endpoint, distance)`.
    arc: (usize, f64),
    /// The kept point last reached: its endpoint, the last endpoint merged into it, and `L`.
    kept: (usize, usize, f64),
    /// `L` and `G` of a closed line's opening vertices, which lyon emits last.
    opening: [f64; 2],
    /// `L` and `G` of a closed line's closing vertices at its first point.
    closing: [f64; 2],
    /// The endpoint lyon reports for those closing vertices: the first, or the last kept point
    /// when it lies within merge distance of the first and lyon moves it there.
    seam: usize,
}

impl<'a> Walk<'a> {
    /// The walk of `line`, and where a closed line of two kept points turns back; none when
    /// fewer than two points are kept, which lyon draws as nothing.
    fn new(line: Polyline<'a>, width: f32) -> Option<(Self, Option<usize>)> {
        let (count, closed) = (line.points.len(), line.closed);
        let mut walk = Self {
            line,
            merge: (TOLERANCE * TOLERANCE * 0.5)
                .min(width * width * 0.05)
                .max(1e-8),
            ends: count,
            close: false,
            total: 0.0,
            arc: (0, 0.0),
            kept: (0, 0, 0.0),
            opening: [0.0; 2],
            closing: [0.0; 2],
            seam: 0,
        };
        if count < 2 {
            return None;
        }
        let (mut kept, mut last) = (1, 0);
        let mut at = walk.run(0);
        while at + 1 < count {
            last = at + 1;
            at = walk.run(last);
            kept += 1;
        }
        if kept < 2 {
            return None;
        }
        walk.close = closed && kept > 2;
        let turn = (closed && kept == 2).then_some(last);
        walk.ends = count + usize::from(turn.is_some());
        walk.total = walk.arc(if closed { count } else { count - 1 });
        walk.kept = (0, walk.run(0), 0.0);
        walk.opening = walk.seek(0);
        if walk.close {
            let [l, g] = walk.seek(last);
            let leave = l + g;
            walk.closing = [l + walk.total - leave, g];
            let ([x, y], [first_x, first_y]) = (line.at(last), line.at(0));
            let [dx, dy] = [x - first_x, y - first_y];
            if dx * dx + dy * dy < walk.merge {
                walk.seam = last;
            }
        }
        Some((walk, turn))
    }

    /// Endpoints `ids` as one run of lyon events, without allocating, closed when lyon closes
    /// this line; a return leg's line never closes.
    fn events<I: Iterator<Item = u32> + Clone>(
        &self,
        ids: I,
    ) -> impl Iterator<Item = IdEvent> + use<I> {
        let close = self.close;
        let first = EndpointId(ids.clone().next().unwrap_or(0));
        let last = EndpointId(ids.clone().last().unwrap_or(0));
        let lines = ids
            .clone()
            .zip(ids.skip(1))
            .map(|(from, to)| IdEvent::Line {
                from: EndpointId(from),
                to: EndpointId(to),
            });
        std::iter::once(IdEvent::Begin { at: first })
            .chain(lines)
            .chain(std::iter::once(IdEvent::End { last, first, close }))
    }

    /// The last endpoint lyon merges into the kept point `id`.
    fn run(&self, id: usize) -> usize {
        let kept = self.line.at(id);
        let mut last = id;
        while last + 1 < self.ends {
            let [x, y] = self.line.at(last + 1);
            let [dx, dy] = [kept[0] - x, kept[1] - y];
            if dx * dx + dy * dy >= self.merge {
                break;
            }
            last += 1;
        }
        last
    }

    /// `L` and `G` of the vertex lyon emits at endpoint `id`, and which side of a closed line's
    /// seam it sits on. Its opening vertices carry no advancement and its closing ones some,
    /// whatever id lyon reports for the opening ones.
    fn vertex(&mut self, id: usize, advancement: f32) -> ([f64; 2], Seam) {
        if self.close && advancement <= 0.0 {
            return (self.opening, Seam::Opening);
        }
        if self.close && id == self.seam {
            return (self.closing, Seam::Closing);
        }
        (self.seek(id), Seam::Away)
    }

    fn seek(&mut self, id: usize) -> [f64; 2] {
        if id < self.kept.0 {
            self.kept = (0, self.run(0), 0.0);
        }
        while self.kept.0 < id && self.kept.1 + 1 < self.ends {
            let (_, last, l) = self.kept;
            let edge = -self.arc(last) + self.arc(last + 1);
            self.kept = (last + 1, self.run(last + 1), l + edge);
        }
        let (_, last, l) = self.kept;
        [l, self.arc(last) - l]
    }

    fn arc(&mut self, to: usize) -> f64 {
        if to < self.arc.0 {
            self.arc = (0, 0.0);
        }
        while self.arc.0 < to {
            let from = self.arc.0;
            self.arc = (
                from + 1,
                self.arc.1 + length(self.line.at(from), self.line.at(from + 1)),
            );
        }
        self.arc.1
    }
}

/// A rounded rectangle's outline, clockwise from the right end of the top edge: four corners
/// of `segments + 1` points each, sampled where the fill charge samples them.
#[derive(Clone, Copy)]
struct Rounded {
    rect: [f32; 4],
    radius: f32,
    segments: u32,
}

impl Rounded {
    fn per_corner(self) -> usize {
        usize::try_from(self.segments).map_or(usize::MAX, |segments| segments.saturating_add(1))
    }

    fn len(self) -> usize {
        self.per_corner().saturating_mul(4)
    }

    fn at(self, at: usize) -> [f32; 2] {
        rounded_point(self.rect, self.radius, self.segments, at)
    }

    fn points(self) -> impl Iterator<Item = [f32; 2]> + Clone {
        (0..self.len()).map(move |at| self.at(at))
    }
}

/// Which of a stroke triangle's corners comes first: one at its earliest point, ties included,
/// since an edge's two vertices at a point carry the same distance.
pub(crate) fn earliest([a, b, c]: [f32; 3]) -> usize {
    if a <= b && a <= c {
        0
    } else if b <= c {
        1
    } else {
        2
    }
}

/// Writes lyon's output straight into the mesh's reserved buffers, refusing what wouldn't fit.
struct Sink<'a, 'w> {
    vertices: &'a mut Vec<Vertex>,
    indices: &'a mut Vec<u32>,
    caps: Caps,
    piece: u32,
    /// A stroke's distances; none for a fill.
    walk: Option<&'a mut Walk<'w>>,
    mark: [usize; 2],
    full: bool,
    /// A closed line's first closing vertex and first opening vertex, once emitted. lyon
    /// emits the opening edge's triangles last, and a join folded there hands them a closing
    /// vertex from the other side of the seam.
    seam: [Option<u32>; 2],
    /// That closing vertex and its copy at the opening values.
    copy: Option<[u32; 2]>,
}

impl<'a, 'w> Sink<'a, 'w> {
    fn new(
        vertices: &'a mut Vec<Vertex>,
        indices: &'a mut Vec<u32>,
        caps: Caps,
        piece: u32,
        walk: Option<&'a mut Walk<'w>>,
    ) -> Self {
        let mark = [vertices.len(), indices.len()];
        Self {
            vertices,
            indices,
            caps,
            piece,
            walk,
            mark,
            full: false,
            seam: [None; 2],
            copy: None,
        }
    }

    fn vertex(
        &mut self,
        at: [f32; 2],
        [along, skip]: [f64; 2],
    ) -> Result<VertexId, GeometryBuilderError> {
        if self.vertices.len() >= self.caps.vertices {
            return Err(GeometryBuilderError::TooManyVertices);
        }
        let id = u32::try_from(self.vertices.len())
            .map_err(|_| GeometryBuilderError::TooManyVertices)?;
        self.vertices.push(Vertex {
            at,
            along: narrow(along),
            skip: narrow(skip),
            reveal: 0.0,
            weight: 1.0,
            piece: self.piece,
        });
        Ok(VertexId(id))
    }

    /// The corner an opening-edge triangle draws with: a closing vertex's copy at the opening
    /// values, made once; none when the mesh is full.
    fn reopen(&mut self, corner: VertexId) -> Option<VertexId> {
        let [Some(closing), Some(opening)] = self.seam else {
            return Some(corner);
        };
        if !(closing..opening).contains(&corner.0) {
            return Some(corner);
        }
        if let Some([from, to]) = self.copy
            && from == corner.0
        {
            return Some(VertexId(to));
        }
        let at = self.vertices.get(usize::try_from(corner.0).ok()?)?.at;
        let open = *self.vertices.get(usize::try_from(opening).ok()?)?;
        let copy = self
            .vertex(at, [open.along, open.skip].map(f64::from))
            .ok()?;
        self.copy = Some([corner.0, copy.0]);
        Some(copy)
    }

    fn along(&self, id: VertexId) -> f32 {
        usize::try_from(id.0)
            .ok()
            .and_then(|id| self.vertices.get(id))
            .map_or(f32::INFINITY, |vertex| vertex.along)
    }
}

impl GeometryBuilder for Sink<'_, '_> {
    fn begin_geometry(&mut self) {
        self.mark = [self.vertices.len(), self.indices.len()];
    }

    fn add_triangle(&mut self, a: VertexId, b: VertexId, c: VertexId) {
        if self.indices.len() + 3 > self.caps.indices {
            self.full = true;
            return;
        }
        let mut corners = [a, b, c];
        for corner in &mut corners {
            let Some(drawn) = self.reopen(*corner) else {
                self.full = true;
                return;
            };
            *corner = drawn;
        }
        let first = if self.walk.is_none() {
            0
        } else {
            earliest(corners.map(|corner| self.along(corner)))
        };
        self.indices
            .extend((0..3).map(|at| corners[(first + at) % 3].0));
    }

    fn abort_geometry(&mut self) {
        self.vertices.truncate(self.mark[0]);
        self.indices.truncate(self.mark[1]);
    }
}

impl FillGeometryBuilder for Sink<'_, '_> {
    fn add_fill_vertex(
        &mut self,
        vertex: FillVertex<'_>,
    ) -> Result<VertexId, GeometryBuilderError> {
        self.vertex(vertex.position().to_array(), [0.0; 2])
    }
}

impl StrokeGeometryBuilder for Sink<'_, '_> {
    fn add_stroke_vertex(
        &mut self,
        vertex: StrokeVertex<'_, '_>,
    ) -> Result<VertexId, GeometryBuilderError> {
        let id = match vertex.source() {
            VertexSource::Endpoint { id } | VertexSource::Edge { from: id, .. } => id,
        };
        let (distance, seam) = match &mut self.walk {
            Some(walk) => walk.vertex(id.to_usize(), vertex.advancement()),
            None => ([0.0; 2], Seam::Away),
        };
        let made = self.vertex(vertex.position().to_array(), distance)?;
        let side = match seam {
            Seam::Away => return Ok(made),
            Seam::Closing => 0,
            Seam::Opening => 1,
        };
        self.seam[side].get_or_insert(made.0);
        Ok(made)
    }
}

fn length(a: [f32; 2], b: [f32; 2]) -> f64 {
    (f64::from(b[0]) - f64::from(a[0])).hypot(f64::from(b[1]) - f64::from(a[1]))
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "primitive coordinates and their fractions are f32"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

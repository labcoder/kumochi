//! Every size the renderer reserves and every tessellation setting, in one place. Each buffer
//! is reserved once at these sizes, whether or not a drawing shows, and [`FIXED_BYTES`] is
//! what `Stager::fixed_bytes` charges for all of them.

use std::time::Duration;

pub use kumochi_scene::display::{LABEL_HALO, Shelf, label_cell, rounded_point, tessellate_fill};
pub(crate) use kumochi_scene::theme::{label_inks, text_halo_rgb};
use kumochi_scene::{
    display,
    limits::{
        LABEL_PAGE, MAX_COORD, MAX_GLOBAL_FILL_VERTICES, MAX_GLOBAL_LIVE_OBJECTS,
        MAX_GLOBAL_OUTLINE_POINTS, MAX_GLOBAL_PATH_SEGMENTS, MAX_LABEL_HEIGHT, MAX_LABEL_WIDTH,
        MAX_LIVE_OBJECTS, MAX_PAGE_LABELS, MAX_TEXT_CHARS, MAX_VISIBLE_SCENES,
    },
};
use lyon::tessellation::{FillOptions, LineCap, LineJoin, StrokeOptions};

use crate::stage::{BuildInput, Built, FrameBuf, Mesh, Sheet, Show};

/// Pictures in one frame, live and frozen together: main's combined limit.
pub const PICTURES: usize = MAX_VISIBLE_SCENES;
/// Records in one frame: both paint passes of every object, and the global object cap holds
/// across every listed picture, so 2 × 1,500.
pub const RECORDS: usize = 2 * MAX_GLOBAL_LIVE_OBJECTS;
/// Records each of the stage's lists may hold, and the GPU's record buffer with them: a
/// picture's most, two ranges for each of its 600 objects, in each geometry slot, so 5 × 1,200.
pub const STAGE_RECORDS: usize = UPLOADED * 2 * MAX_LIVE_OBJECTS;
/// Frame buffers handed back and forth; with all of them out, the owner skips a sample.
pub const FRAME_BUFFERS: usize = 3;
/// Control requests queued at once: one each of barrier, open, retire, restack and tick, since
/// the handle sends the next of a kind only once the last one's report is settled, and two kept
/// for the capture cover's exclude and restore.
pub const CONTROL_SLOTS: usize = 7;
/// Events the host shell's route must hold at once ([`crate::EventSink`]): an answer to each
/// frame buffer and each control slot, an `Ended`, a `Stopped`, a `Warmed` and a `Visibility`,
/// of which the stage holds at most one unsettled however often its host flips.
pub const SINK_EVENTS: usize = FRAME_BUFFERS + CONTROL_SLOTS + 4;
/// Geometries uploaded at once: one per picture of a frame, and one more uploading in place of
/// a picture's while that one still draws. Each slot's range tables hold a geometry at the caps.
pub const UPLOADED: usize = PICTURES + 1;

/// The bytes each renderer's device may charge [proposal; RB-4c fixes it]: 64 MiB for geometry,
/// the record buffer and the hold line's slot (3,162,176 bytes), and one surface at 24 bytes a pixel on the largest display accepted,
/// 7680 by 4320.
pub const GPU_BUDGET: u64 = 64 * 1024 * 1024 + 24 * 7680 * 4320;
/// How long a warm stage holds its device and label raster with no host, from the last warm or
/// the last host, whichever is later: the brain's default run wall clock (120 s), so a run that
/// woke the stage at its start seldom draws its first step after the warm has gone. One can: a
/// typed Claude Code turn that waits for Claude Code to be found (`finding_wait_s`, 30 s by
/// default) gets a fresh wall clock when that wait ends, and the wall clock may be tuned up to
/// 240 s; such a run, silent until it draws, waits for the device at its first ink. The shell
/// warms at each hold's and run's start, never at rest, so this is only what a burst of use
/// leaves held behind it.
pub const WARM_IDLE: Duration = Duration::from_secs(120);
/// How long after a stage let its device go it asks for the freed memory back. On the reference
/// machine the last of a second close's memory came free 23 to 24 s after it, so this leaves about
/// a second; it is not a measured best (docs/development/render.md).
pub const GIVE_BACK_AFTER: Duration = Duration::from_secs(25);
/// How long an open may go unanswered before its host is uncertain [proposal, unmeasured]: a
/// release of up to about 2 s, which an open can wait behind, and a second more.
pub const OPEN_DEADLINE: Duration = Duration::from_secs(3);
/// How long a retire may go unanswered before its host is uncertain: includes the separate
/// macOS retirement proof, which can settle after `AppKit` leaves a native tracking loop.
pub const RETIRE_DEADLINE: Duration =
    Duration::from_secs(3).saturating_add(crate::stage::RETIRE_PROOF_GRACE);
/// Reads a surface release or a device drop makes for rest to be proved, each after a sleep of
/// at least 1 ms.
pub const RELEASE_POLLS: u32 = 2_000;
/// The least a release that never proves rest waits: [`RELEASE_POLLS`] sleeps of at least 1 ms,
/// so 2 s, and more on a busy machine.
pub const RELEASE_WAIT: Duration = Duration::from_millis(1).saturating_mul(RELEASE_POLLS);
/// How long the Mac's stage thread gives main to answer one op on its host [proposal,
/// unmeasured].
pub const MAIN_OP_DEADLINE: Duration = Duration::from_millis(150);
/// Synchronous main ops a retire's teardown waits for, each for [`MAIN_OP_DEADLINE`]: the hide
/// its blank also is, and a destroy after that hide fails.
pub const TEARDOWN_MAIN_OPS: u32 = 2;
/// Main ops an open waits for at most, each for [`MAIN_OP_DEADLINE`]: the open, the place, the
/// show, the stack read, and the destroy after a refused stack.
pub const OPEN_MAIN_OPS: u32 = 5;
/// What an open or a retire keeps beside its waits, for the stage thread's own work.
pub const STAGE_SLACK: Duration = Duration::from_millis(250);
const _: () = assert!(
    RELEASE_WAIT.as_millis()
        + MAIN_OP_DEADLINE
            .saturating_mul(TEARDOWN_MAIN_OPS)
            .as_millis()
        + crate::stage::RETIRE_PROOF_GRACE.as_millis()
        + STAGE_SLACK.as_millis()
        <= RETIRE_DEADLINE.as_millis(),
    "a teardown's release, its main ops and its slack fit a retire"
);
const _: () = assert!(
    RELEASE_WAIT.as_millis()
        + MAIN_OP_DEADLINE.saturating_mul(OPEN_MAIN_OPS).as_millis()
        + STAGE_SLACK.as_millis()
        <= OPEN_DEADLINE.as_millis(),
    "a release an open waits behind, its main ops and its slack fit an open"
);

/// How long a frame may go unanswered from its submit [proposal, unmeasured]: the stage
/// thread's image wait takes up to 1 s that nothing reports, and the draw follows it. RB-4c sets
/// it from the cold at-limit build.
pub const PRESENT_DEADLINE: Duration = Duration::from_millis(1500);
/// How long a barrier may go unanswered [proposal, unmeasured]: it presents once, as a frame
/// does.
pub const BARRIER_DEADLINE: Duration = Duration::from_millis(1500);

/// Submissions a device may have unretired before the stage thread takes another frame
/// [proposal]: the swap chain's two images, a present and the submit a short reservation makes.
pub const MAX_IN_FLIGHT: u64 = 4;

/// New devices the process may open after devices were retained [proposal]: a device lost with
/// work in flight can't be torn down, so it is retained for the session, and each one keeps its
/// memory. One covers a single loss; a second loss in flight keeps drawing off until restart.
pub const ABANDONED: usize = 1;

/// Objects in one batch: the global object cap holds across every listed picture.
pub const INPUT_OBJECTS: usize = MAX_GLOBAL_LIVE_OBJECTS;
/// The fewest fallback outline points the scene charges a rect, `(0 + 1) * 4 + 1`.
const RECT_POINTS: usize = 5;
/// Rects with a fill: each charges at least [`RECT_POINTS`] fill vertices.
const FILLED_RECTS: usize = MAX_GLOBAL_FILL_VERTICES / RECT_POINTS;
/// Primitive headers in one batch, and in one mesh: the most the global caps admit. Each
/// producer charges every line it emits at least one path segment, and gives an object no more
/// texts, lines and unfilled rects than its segment charge plus two, except a pie chart's title
/// and eight legend names, which charge none, and its labels beside the pie, a line and a text
/// each, which their slices' segments cover; every chart paints a filled background. Filled
/// and bordered rects and fills are paint work: a rect charges at least five points, a fill at
/// least two. So 20,000 segments + 2 × 1,500 objects + 7 × 409 pie charts + 409 filled rects
/// + 153 bordered rects + 1,024 fills = 27,449.
pub const INPUT_PRIMS: usize = MAX_GLOBAL_PATH_SEGMENTS
    + 2 * MAX_GLOBAL_LIVE_OBJECTS
    + 8 * FILLED_RECTS
    + MAX_GLOBAL_OUTLINE_POINTS / RECT_POINTS
    + MAX_GLOBAL_FILL_VERTICES / 2;
/// Line and fill points in one batch. Fill points are charged against the fill-vertex cap; a
/// polyline of n points is charged at least n − 1 path segments, so n ≤ 2(n − 1). Every
/// primitive's points are part of that whole, so any one of them fits an empty batch.
pub const INPUT_POINTS: usize = 2 * MAX_GLOBAL_PATH_SEGMENTS + MAX_GLOBAL_FILL_VERTICES;
/// Label text in one batch [proposal]: room for ordinary drawings in one batch. No fixed size
/// holds every view's labels, since a continued scene keeps labels from many calls, so a view
/// past it copies in several batches.
pub const BATCH_TEXT_BYTES: usize = 256 * 1024;
const _: () = assert!(
    BATCH_TEXT_BYTES >= 4 * MAX_TEXT_CHARS,
    "the longest label fits an empty batch"
);

/// Mesh vertices. lyon 1.0.19's fixed-width stroke of lines, with miter joins and butt caps,
/// emits two vertices at each end and at each join at most two per side, one where that side
/// meets in a point. An open line of n kept points emits at most 4 + 4(n − 2) = 4(n − 1), a
/// closed one of n ≥ 3 at most 4n + 2, closing re-emits two, and the mesh copies at most one
/// seam vertex for its opening edge, since lyon folds only one side of a join: 4n + 3. A closed
/// line of two points goes out and back as two open lines of two, 8. Every line of n points
/// charges at least n − 1 segments, so 8 per segment is the most: 4n + 3 ≤ 8(n − 1) from n = 3.
/// No useful bound
/// on lyon's fill follows from its source: its sweep emits a vertex per event, and the f32 points
/// it splits crossing edges at can make further crossings. So the scene charges a fill what that
/// fill emits: a polygon and a rect body both go through `tessellate_fill`, on the points and
/// outline `rounded_point` samples, and each is charged at least its points, its vertices and
/// half its triangles (`display::fill_units`). The fill cap's units therefore hold every fill's
/// vertices. A border band takes four per outline edge. A halo strokes a line, or bands a
/// border, again over the same points, so it emits as many again; the scene charges a haloed
/// item's segments and outline points twice, so these terms already hold both.
pub const MESH_VERTICES: usize =
    8 * MAX_GLOBAL_PATH_SEGMENTS + MAX_GLOBAL_FILL_VERTICES + 4 * MAX_GLOBAL_OUTLINE_POINTS;
/// Mesh indices. A stroke emits at most two triangles per edge and two per join: an open line
/// 2(n − 1) + 2(n − 2) = 4n − 6, a closed one 4n, the out-and-back line 4, so at most 6 per
/// segment, 4n ≤ 6(n − 1) from n = 3. A fill unit holds two triangles, as its charge counts.
/// A band takes two per outline edge.
pub const MESH_INDICES: usize = 3
    * (6 * MAX_GLOBAL_PATH_SEGMENTS + 2 * MAX_GLOBAL_FILL_VERTICES + 2 * MAX_GLOBAL_OUTLINE_POINTS);
/// A round line's most points: the shell's pointer line keeps 2,048.
pub const ROUND_POINTS: usize = 2_048;
/// A round line's widest stroke: the brain's 5-pixel line on its 1,280-pixel picture, fitted
/// to an 8K display's 7,680 pixels.
pub const ROUND_WIDTH: f32 = 30.0;
/// Vertices a round line within [`ROUND_POINTS`] and [`ROUND_WIDTH`] emits at most, read from
/// `lyon_tessellation` 1.0.23 (pinned in Cargo.toml, since its arcs set these counts). It
/// flattens an arc of radius 15 at [`TOLERANCE`] in steps of 2 acos(14.9 / 15) ≈ 0.231 and
/// rounds their count to a power of two: a half turn at most 16 pieces, 15 vertices between
/// its ends, and a quarter turn 8, 7 between. A join rounds its outer side, a turn of at most
/// a half; one of at most a quarter whose edges are shorter than 15 tan(turn / 2) rounds its
/// inner side too, two quarter arcs. So a join adds its four base vertices and at most 15, or
/// 14 for two quarters; an end its two, a middle one and 14; two points at one place two ends:
/// 19 per point holds them all.
pub const ROUND_VERTICES: usize = 19 * ROUND_POINTS;
/// Indices: an edge's two triangles, a join's two and its arcs' 16 pieces, one side's or two
/// quarters', and an end's middle triangle and 16: 20 triangles per point.
pub const ROUND_INDICES: usize = 3 * 20 * ROUND_POINTS;
const _: () = assert!(
    2 * ROUND_VERTICES <= MESH_VERTICES && 2 * ROUND_INDICES <= MESH_INDICES,
    "a hold's line, its edge and core, fits an empty mesh"
);
/// The hold line's slot on the GPU, made at open: its edge and core, two open round lines of
/// one piece each.
pub const LINE_VERTICES: usize = 2 * ROUND_VERTICES;
/// Indices in the hold line's slot.
pub const LINE_INDICES: usize = 2 * ROUND_INDICES;
/// Pieces in the hold line's slot.
pub const LINE_PIECES: usize = 2;
/// Backing cards at the most, one a picture.
pub const BACKING_CARDS: usize = 4;
/// Outline points a backing card may take: what the radius a card takes today needs.
pub const BACKING_POINTS: usize = 20;
/// The backing's slot on the GPU: a card's fill takes a vertex a point, its line two.
pub const BACKING_VERTICES: usize = BACKING_CARDS * 3 * BACKING_POINTS;
/// Indices in the backing's slot: three a point for the fill at the most, and six for the line.
pub const BACKING_INDICES: usize = BACKING_CARDS * 9 * BACKING_POINTS;
/// Pieces in the backing's slot, a fill and a line a card.
pub const BACKING_PIECES: usize = 2 * BACKING_CARDS;
/// Mesh pieces: one per drawn primitive, a second for a rect with both a fill and a border,
/// whose border charges at least five outline points, and a second for a closed line of two
/// kept points, whose return leg is its own piece; every line charges at least one segment. A
/// halo adds one piece under each line, two under such a closed line, and one under each
/// border, and doubles their charge: a haloed line charges at least two segments, a closed one
/// at least four, since a closed line is charged its close as a segment of its own, and a
/// haloed border ten outline points.
pub const MESH_PIECES: usize =
    INPUT_PRIMS + MAX_GLOBAL_OUTLINE_POINTS / RECT_POINTS + MAX_GLOBAL_PATH_SEGMENTS;
/// Labels one geometry places [reservation]: the most its sheet's list holds, not the usual
/// limit, since the page fills first. A 14 px label takes a cell of about 100 by 19 pixels, so
/// the page holds on the order of 300 of them.
pub const MAX_LABELS: usize = MAX_PAGE_LABELS;
/// The charge for the raster's fixed list of native paint layouts. Each adapter checks
/// that a slot fits this size; the native glyph and line storage lives only during a build.
pub const LABEL_LAYOUT_BYTES: usize = MAX_LABELS * 24;
/// The label page, `[width, height]` in pixels: every label of one geometry is rastered into it.
/// Preparation admits a picture only when its labels fit it, by the same packing.
pub const PAGE: [u16; 2] = LABEL_PAGE;
/// The widest a label lays out, in logical pixels: the scene's cap, the page's width less a cell's
/// margin. Wider text wraps at it.
pub const LABEL_WIDTH: f32 = MAX_LABEL_WIDTH;
/// The tallest a label draws, in logical pixels: the scene's cap, the page's height less a cell's
/// margin. Taller text is cut at its last whole line that fits.
pub const LABEL_HEIGHT: f32 = MAX_LABEL_HEIGHT;
/// The tallest line a label may have, in logical pixels: the scene's largest coordinate. A label
/// of a taller line is refused, as the brain refuses it.
pub const LABEL_LINE: f32 = MAX_COORD;
/// The most a label's atlas is rastered past its own size: the scale its picture draws it at,
/// kept here so the page still holds a geometry's labels. A part that is its whole geometry
/// is packed at 1 from the same layouts when the page can't hold it at the requested scale,
/// so a larger raster never costs a label its admission at its own size.
pub const MAX_LABEL_SCALE: f32 = 4.0;
#[expect(
    clippy::as_conversions,
    reason = "`From` isn't const; a u16 is exact in f32"
)]
const _: () = assert!(
    LABEL_WIDTH == PAGE[0] as f32 - 2.0 && LABEL_HEIGHT == PAGE[1] as f32 - 2.0,
    "a label's caps are the page less a cell's margin"
);
/// The label page's bytes, premultiplied BGRA at 4 a pixel. It is the only copy: a second one on
/// the CPU doesn't fit under [`FIXED_CEILING_BYTES`], so the upload reads the page in place.
#[expect(
    clippy::as_conversions,
    reason = "a u16 widens to usize without loss, and From isn't const"
)]
pub const PAGE_BYTES: usize = 4 * PAGE[0] as usize * PAGE[1] as usize;
/// UTF-16 units of the label raster's copy of one label: its UTF-8 length, the most a copy asks
/// to reserve, so the copy never grows.
pub const LABEL_TEXT_UNITS: usize = 4 * MAX_TEXT_CHARS;

/// What lyon's tessellators may keep between builds: an allowance, main's for the same
/// tessellator, not a bound. lyon grows its own buffers, which the mesh can't cap; the
/// allocation tests measure what they keep against it.
pub const TESSELLATOR_BYTES: usize = 2 * 1024 * 1024;

/// Flattening tolerance, lyon's default as main's painter uses it; polygons don't flatten.
pub const TOLERANCE: f32 = FillOptions::DEFAULT_TOLERANCE;
/// Stroke joins, as main's `StrokeOptions::default()`.
pub const STROKE_JOIN: LineJoin = StrokeOptions::DEFAULT_LINE_JOIN;
/// Stroke ends, as main's `StrokeOptions::default()`.
pub const STROKE_CAP: LineCap = StrokeOptions::DEFAULT_LINE_CAP;
/// Miter limit, as main's `StrokeOptions::default()`.
pub const MITER_LIMIT: f32 = StrokeOptions::DEFAULT_MITER_LIMIT;
/// Dash and gap lengths along a stroke's source, as main's painter's.
pub const DASH: [f32; 2] = display::DASH;
/// How far a halo reaches past the ink on each side, in primitive units; a dashed ink's halo
/// runs this far past each dash end too.
pub const HALO: f32 = display::HALO;
const _: () = assert!(
    DASH[0] + 2.0 * HALO >= DASH[0] + DASH[1],
    "a dashed halo's window (ON + 2 * GROW) must cover the whole gap, or the halo under a dashed line breaks"
);

/// Everything the renderer holds on the CPU outside the presenter's per-scene charge: its
/// reserved buffers, the stage's two lists for its one host, the label sheet, page, copy and layout slots, the
/// uploaded geometries' range tables, the painter's hold line and lyon's allowance.
pub const FIXED_BYTES: usize = FRAME_BUFFERS * FrameBuf::BYTES
    + 2 * ROUND_POINTS * crate::stage::LineBuf::SAMPLE_BYTES
    + Show::BYTES
    + BuildInput::BYTES
    + Mesh::BYTES
    + Mesh::CARDS_BYTES
    + Sheet::BYTES
    + PAGE_BYTES
    + LABEL_TEXT_UNITS * size_of::<u16>()
    + LABEL_LAYOUT_BYTES
    + UPLOADED * Built::TABLE_BYTES
    + TESSELLATOR_BYTES;
/// The ceiling on [`FIXED_BYTES`] [proposal], the label page and its copy included.
pub const FIXED_CEILING_BYTES: usize = 16 * 1024 * 1024;
const _: () = assert!(
    FIXED_BYTES <= FIXED_CEILING_BYTES,
    "the fixed scratch fits its proposed ceiling"
);

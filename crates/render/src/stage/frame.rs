//! A frame's records: a header per picture and one record per paint item, in buffers reserved
//! once for four pictures of a full scene each, or for a stage list's five geometry slots.
//! Writing them never allocates.

use std::{fmt, time::Instant};

use kumochi_protocol::geometry::{DisplayRef, TrailSample};
use kumochi_protocol::message::{GestureId, MAX_VISIBLE_SCENES, SceneId};

use super::{Color, Failure, GeometryId, index, push};
use crate::limits::{PICTURES, RECORDS, ROUND_POINTS, ROUND_WIDTH, STAGE_RECORDS, UPLOADED};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HoldPaint {
    Timed(u32),
    Opaque,
}

/// One drawn range of one object, with its sampled pose.
#[derive(Clone, Copy, PartialEq)]
pub struct Record {
    /// The object's index in its geometry's sorted objects.
    pub object: u32,
    /// The first primitive this range draws.
    pub first: u32,
    /// Primitives in the range.
    pub count: u32,
    /// World transform `[a, b, c, d, e, f]`, placement included.
    pub transform: [f32; 6],
    /// World opacity.
    pub opacity: f32,
    /// Stroke reveal fraction.
    pub draw: f32,
    /// Colour override; none keeps the prepared paint.
    pub color: Option<Color>,
    /// Dash phase, in periods.
    pub flow: f32,
    /// The scale its rect fallbacks were charged at.
    pub paint_scale: f32,
}

/// The pose is the drawing's: only which range it draws.
impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Record")
            .field("object", &self.object)
            .field("first", &self.first)
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

/// One picture in a frame: its scene, the geometry it draws and its records.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Picture {
    /// The scene it shows.
    pub scene: SceneId,
    /// The geometry its records index.
    pub geometry: GeometryId,
    /// When a frozen picture leaves though nothing else removes it; none for a live picture.
    pub hold: Option<Instant>,
    /// The scale a screen scene is stably placed at, before the window's own; none for any
    /// other scene. Entrance motion scales about a pivot, so a first frame mid-entrance can
    /// draw smaller than this.
    pub screen: Option<f32>,
    /// Its first record's place in the frame.
    pub(super) first: u32,
    count: u32,
    /// The backing card drawn under it, with the opacity its visible ink earns.
    pub(crate) backing: Option<Card>,
    /// The card it was placed in, backed or not, as origin and size: a later plate must not
    /// draw over it.
    pub(crate) card: Option<[f32; 4]>,
}

/// A swap in waiting: the replaced pictures stay until the successor is drawn, or until the
/// deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    /// The scene that takes their place.
    pub successor: SceneId,
    /// The scenes it replaces.
    pub replaced: [Option<SceneId>; PICTURES],
    /// When they leave whether or not the successor was drawn.
    pub until: Instant,
}

/// A hold's line as its owner sets it, drawn over every picture.
#[derive(Clone, Copy)]
pub struct Line<'a> {
    /// Its points in target pixels, at most [`ROUND_POINTS`].
    pub points: &'a [[f32; 2]],
    /// Its edge's width, at most [`ROUND_WIDTH`]; its core is three fifths of that.
    pub width: f32,
}

/// A timed hold trail, in physical pixels on its named display. It is never drawn as opaque ink.
#[derive(Clone, Copy)]
pub struct HoldLine<'a> {
    /// The hold that owns this trail.
    pub gesture: GestureId,
    /// The display in whose pixels it was sampled.
    pub display: DisplayRef,
    /// The origin of the samples' millisecond clock.
    pub start: Instant,
    /// The key-up clock, once the owner stops sampling and freezes the ink for capture.
    pub frozen_at: Option<Instant>,
    /// Display-local samples, oldest first.
    pub samples: &'a [TrailSample],
    /// The edge's full width in physical pixels.
    pub width: f32,
}

impl fmt::Debug for HoldLine<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HoldLine")
            .field("samples", &self.samples.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, PartialEq)]
struct HoldMeta {
    gesture: GestureId,
    display: DisplayRef,
    start: Instant,
    frozen_at: Option<Instant>,
    width: f32,
}

/// One reservation for the mutually exclusive line formats, and the revision each change moves.
pub(crate) struct LineBuf {
    /// None while there is no line.
    width: Option<f32>,
    revision: u64,
    hold: Option<HoldMeta>,
    samples: Vec<TrailSample>,
}

/// Counts only: the points are the pointer's path.
impl fmt::Debug for Line<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Line")
            .field("points", &self.points.len())
            .finish_non_exhaustive()
    }
}

impl LineBuf {
    const SAME_LAYOUT: () = assert!(
        size_of::<TrailSample>() == size_of::<[f32; 2]>()
            && align_of::<TrailSample>() == align_of::<[f32; 2]>(),
        "both line formats must fit the same reservation"
    );

    pub(crate) fn with_capacity(points: usize) -> Self {
        let () = Self::SAME_LAYOUT;
        Self {
            width: None,
            revision: 0,
            hold: None,
            samples: Vec::with_capacity(points),
        }
    }

    /// Takes `line`, or no line for one past a round line's caps or with a point not finite;
    /// whether that changed it.
    pub(crate) fn set(&mut self, line: Option<Line<'_>>) -> bool {
        let line = line.filter(|line| {
            line.points.len() <= ROUND_POINTS
                && (0.0..=ROUND_WIDTH).contains(&line.width)
                && line.points.iter().flatten().all(|at| at.is_finite())
        });
        if self.hold.is_none() && self.get() == line.map(|line| (line.points, line.width)) {
            return false;
        }
        self.hold = None;
        self.samples.clear();
        self.samples.extend_from_slice(bytemuck::cast_slice(
            line.map_or(&[][..], |line| line.points),
        ));
        self.width = line.map(|line| line.width);
        self.revision += 1;
        true
    }

    /// The line's points and width; none without one.
    pub(crate) fn get(&self) -> Option<(&[[f32; 2]], f32)> {
        self.width
            .map(|width| (bytemuck::cast_slice(&self.samples), width))
    }

    pub(crate) fn set_hold(&mut self, hold: HoldLine<'_>) -> bool {
        if hold.samples.len() > self.samples.capacity() {
            return self.set(None);
        }
        let meta = HoldMeta {
            gesture: hold.gesture,
            display: hold.display,
            start: hold.start,
            frozen_at: hold.frozen_at,
            width: hold.width,
        };
        if self.hold == Some(meta) && self.samples == hold.samples {
            return false;
        }
        self.width = None;
        self.hold = Some(meta);
        self.samples.clear();
        self.samples.extend_from_slice(hold.samples);
        self.revision += 1;
        true
    }

    pub(crate) fn hold(&self) -> Option<HoldLine<'_>> {
        self.hold.map(|meta| HoldLine {
            gesture: meta.gesture,
            display: meta.display,
            start: meta.start,
            frozen_at: meta.frozen_at,
            width: meta.width,
            samples: &self.samples,
        })
    }

    pub(crate) fn freeze(&mut self, gesture: GestureId, at: Instant) -> bool {
        let Some(meta) = self.hold.as_mut().filter(|meta| meta.gesture == gesture) else {
            return false;
        };
        meta.frozen_at = Some(at);
        true
    }

    pub(crate) const SAMPLE_BYTES: usize = size_of::<TrailSample>();

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// The bytes its points really reserve.
    #[cfg(test)]
    pub(crate) fn reserved(&self) -> usize {
        self.samples.capacity() * Self::SAMPLE_BYTES
    }
}

/// Counts only: the points are the pointer's path.
impl fmt::Debug for LineBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LineBuf")
            .field("points", &self.samples.len())
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

/// A picture's card: the rect it was placed in, and the plate drawn under it when backed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Carded {
    /// The card the picture was placed in, backed or not, as origin and size: a later plate
    /// must not draw over it.
    pub card: [f32; 4],
    /// The plate under it, faded with the most visible ink its diagram has.
    pub backing: Option<Card>,
}

/// One backing card, in stage logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Card {
    /// Origin and size.
    pub rect: [f32; 4],
    /// Corner radius, clamped to half the shorter side as painted.
    pub radius: f32,
    /// Corner arc segments at `radius`, from the scene's tolerance. The clamp above can only
    /// lower the radius, which lowers the count, so this never under-samples.
    pub segments: u32,
    /// Fill colour.
    pub color: Color,
    /// The colour of the line inside its edge.
    pub line: Color,
}

/// Whether two cards overlap, edges that only touch aside: the scene rects' own test, kept
/// here because the stage names no scene.
pub(crate) fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

/// One frame's pictures and records, the swap it waits on and the hold's line, reserved once.
pub struct FrameBuf {
    pictures: Vec<Picture>,
    records: Vec<Record>,
    swap: Option<Swap>,
    line: LineBuf,
    pub(crate) hold_paint: Option<Result<HoldPaint, ()>>,
    most: [usize; 2],
}

impl FrameBuf {
    /// Bytes one buffer reserves, boxed.
    pub const BYTES: usize = size_of::<Self>()
        + PICTURES * size_of::<Picture>()
        + RECORDS * size_of::<Record>()
        + ROUND_POINTS * LineBuf::SAMPLE_BYTES;
    /// Bytes one of the stage's lists reserves.
    pub(crate) const STAGE_BYTES: usize =
        size_of::<Self>() + UPLOADED * size_of::<Picture>() + STAGE_RECORDS * size_of::<Record>();

    /// Reserves room for every picture of a frame, all their records and a hold's line.
    pub fn new() -> Self {
        Self {
            line: LineBuf::with_capacity(ROUND_POINTS),
            ..Self::reserving(PICTURES, RECORDS)
        }
    }

    fn reserving(pictures: usize, records: usize) -> Self {
        Self {
            pictures: Vec::with_capacity(pictures),
            records: Vec::with_capacity(records),
            swap: None,
            line: LineBuf::with_capacity(0),
            hold_paint: None,
            most: [pictures, records],
        }
    }

    /// The swap this frame waits on.
    pub(crate) fn swap(&self) -> Option<Swap> {
        self.swap
    }

    /// Names the swap this frame waits on; [`FrameBuf::clear`] forgets it.
    pub fn set_swap(&mut self, swap: Option<Swap>) {
        self.swap = swap;
    }

    /// The hold's line this frame carries.
    pub(crate) fn line(&self) -> &LineBuf {
        &self.line
    }

    /// Carries `line`, its revision included, in the room this buffer reserved.
    pub(crate) fn set_line(&mut self, line: &LineBuf) {
        self.line.width = line.width;
        self.line.revision = line.revision;
        self.line.hold = line.hold;
        self.line.samples.clear();
        self.line.samples.extend_from_slice(&line.samples);
    }

    /// The pictures listed so far, in the order they were written.
    pub fn pictures(&self) -> &[Picture] {
        &self.pictures
    }

    /// The backing cards of these pictures, in their order: what the stage's slot must hold
    /// while this list draws.
    pub(crate) fn backings(&self) -> [Option<Card>; MAX_VISIBLE_SCENES] {
        let mut cards = [None; MAX_VISIBLE_SCENES];
        for (place, backing) in cards
            .iter_mut()
            .zip(self.pictures.iter().filter_map(|picture| picture.backing))
        {
            *place = Some(backing);
        }
        cards
    }

    /// Whether picture `at`'s plate draws: it has one, and no earlier picture that draws ink
    /// has a card it would cover. A placement that could not make room overlaps an older
    /// drawing, but the newer plate must not hide what it overlapped.
    pub(crate) fn plate_draws(&self, picture: &Picture) -> bool {
        let Some(at) = self
            .pictures
            .iter()
            .position(|listed| listed.first == picture.first)
        else {
            return false;
        };
        if picture.backing.is_none() {
            return false;
        }
        let Some(card) = picture.card else {
            return false;
        };
        !self.pictures[..at].iter().any(|older| {
            older.card.is_some_and(|older| overlaps(older, card))
                && self
                    .records(older)
                    .iter()
                    .any(|record| record.opacity > 0.0 && record.draw.is_finite())
        })
    }

    /// A listed picture's records, in paint order.
    pub fn records(&self, picture: &Picture) -> &[Record] {
        let start = usize::try_from(picture.first).unwrap_or(usize::MAX);
        let len = usize::try_from(picture.count).unwrap_or(0);
        self.records
            .get(start..start.saturating_add(len))
            .unwrap_or(&[])
    }

    /// The records of `pictures`, consecutive listed pictures, and the first one's place.
    pub(super) fn span(&self, pictures: &[Picture]) -> (u32, &[Record]) {
        let (Some(first), Some(last)) = (pictures.first(), pictures.last()) else {
            return (0, &[]);
        };
        let start = usize::try_from(first.first).unwrap_or(usize::MAX);
        let end = usize::try_from(last.first.saturating_add(last.count)).unwrap_or(0);
        (first.first, self.records.get(start..end).unwrap_or(&[]))
    }

    /// Empties the buffer for the next frame, keeping its reservations, and forgets its swap.
    pub fn clear(&mut self) {
        self.pictures.clear();
        self.records.clear();
        self.swap = None;
        self.hold_paint = None;
    }

    /// Appends a picture's records with `write`, and lists the picture under `hold` if it wrote
    /// any. On an error, nothing `write` appended stays and no picture is listed.
    pub(crate) fn picture(
        &mut self,
        scene: SceneId,
        geometry: GeometryId,
        hold: Option<Instant>,
        card: Option<Carded>,
        screen: Option<f32>,
        write: impl FnOnce(&mut Records<'_>) -> Result<(), Failure>,
    ) -> Result<bool, Failure> {
        let start = self.records.len();
        let [most_pictures, most_records] = self.most;
        let listed = write(&mut Records(&mut self.records, most_records))
            .map(|()| self.records.len() - start)
            .and_then(|count| {
                if count == 0 {
                    return Ok(false);
                }
                let (backing, card) =
                    card.map_or((None, None), |card| (card.backing, Some(card.card)));
                let picture = Picture {
                    scene,
                    geometry,
                    hold,
                    screen,
                    first: index(start)?,
                    count: index(count)?,
                    backing,
                    card,
                };
                push(&mut self.pictures, most_pictures, picture).map(|()| true)
            });
        if listed.is_err() {
            self.records.truncate(start);
        }
        listed
    }
}

/// The stage's lists.
impl FrameBuf {
    /// Reserves a stage list: a picture for each geometry slot and the records they can hold.
    pub(super) fn staged() -> Self {
        Self::reserving(UPLOADED, STAGE_RECORDS)
    }

    /// Appends `picture` of `from` with its records, after this buffer's own, under `hold`.
    ///
    /// # Errors
    /// [`Failure::Build`] past this buffer's pictures or records; it is then as it was.
    pub(super) fn carry(
        &mut self,
        from: &Self,
        picture: &Picture,
        hold: Option<Instant>,
    ) -> Result<(), Failure> {
        let [most_pictures, most_records] = self.most;
        let records = from.records(picture);
        let start = self.records.len();
        if self.pictures.len() >= most_pictures || start + records.len() > most_records {
            return Err(Failure::Build);
        }
        let carried = Picture {
            hold,
            first: index(start)?,
            ..*picture
        };
        self.records.extend_from_slice(records);
        self.pictures.push(carried);
        Ok(())
    }

    /// Keeps each picture `kept` answers for, under the hold it answers, with its records moved
    /// down so none is left between them. Whether any picture left.
    pub(super) fn retain(&mut self, mut kept: impl FnMut(&Picture) -> Option<Picture>) -> bool {
        let before = self.pictures.len();
        let mut end = 0;
        let mut placed = 0;
        for at in 0..before {
            let picture = self.pictures[at];
            let Some(stays) = kept(&picture) else {
                continue;
            };
            let start = usize::try_from(picture.first).unwrap_or(usize::MAX);
            let len = usize::try_from(picture.count).unwrap_or(0);
            self.records.copy_within(start..start + len, end);
            self.pictures[placed] = Picture {
                hold: stays.hold,
                first: u32::try_from(end).unwrap_or(u32::MAX),
                ..picture
            };
            end += len;
            placed += 1;
        }
        self.pictures.truncate(placed);
        self.records.truncate(end);
        placed < before
    }
}

impl FrameBuf {
    /// The buffers' addresses and capacities, which a write must leave as they were.
    #[cfg(test)]
    pub(crate) fn reservation(&self) -> [usize; 4] {
        [
            self.pictures.as_ptr().addr(),
            self.pictures.capacity(),
            self.records.as_ptr().addr(),
            self.records.capacity(),
        ]
    }

    /// The records it holds, a refused picture's included if they were not rolled back.
    #[cfg(test)]
    pub(crate) fn record_count(&self) -> usize {
        self.records.len()
    }

    /// Fills the records with copies of `record` up to `len`, as if earlier pictures held them.
    #[cfg(test)]
    pub(crate) fn fill_records(&mut self, record: Record, len: usize) {
        self.records.resize(len, record);
    }

    /// The bytes its buffers really reserve.
    #[cfg(test)]
    pub(crate) fn reserved(&self) -> usize {
        size_of::<Self>()
            + self.pictures.capacity() * size_of::<Picture>()
            + self.records.capacity() * size_of::<Record>()
            + self.line.reserved()
    }
}

impl Default for FrameBuf {
    fn default() -> Self {
        Self::new()
    }
}

/// Counts only: records carry the drawing's poses.
impl fmt::Debug for FrameBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameBuf")
            .field("pictures", &self.pictures.len())
            .field("records", &self.records.len())
            .field("line", &self.line)
            .finish_non_exhaustive()
    }
}

/// The record list of the picture being written; it can't grow past its buffer's most.
pub(crate) struct Records<'a>(&'a mut Vec<Record>, usize);

impl Records<'_> {
    pub(crate) fn push(&mut self, record: Record) -> Result<(), Failure> {
        push(self.0, self.1, record)
    }
}

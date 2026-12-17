//! A frame's records: a header per picture and one record per paint item, in buffers reserved
//! once for four pictures of a full scene each, or for a stage list's five geometry slots.
//! Writing them never allocates.

use std::{fmt, time::Instant};

use kumochi_protocol::message::SceneId;

use super::{Color, Failure, GeometryId, index, push};
use crate::limits::{PICTURES, RECORDS, ROUND_POINTS, ROUND_WIDTH, STAGE_RECORDS, UPLOADED};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    /// The scene it shows.
    pub scene: SceneId,
    /// The geometry its records index.
    pub geometry: GeometryId,
    /// When a frozen picture leaves though nothing else removes it; none for a live picture.
    pub hold: Option<Instant>,
    /// Its first record's place in the frame.
    pub(super) first: u32,
    count: u32,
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
    /// When each point is, in whole milliseconds from the line's start, in step with `points`:
    /// the shader fades each against `now`.
    pub born: &'a [u32],
    /// The clock the fade is drawn at, in whole milliseconds from the line's start.
    pub now: u32,
    /// Its edge's width, at most [`ROUND_WIDTH`]; its core is three fifths of that.
    pub width: f32,
    /// How long a point takes to fade out, in milliseconds: the shell's one fade constant.
    pub fade: u32,
}

/// A hold line as a buffer keeps it: its points, when they are, its clock and its width.
pub(crate) type LineView<'a> = (&'a [[f32; 2]], &'a [u32], u32, f32, u32);

/// A hold's line in a buffer reserved once, and the revision each reshaping moves.
pub(crate) struct LineBuf {
    points: Vec<[f32; 2]>,
    /// When each point is, in step with `points`.
    born: Vec<u32>,
    /// The clock the fade is drawn at.
    now: u32,
    /// How long a point takes to fade out, in milliseconds.
    fade: u32,
    /// None while there is no line.
    width: Option<f32>,
    /// Moves when the points, their times or the width do, so a clock-only change reuses
    /// the tessellation.
    revision: u64,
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
    pub(crate) fn with_capacity(points: usize) -> Self {
        Self {
            points: Vec::with_capacity(points),
            born: Vec::with_capacity(points),
            now: 0,
            fade: 0,
            width: None,
            revision: 0,
        }
    }

    /// Takes `line`, or no line for one past a round line's caps or with a point not finite;
    /// whether that changed it. Its revision moves when the points, their times or the width
    /// do, and not for the clock alone.
    pub(crate) fn set(&mut self, line: Option<Line<'_>>) -> bool {
        let line = line.filter(|line| {
            line.points.len() <= ROUND_POINTS
                && line.born.len() == line.points.len()
                && (0.0..=ROUND_WIDTH).contains(&line.width)
                && line.points.iter().flatten().all(|at| at.is_finite())
        });
        let (points, born, now, width, fade) =
            line.map_or((&[][..], &[][..], 0, None, 0), |line| {
                (
                    line.points,
                    line.born,
                    line.now,
                    Some(line.width),
                    line.fade,
                )
            });
        let reshaped = self.points[..] != *points || self.born[..] != *born || self.width != width;
        if !reshaped && self.now == now && self.fade == fade {
            return false;
        }
        self.points.clear();
        self.points.extend_from_slice(points);
        self.born.clear();
        self.born.extend_from_slice(born);
        self.now = now;
        self.fade = fade;
        self.width = width;
        if reshaped {
            self.revision += 1;
        }
        true
    }

    /// Carries `line`'s points, their times, its clock, width and revision, in the room
    /// reserved for them.
    pub(crate) fn copy_from(&mut self, line: &LineBuf) {
        self.points.clear();
        self.points.extend_from_slice(&line.points);
        self.born.clear();
        self.born.extend_from_slice(&line.born);
        self.now = line.now;
        self.fade = line.fade;
        self.width = line.width;
        self.revision = line.revision;
    }

    /// The line's points, when they are, its clock and its width; none without one.
    pub(crate) fn get(&self) -> Option<LineView<'_>> {
        self.width
            .map(|width| (&self.points[..], &self.born[..], self.now, width, self.fade))
    }

    /// Draws it at `now` from now on.
    pub(crate) fn set_clock(&mut self, now: u32) {
        self.now = now;
    }

    /// How long a point takes to fade out, in milliseconds.
    pub(crate) fn fade(&self) -> u32 {
        self.fade
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// The clock the fade is drawn at.
    pub(crate) fn now(&self) -> u32 {
        self.now
    }

    /// The bytes its points and their times really reserve.
    #[cfg(test)]
    pub(crate) fn reserved(&self) -> usize {
        self.points.capacity() * size_of::<[f32; 2]>() + self.born.capacity() * size_of::<u32>()
    }
}

/// Counts only: the points are the pointer's path.
impl fmt::Debug for LineBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LineBuf")
            .field("points", &self.points.len())
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

/// One frame's pictures and records, the swap it waits on and the hold's line, reserved once.
pub struct FrameBuf {
    pictures: Vec<Picture>,
    records: Vec<Record>,
    swap: Option<Swap>,
    line: LineBuf,
    most: [usize; 2],
}

impl FrameBuf {
    /// Bytes one buffer reserves, boxed.
    pub const BYTES: usize = size_of::<Self>()
        + PICTURES * size_of::<Picture>()
        + RECORDS * size_of::<Record>()
        + ROUND_POINTS * (size_of::<[f32; 2]>() + size_of::<u32>());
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
        self.line.copy_from(line);
    }

    /// The pictures listed so far, in the order they were written.
    pub fn pictures(&self) -> &[Picture] {
        &self.pictures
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
    }

    /// Appends a picture's records with `write`, and lists the picture under `hold` if it wrote
    /// any. On an error, nothing `write` appended stays.
    pub(crate) fn picture(
        &mut self,
        scene: SceneId,
        geometry: GeometryId,
        hold: Option<Instant>,
        write: impl FnOnce(&mut Records<'_>) -> Result<(), Failure>,
    ) -> Result<bool, Failure> {
        let start = self.records.len();
        let written = self.write_picture(scene, geometry, hold, start, write);
        if written.is_err() {
            self.records.truncate(start);
        }
        written
    }

    fn write_picture(
        &mut self,
        scene: SceneId,
        geometry: GeometryId,
        hold: Option<Instant>,
        start: usize,
        write: impl FnOnce(&mut Records<'_>) -> Result<(), Failure>,
    ) -> Result<bool, Failure> {
        let [most_pictures, most_records] = self.most;
        write(&mut Records(&mut self.records, most_records))?;
        let count = self.records.len() - start;
        if count == 0 {
            return Ok(false);
        }
        let picture = Picture {
            scene,
            geometry,
            hold,
            first: index(start)?,
            count: index(count)?,
        };
        push(&mut self.pictures, most_pictures, picture)?;
        Ok(true)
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
            + self.line.points.capacity() * size_of::<[f32; 2]>()
            + self.line.born.capacity() * size_of::<u32>()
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

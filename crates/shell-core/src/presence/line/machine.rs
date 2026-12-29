//! What one row of a hit mask holds, and what an update to the mask did.

/// The most owned `[left, right)` column spans one hit-mask row holds: two shapes, each with
/// its current and previous snapshot.
pub const ROW_SPANS: usize = 4;
/// One screen row's owned columns.
pub type RowSpans = [Option<[i32; 2]>; ROW_SPANS];

/// What one mask update did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskUpdate {
    /// No pixel changed, so Windows wasn't called.
    Unchanged,
    /// Pixels changed in place.
    Shape,
    /// The proxy moved or resized, with its pixels, in the same call.
    Moved,
}

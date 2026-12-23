//! Perching Kumo on another app's title bar: the caption a drop counts on, and where the perch
//! sits. Pure geometry; the window reads are in `platform::host`.

mod caption;
mod place;
mod seat;
mod target;

pub use caption::{WindowTarget, drop_target};
pub use place::{Extents, Placement};
pub(crate) use place::{Spot, stand};
pub use seat::{Answer, Reading, Seat, seat_target};
#[cfg(any(test, feature = "test-support"))]
pub use target::fixture as target_fixtures;
pub use target::{Check, Drop, Targeting};

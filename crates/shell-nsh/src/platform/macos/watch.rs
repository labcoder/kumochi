//! The Mac's screen watch, cursor, displays and backdrop: dormant, so nothing on the screen is
//! watched and the dock stays Solid.

use super::Mac;
use crate::platform::dormant::DormantWatch;

impl DormantWatch for Mac {}

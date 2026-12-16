//! The Mac's open-at-login entry: dormant, so General shows no row and nothing asks the system.

use super::Mac;
use crate::platform::dormant::DormantLogin;

impl DormantLogin for Mac {}

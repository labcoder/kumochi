//! The models behind the presence: what the dock wants, the dock's placements, the drag owner, the drawing host, the
//! capture exclusion's lease, Kumo, the frame pacing, the dock line's machine, the perch rules, the pull, the layout, the roles, the surface
//! bindings, the thread selection and the tray menu.

pub mod carry;
pub mod desktop;
pub mod dock;
pub mod drag;
pub mod drawing_host {
    pub mod machine;
}
#[expect(
    clippy::as_conversions,
    reason = "eight fixed semantic slot discriminants index the fixed receipt array"
)]
pub mod exclusion {
    pub mod machine;
}
pub mod frame_rate;
pub mod geometry;
pub mod issue_review {
    pub mod machine;
}
pub mod kumo;
pub mod line {
    pub mod machine;
}
pub mod messages {
    pub mod consent {
        pub mod machine;
    }
    #[cfg(test)]
    mod tests {
        mod issues {
            mod consent;
        }
    }
}
pub mod navigation;
pub mod perch;
pub mod pull_dock {
    pub mod machine;
}
pub mod pull_picture {
    pub mod machine;
}
pub mod pulling;
pub mod role;
pub mod stage {
    pub mod admission;
    pub mod machine;
}
pub mod surface;
pub mod teardown;
pub mod thread_selection;
pub mod tray;
pub mod typing;
pub mod wanted;

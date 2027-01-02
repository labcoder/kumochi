use kumochi_protocol::message::{DockPosition, MaxFrameRate};

use super::Settings;
use crate::presence::geometry::Position;
use crate::strings::Text;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockPositionPicker {
    Named(usize),
    Custom { nearest: Text },
}

impl Settings {
    /// The frame rate radios in order: Automatic, then every cap.
    pub fn frame_rate_options() -> impl Iterator<Item = MaxFrameRate> {
        std::iter::once(MaxFrameRate::AUTOMATIC).chain(
            MaxFrameRate::CAPS
                .into_iter()
                .filter_map(|fps| MaxFrameRate::cap(fps).ok()),
        )
    }

    /// The radio showing the newest choice, queued or saved: Kit gives a checked radio no click
    /// handler, so showing the saved cap while a new one is queued would swallow a quick reversal.
    pub fn frame_rate_index(&self) -> usize {
        self.max_frame_rate_choice()
            .and_then(|choice| Self::frame_rate_options().position(|rate| rate == choice))
            .unwrap_or_default()
    }

    /// The cap behind the radio at this index, if it exists.
    pub fn frame_rate_at(index: usize) -> Option<MaxFrameRate> {
        Self::frame_rate_options().nth(index)
    }

    /// The dock position cells in grid order, with their caption tokens.
    pub fn dock_position_options() -> impl Iterator<Item = (DockPosition, Text)> {
        DockPosition::ALL.into_iter().zip(Text::POSITIONS)
    }

    pub fn dock_position_picker(&self) -> Option<DockPositionPicker> {
        let choice = self.dock_position_choice()?;
        let index = Position::from(choice).standard_index();
        if matches!(choice, DockPosition::Along { .. }) {
            let nearest = *Text::POSITIONS.get(index)?;
            Some(DockPositionPicker::Custom { nearest })
        } else {
            Some(DockPositionPicker::Named(index))
        }
    }

    /// The checked dock position cell, using the nearest named position for an along-edge choice.
    pub fn dock_position_index(&self) -> Option<usize> {
        self.dock_position_choice()
            .map(|choice| Position::from(choice).standard_index())
    }
}

#[cfg(test)]
mod tests;

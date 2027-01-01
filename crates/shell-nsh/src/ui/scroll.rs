//! What the engine's scrolling means to a list that loads more at its edges.

use nsh_core::{Points, WheelEvent};

/// The engine moves a list no nearer to a clamp than half a point, so an edge is in view from there.
pub(crate) const CLAMP: f32 = 0.5;

/// How far a wheel or touchpad event asks a vertical list to scroll, whether or not it can move:
/// nothing for a zoom or a sideways scroll.
pub(crate) fn vertical(event: &WheelEvent) -> Option<Points> {
    let (x, y) = event.delta.xy();
    (!event.modifiers.ctrl && !event.modifiers.shift && y.abs() > x.abs()).then_some(Points(y))
}

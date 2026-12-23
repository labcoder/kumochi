//! What fits a model on this computer: its server's context size, shared between the request and
//! the answer, and the drawing tool a request that size is offered.

use super::bound::tool_bytes;
use super::{BOUND, Origin, ToolSchema};
use crate::connections::chat::request::MAX_OUTPUT_TOKENS;
use crate::engines::DRAW;

/// The size a server that reports none is taken to have: Ollama's default on a small computer.
const ASSUMED: u32 = 4_096;
/// A token's worth of a request's JSON, low so an estimate sends too little rather than too much
/// [guess].
const BYTES_PER_TOKEN: usize = 3;
const SMALL_DRAW: &str = include_str!("../../prompts/draw-local.md");

/// A local server's context size, in tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window(u32);

impl Window {
    /// The size its server `reported`, if it did.
    pub(crate) fn of(reported: Option<u32>) -> Self {
        Self(reported.filter(|&size| size > 0).unwrap_or(ASSUMED))
    }

    /// The most tokens an answer may take: a quarter of the context, up to [`MAX_OUTPUT_TOKENS`].
    pub(crate) fn answer(self) -> u32 {
        (self.0 / 4).clamp(1, MAX_OUTPUT_TOKENS)
    }

    /// What a request of `origin` may hold: the rest of the context.
    pub(crate) fn limits(self, origin: Origin) -> Limits {
        let left = usize::try_from(self.0 - self.answer().min(self.0)).unwrap_or(usize::MAX);
        let bound = left.saturating_mul(BYTES_PER_TOKEN).min(BOUND);
        Limits {
            bound,
            draw: drawing(origin, bound),
        }
    }
}

/// How large a local request may be, and how it's told to draw, if it may.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// The most bytes of JSON, everything included.
    pub(crate) bound: usize,
    pub(crate) draw: Option<ToolSchema>,
}

/// The one place that picks the drawing tool a local request of at most `bound` bytes is offered:
/// none once its description would take over half of it.
fn drawing(origin: Origin, bound: usize) -> Option<ToolSchema> {
    let fits = |tool: &ToolSchema| tool_bytes(tool) <= bound / 2;
    super::tools(origin)
        .into_iter()
        .find(|tool| tool.name == DRAW)
        .filter(fits)
        .or_else(|| {
            let small = ToolSchema {
                name: DRAW,
                description: SMALL_DRAW,
                parameters: serde_json::from_str(include_str!("../../prompts/draw-local.json"))
                    .expect("the compact draw schema is JSON"),
            };
            fits(&small).then_some(small)
        })
}

pub(crate) fn is_small_draw(tool: &ToolSchema) -> bool {
    tool.name == DRAW && tool.description == SMALL_DRAW
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer's share, the request's bytes and whether it may draw, at each size that matters.
    #[test]
    fn a_context_is_shared_between_the_request_and_its_answer() {
        for (reported, answer, bound, draws) in [
            (None, 1_024, 9_216, true),
            (Some(0), 1_024, 9_216, true),
            (Some(1), 1, 0, false),
            (Some(256), 64, 576, false),
            (Some(4_096), 1_024, 9_216, true),
            (Some(16_384), 4_096, 36_864, true),
            (Some(32_768), 4_096, 86_016, true),
            (Some(262_144), 4_096, BOUND, true),
            (Some(u32::MAX), 4_096, BOUND, true),
        ] {
            let window = Window::of(reported);
            let limits = window.limits(Origin::Kumo);
            assert_eq!(
                (window.answer(), limits.bound, limits.draw.is_some()),
                (answer, bound, draws),
                "{reported:?}"
            );
        }
    }

    #[test]
    fn a_local_draw_offer_counts_its_description_and_schema_before_picking() {
        let full = super::super::tools(Origin::Kumo)
            .into_iter()
            .find(|tool| tool.name == DRAW)
            .expect("full draw offer");
        let small = Window::of(None)
            .limits(Origin::Kumo)
            .draw
            .expect("compact draw");
        assert!(is_small_draw(&small));
        let arguments = small.parameters["properties"]
            .as_object()
            .expect("properties");
        assert_eq!(
            arguments.keys().map(String::as_str).collect::<Vec<_>>(),
            ["alt", "links", "redraw", "shapes"]
        );
        assert_eq!(arguments["redraw"]["type"], "boolean");
        let small_bound = tool_bytes(&small) * 2;
        let full_bound = tool_bytes(&full) * 2;
        assert_eq!(drawing(Origin::Kumo, small_bound - 1), None);
        assert_eq!(drawing(Origin::Kumo, small_bound), Some(small.clone()));
        assert_eq!(drawing(Origin::Kumo, full_bound - 1), Some(small));
        assert_eq!(drawing(Origin::Kumo, full_bound), Some(full));
    }
}

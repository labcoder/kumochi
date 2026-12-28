//! The chat models Kumochi suggests for this computer, from lightest to strongest, and which of them
//! its memory holds (docs/development/engines.md, "The local tiers").

use crate::message::OllamaModel;
use serde::{Deserialize, Serialize};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// The graphics memory the reference machine's desktop used with no model loaded [measured].
const DESKTOP: u64 = 1_557 * MIB;

/// The local models that passed the drawing test, each by the exact id its server lists it under
/// (docs/development/engines.md, "Which local models draw").
const DRAWS: [&str; 2] = ["gemma4:12b", OllamaModel::Balanced.tag()];

/// Whether the local model listed as exactly `id` may be offered drawing.
#[must_use]
pub fn draws(id: &str) -> bool {
    DRAWS.contains(&id)
}

/// One suggested chat model, ordered from lightest to strongest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum LocalTier {
    /// LFM3-VL-2B (`Q4_K_M`), which runs on the processor.
    Light,
    /// Gemma 4 12B (`Q4_K_M`).
    Balanced,
    /// Inkling 2 Mini (`UD-Q2_K_XL`).
    Strong,
}

/// The memory a computer has for a model: what's installed, not what's free now, so a suggestion
/// doesn't move while another app uses some.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Memory {
    /// The bytes on its largest graphics card, or 0 without one.
    Graphics(u64),
    /// The bytes its processor and graphics share, as on Apple silicon.
    Unified(u64),
    /// It couldn't be read.
    Unknown,
}

impl LocalTier {
    /// Every tier, lightest first.
    const ALL: [Self; 3] = [Self::Light, Self::Balanced, Self::Strong];

    /// The tier whose model a server shows as `name`, in any case: the measured file's name, its
    /// Hugging Face name, or a name Ollama lists the same quantization under. The name is all that's
    /// compared, never the file.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        let name = name.strip_prefix("hf.co/").unwrap_or(name);
        Self::ALL.into_iter().find(|tier| {
            let names: &[&str] = match tier {
                Self::Light => &[
                    "LFM3-VL-2B-Q4_K_M.gguf",
                    "LiquidAI/LFM3-VL-2B-GGUF:Q4_K_M",
                    "lfm3-vl:2b",
                    OllamaModel::Light.tag(),
                ],
                Self::Balanced => &[
                    "gemma-4-12b-it-Q4_K_M.gguf",
                    "unsloth/gemma-4-12b-it-GGUF:Q4_K_M",
                    "gemma4:12b",
                    OllamaModel::Balanced.tag(),
                ],
                Self::Strong => &[
                    "Inkling-2-Mini-UD-Q2_K_XL.gguf",
                    "unsloth/Inkling-2-Mini-GGUF:UD-Q2_K_XL",
                ],
            };
            names.iter().any(|known| known.eq_ignore_ascii_case(name))
        })
    }

    /// Whether this tier's model has run on a computer with `memory` like it: the reference machine's
    /// card, a 24 GiB one that reads as 24,326 MiB, or no card at all for the one on the processor.
    /// None has run on a Mac.
    #[must_use]
    pub const fn tried(self, memory: Memory) -> bool {
        match memory {
            Memory::Graphics(bytes) => matches!(self, Self::Light) || bytes >= 23 * GIB,
            Memory::Unified(_) => false,
            Memory::Unknown => matches!(self, Self::Light),
        }
    }

    /// Whether `memory` holds this tier's model at a 32K context beside the desktop.
    const fn fits(self, memory: Memory) -> bool {
        // Graphics: the model's use on a 24 GiB card [measured]. Unified: nothing was run on a
        // Mac [guess].
        let (graphics, unified) = match self {
            Self::Light => return true,
            Self::Balanced => (8_468 * MIB + DESKTOP, 24 * GIB),
            Self::Strong => (14_080 * MIB + DESKTOP, 32 * GIB),
        };
        match memory {
            Memory::Graphics(bytes) => bytes >= graphics,
            Memory::Unified(bytes) => bytes >= unified,
            Memory::Unknown => false,
        }
    }
}

/// The tiers to offer on a computer with `memory`, lightest first and never empty. The last is the
/// default, and no tier above it is offered.
#[must_use]
pub fn fitting(memory: Memory) -> &'static [LocalTier] {
    let above = LocalTier::ALL.iter().position(|tier| !tier.fits(memory));
    &LocalTier::ALL[..above.unwrap_or(LocalTier::ALL.len())]
}

#[cfg(test)]
mod tests {
    use super::LocalTier::{Balanced, Light, Strong};
    use super::Memory::{Graphics, Unified, Unknown};
    use super::*;

    #[test]
    fn every_tier_up_to_the_heaviest_that_fits_is_offered_and_none_above() {
        let cases: [(Memory, &[LocalTier]); 13] = [
            (Unknown, &[Light]),
            (Graphics(0), &[Light]),
            (Graphics(10_511_974_399), &[Light]),
            (Graphics(10_511_974_400), &[Light, Balanced]),
            (Graphics(11 * GIB), &[Light, Balanced]),
            (Graphics(16_396_582_911), &[Light, Balanced]),
            (Graphics(16_396_582_912), &[Light, Balanced, Strong]),
            (Graphics(24 * GIB), &[Light, Balanced, Strong]),
            (Unified(8 * GIB), &[Light]),
            (Unified(25_769_803_775), &[Light]),
            (Unified(25_769_803_776), &[Light, Balanced]),
            (Unified(34_359_738_367), &[Light, Balanced]),
            (Unified(34_359_738_368), &[Light, Balanced, Strong]),
        ];
        for (memory, offered) in cases {
            assert_eq!(fitting(memory), offered, "{memory:?}");
        }
    }

    #[test]
    fn a_tier_is_tried_only_on_a_card_like_the_reference_machines() {
        for (memory, tried) in [
            (Unknown, [true, false, false]),
            (Graphics(0), [true, false, false]),
            (Graphics(16 * GIB), [true, false, false]),
            (Graphics(23 * GIB - 1), [true, false, false]),
            (Graphics(24_326 * MIB), [true; 3]),
            (Graphics(32 * GIB), [true; 3]),
            (Unified(64 * GIB), [false; 3]),
        ] {
            assert_eq!(
                LocalTier::ALL.map(|tier| tier.tried(memory)),
                tried,
                "{memory:?}"
            );
        }
    }

    #[test]
    fn only_the_exact_name_that_passed_may_draw() {
        assert!(draws("gemma4:12b"));
        assert!(draws("gemma4:12b-it-q4_K_M"));
        for name in [
            "",
            "Gemma4:12b",
            "gemma4:12b ",
            "gemma4:12b:local",
            "gemma4:12b-it-q4_k_m",
            "gemma4",
            "someone/gemma4:12b",
            "gemma-4-12b-it-Q4_K_M.gguf",
            "ministral-3:3b",
            "lfm3-vl:2b",
        ] {
            assert!(!draws(name), "{name}");
        }
    }

    #[test]
    fn a_tier_is_known_by_its_exact_names_in_any_case() {
        for (name, tier) in [
            ("LFM3-VL-2B-Q4_K_M.gguf", Some(Light)),
            ("hf.co/LiquidAI/LFM3-VL-2B-GGUF:Q4_K_M", Some(Light)),
            ("lfm3-vl:2b", Some(Light)),
            ("gemma4:12b", Some(Balanced)),
            ("hf.co/unsloth/gemma-4-12b-it-gguf:q4_k_m", Some(Balanced)),
            ("unsloth/gemma-4-12b-it-GGUF:Q4_K_M", Some(Balanced)),
            ("inkling-2-mini-ud-q2_k_xl.gguf", Some(Strong)),
            ("hf.co/unsloth/Inkling-2-Mini-GGUF:UD-Q2_K_XL", Some(Strong)),
            ("", None),
            ("hf.co/", None),
            ("gemma4", None),
            ("gemma4:12b-it-q8_0", None),
            ("someone/gemma4:12b", None),
            ("gemma-4-12b-it-Q8_0.gguf", None),
            ("inkling-2-mini", None),
            ("inkling-2-mini:latest", None),
            ("Inkling-2-Mini-UD-Q4_K_XL.gguf", None),
        ] {
            assert_eq!(LocalTier::named(name), tier, "{name}");
        }
    }
}

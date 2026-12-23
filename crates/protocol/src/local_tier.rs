//! The chat models Kumochi suggests for this computer, from lightest to strongest, and which of them
//! its memory holds (docs/development/engines.md, "The local tiers").

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// The graphics memory the reference machine's desktop used with no model loaded [measured].
const DESKTOP: u64 = 1_557 * MIB;

/// One suggested chat model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
}

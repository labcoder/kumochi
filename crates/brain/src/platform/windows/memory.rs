//! The graphics memory this computer has for a local model.

use kumochi_protocol::local_tier::Memory;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIFactory1,
};

/// The dedicated memory of the largest graphics card. A model runs on one card, so several don't add
/// up.
// shortcut: graphics that share the computer's memory can report a little as dedicated, too little to change a tier; ask Direct3D whether a card shares it before showing this number.
pub(crate) fn installed_memory() -> Memory {
    largest_card().map_or(Memory::Unknown, Memory::Graphics)
}

fn largest_card() -> windows::core::Result<u64> {
    // SAFETY: The call takes no input, and the wrapper owns the factory it returns.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }?;
    let mut largest = 0;
    for index in 0.. {
        // SAFETY: `factory` is live, and an index past the last adapter is an error, not a fault.
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            adapter => adapter?,
        };
        // SAFETY: `adapter` is live, and the wrapper owns the description it fills.
        let card = unsafe { adapter.GetDesc1() }?;
        if card.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0.cast_unsigned() == 0 {
            largest = largest.max(u64::try_from(card.DedicatedVideoMemory).unwrap_or(0));
        }
    }
    Ok(largest)
}

#[cfg(test)]
#[test]
fn the_graphics_cards_are_read() {
    assert!(matches!(installed_memory(), Memory::Graphics(_)));
}

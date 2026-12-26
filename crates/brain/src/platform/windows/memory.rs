//! The graphics memory this computer has, and how much of it every program together uses.

use kumochi_protocol::local_tier::Memory;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND,
    IDXGIFactory1,
};
use windows_sys::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_LARGE, PDH_HQUERY, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};

use crate::voice_gpu::memory::only_fit;

/// The dedicated memory of the largest graphics card. A model runs on one card, so several don't add
/// up.
// shortcut: graphics that share the computer's memory can report a little as dedicated, too little to change a tier; ask Direct3D whether a card shares it before showing this number.
pub(crate) fn installed_memory() -> Memory {
    largest_card().map_or(Memory::Unknown, Memory::Graphics)
}

fn largest_card() -> windows::core::Result<u64> {
    Ok(cards()?.iter().map(size).max().unwrap_or(0))
}

fn size(card: &DXGI_ADAPTER_DESC1) -> u64 {
    u64::try_from(card.DedicatedVideoMemory).unwrap_or(0)
}

/// The bytes free on the card the GPU voice would use, whichever program uses the rest, or `None`
/// if the card isn't certain or Windows doesn't say. The first read in a process can be slow.
pub(crate) fn free_card_memory() -> Option<u64> {
    let cards = cards().ok()?;
    let (luid, size) = only_fit(cards.iter().map(|card| (card.AdapterLuid, size(card))))?;
    let path = format!(
        r"\GPU Adapter Memory(luid_0x{:08X}_0x{:08X}_phys_0)\Dedicated Usage",
        luid.HighPart, luid.LowPart
    );
    Some(size.saturating_sub(counter(&path)?))
}

/// The value now of the performance counter at `path`, named in English.
fn counter(path: &str) -> Option<u64> {
    struct Query(PDH_HQUERY);
    impl Drop for Query {
        fn drop(&mut self) {
            // SAFETY: The query was opened, and is closed only here.
            unsafe { PdhCloseQuery(self.0) };
        }
    }
    let path: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let (mut query, mut counter) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: A null source means live data, and `query` is writable.
    if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &raw mut query) } != 0 {
        return None;
    }
    let query = Query(query);
    // SAFETY: The query is open, `path` is NUL-terminated and `counter` is writable.
    if unsafe { PdhAddEnglishCounterW(query.0, path.as_ptr(), 0, &raw mut counter) } != 0 {
        return None;
    }
    // SAFETY: The query is open.
    if unsafe { PdhCollectQueryData(query.0) } != 0 {
        return None;
    }
    let mut value = PDH_FMT_COUNTERVALUE::default();
    // SAFETY: `counter` belongs to the open query, the type isn't asked for and `value` is writable.
    let read = unsafe {
        PdhGetFormattedCounterValue(counter, PDH_FMT_LARGE, std::ptr::null_mut(), &raw mut value)
    };
    if read != 0 {
        return None;
    }
    // SAFETY: A successful call asked for `PDH_FMT_LARGE` filled `largeValue`.
    u64::try_from(unsafe { value.Anonymous.largeValue }).ok()
}

/// Every graphics card but the software one.
fn cards() -> windows::core::Result<Vec<DXGI_ADAPTER_DESC1>> {
    // SAFETY: The call takes no input, and the wrapper owns the factory it returns.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }?;
    let mut cards = Vec::new();
    for index in 0.. {
        // SAFETY: `factory` is live, and an index past the last adapter is an error, not a fault.
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            adapter => adapter?,
        };
        // SAFETY: `adapter` is live, and the wrapper owns the description it fills.
        let card = unsafe { adapter.GetDesc1() }?;
        if card.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0.cast_unsigned() == 0 {
            cards.push(card);
        }
    }
    Ok(cards)
}

#[cfg(test)]
#[test]
fn the_graphics_cards_are_read() {
    assert!(matches!(installed_memory(), Memory::Graphics(_)));
}

/// Every Windows has this counter, card or not.
#[cfg(test)]
#[test]
fn a_counter_is_read_and_an_unknown_one_is_not() {
    assert!(counter(r"\Memory\Committed Bytes").is_some_and(|bytes| bytes > 0));
    assert_eq!(counter(r"\Memory\No Such Counter"), None);
}

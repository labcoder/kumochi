//! The process's heaps, asked to give back memory they keep after it is freed.

use windows::Win32::System::{
    Memory::{HeapOptimizeResources, HeapSetInformation},
    SystemServices::{
        HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
    },
};

/// Asks each low-fragmentation heap in the process to drop its caches and return the free pages it
/// can to the system; whether Windows took the request.
pub(crate) fn give_back() -> bool {
    let request = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // SAFETY: no heap is named, which asks for them all; the request is initialized, only read,
    // outlives the call, and its size is passed with it.
    unsafe {
        HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some((&raw const request).cast()),
            size_of_val(&request),
        )
    }
    .is_ok()
}

#[cfg(test)]
#[test]
fn windows_takes_the_request() {
    assert!(give_back(), "the request is accepted");
}

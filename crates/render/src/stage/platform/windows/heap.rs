//! The process's heaps, asked to give back memory they keep after it is freed.

use windows::Win32::System::{
    Memory::{HeapOptimizeResources, HeapSetInformation},
    SystemServices::{
        HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
    },
};

/// Asks every heap in the process to drop its caches and return free pages to the system; whether
/// Windows took the request. A refusal costs nothing but the memory.
pub(crate) fn give_back() -> bool {
    let request = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // SAFETY: no heap is named, so it covers them all, and each heap takes its own lock; the
    // request outlives the call and its size is passed with it.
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
    assert!(give_back(), "every heap is asked");
}

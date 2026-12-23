//! The memory this Mac has for a local model.

use kumochi_protocol::local_tier::Memory;

/// Apple silicon's one memory, which the processor and graphics share. An Intel Mac's graphics card
/// isn't read, so there it's unknown.
pub(crate) fn installed_memory() -> Memory {
    if !cfg!(target_arch = "aarch64") {
        return Memory::Unknown;
    }
    let mut bytes = 0_u64;
    let mut len = size_of::<u64>();
    // SAFETY: The name is NUL-terminated, `bytes` and `len` describe one writable `u64`, which is
    // what `hw.memsize` holds, and no new value is set.
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if status == 0 && len == size_of::<u64>() {
        Memory::Unified(bytes)
    } else {
        Memory::Unknown
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
#[test]
fn the_shared_memory_is_read_in_bytes() {
    let Memory::Unified(bytes) = installed_memory() else {
        panic!("Apple silicon shares its memory");
    };
    assert!(bytes >= 8 << 30, "{bytes}");
}

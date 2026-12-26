use super::Skip;

const MATERIALIZE_DATALESS_FILES: i32 = 3;
const THREAD: i32 = 1;
const OFF: i32 = 1;

unsafe extern "C" {
    fn getiopolicy_np(kind: i32, scope: i32) -> i32;
    fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
}

/// A placeholder can replace a local file between stat and open.
pub(crate) fn local_only<T>(f: impl FnOnce() -> Result<T, Skip>) -> Result<T, Skip> {
    // SAFETY: sys/resource.h's scalar policy and thread scope; no pointers.
    let previous = unsafe { getiopolicy_np(MATERIALIZE_DATALESS_FILES, THREAD) };
    if previous < 0 {
        return Err(Skip::Io);
    }
    let set = |value| {
        // SAFETY: the same thread, with OFF or its own prior policy.
        unsafe { setiopolicy_np(MATERIALIZE_DATALESS_FILES, THREAD, value) }
    };
    if set(OFF) != 0 {
        return Err(Skip::Io);
    }
    let result = f();
    if set(previous) != 0 {
        return Err(Skip::Io);
    }
    result
}

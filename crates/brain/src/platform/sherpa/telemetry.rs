//! Turns off ONNX Runtime's telemetry events through its C API on both platforms before
//! sherpa-onnx can create an `OrtEnv`. See `docs/development/voice-natives.md`, "Telemetry".

use std::ffi::c_void;
use std::mem;
use std::ptr;

#[cfg(any(not(windows), test))]
use super::super::library::{Library, RawExport};
use super::NativeError;

/// The C API version both pinned ONNX Runtime builds serve (`ORT_API_VERSION` at v1.28.2).
const API_VERSION: u32 = 28;

type Slot = Option<unsafe extern "system" fn()>;
type DisableTelemetryEvents = unsafe extern "system" fn(*const c_void) -> *mut c_void;
type ReleaseStatus = unsafe extern "system" fn(*mut c_void);
type GetApiBase = unsafe extern "system" fn() -> *const ApiBase;

/// `OrtApiBase`, of which only its first slot is read.
#[repr(C)]
struct ApiBase {
    get_api: unsafe extern "system" fn(u32) -> *const Api,
}

/// The first 94 slots of `OrtApi`, a much longer table, as `ort_api_1_to_28` in v1.28.2's
/// `onnxruntime_c_api.cc` fills them. Both functions are version 1's, whose slots never move.
#[repr(C)]
struct Api {
    _before: [Slot; 6],
    disable_telemetry_events: Option<DisableTelemetryEvents>,
    _between: [Slot; 86],
    release_status: Option<ReleaseStatus>,
}

const _: () = {
    let slot = size_of::<Slot>();
    assert!(
        mem::offset_of!(Api, disable_telemetry_events) == 6 * slot,
        "DisableTelemetryEvents is OrtApi's slot 6"
    );
    assert!(
        mem::offset_of!(Api, release_status) == 93 * slot,
        "ReleaseStatus is OrtApi's slot 93"
    );
};

/// Proof that the process-wide call succeeded before sherpa-onnx can create an `OrtEnv`.
pub(super) struct TelemetryOff(());

/// Turns the events off for the process: ORT keeps one telemetry provider per process, whatever
/// `OrtEnv` sherpa-onnx creates later. Anything short of a clean call fails the load.
#[cfg(any(not(windows), test))]
pub(super) fn disable(ort: &Library) -> Result<TelemetryOff, NativeError> {
    let raw = ort.export(c"OrtGetApiBase").ok_or(NativeError::Telemetry)?;
    // SAFETY: onnxruntime_c_api.h: `const OrtApiBase* ORT_API_CALL OrtGetApiBase(void)`.
    disable_through(unsafe { mem::transmute::<RawExport, GetApiBase>(raw) })
}

#[cfg(all(windows, feature = "windows-speech"))]
pub(super) fn disable_linked() -> Result<TelemetryOff, NativeError> {
    unsafe extern "system" {
        fn OrtGetApiBase() -> *const ApiBase;
    }
    disable_through(OrtGetApiBase)
}

fn disable_through(get_api_base: GetApiBase) -> Result<TelemetryOff, NativeError> {
    // SAFETY: takes nothing and returns a static table.
    let base = unsafe { get_api_base() };
    // SAFETY: non-null, it points at a static `OrtApiBase`.
    let base = unsafe { base.as_ref() }.ok_or(NativeError::Telemetry)?;
    // SAFETY: returns the static `OrtApi` of that version, or null if ORT lacks it.
    let api = unsafe { (base.get_api)(API_VERSION) };
    // SAFETY: non-null, it points at a static `OrtApi` longer than `Api`.
    let api = unsafe { api.as_ref() }.ok_or(NativeError::Telemetry)?;
    let (Some(disable), Some(release)) = (api.disable_telemetry_events, api.release_status) else {
        return Err(NativeError::Telemetry);
    };
    // No env exists yet, and v1.28.2 ignores the argument (onnxruntime_c_api.cc:308).
    // SAFETY: onnxruntime_c_api.h: `OrtStatus* DisableTelemetryEvents(const OrtEnv*)`.
    let status = unsafe { disable(ptr::null()) };
    if status.is_null() {
        return Ok(TelemetryOff(()));
    }
    // SAFETY: onnxruntime_c_api.h: `void ReleaseStatus(OrtStatus*)`, given the status ORT returned.
    unsafe { release(status) };
    Err(NativeError::Telemetry)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::ptr;

    use super::{Api, ApiBase, DisableTelemetryEvents, NativeError, disable_through};

    thread_local! {
        /// The `OrtApi` the fake `GetApi` serves for version 28 on this test's thread.
        static TABLE: Cell<Option<&'static Api>> = const { Cell::new(None) };
        /// What the fake C API was handed, in order.
        static SEEN: RefCell<Vec<(&'static str, usize)>> = const { RefCell::new(Vec::new()) };
    }

    static STATUS: u8 = 0;

    fn status() -> *mut c_void {
        ptr::from_ref(&STATUS).cast_mut().cast()
    }

    fn see(call: &'static str, address: usize) {
        SEEN.with_borrow_mut(|seen| seen.push((call, address)));
    }

    unsafe extern "system" fn get_api(version: u32) -> *const Api {
        TABLE
            .get()
            .filter(|_| version == 28)
            .map_or(ptr::null(), ptr::from_ref)
    }

    static BASE: ApiBase = ApiBase { get_api };

    unsafe extern "system" fn base() -> *const ApiBase {
        &raw const BASE
    }

    unsafe extern "system" fn no_base() -> *const ApiBase {
        ptr::null()
    }

    unsafe extern "system" fn clean(env: *const c_void) -> *mut c_void {
        see("disable", env.addr());
        ptr::null_mut()
    }

    unsafe extern "system" fn failing(env: *const c_void) -> *mut c_void {
        see("disable", env.addr());
        status()
    }

    unsafe extern "system" fn release(status: *mut c_void) {
        see("release", status.addr());
    }

    const fn api(disable: Option<DisableTelemetryEvents>) -> Api {
        Api {
            _before: [None; 6],
            disable_telemetry_events: disable,
            _between: [None; 86],
            release_status: Some(release),
        }
    }

    static CLEAN: Api = api(Some(clean));
    static FAILING: Api = api(Some(failing));
    static MISSING: Api = api(None);

    fn run(
        table: Option<&'static Api>,
        base: super::GetApiBase,
    ) -> (Result<(), NativeError>, Vec<(&'static str, usize)>) {
        TABLE.set(table);
        SEEN.take();
        (disable_through(base).map(drop), SEEN.take())
    }

    #[test]
    fn a_clean_call_disables_once_without_an_env() {
        assert_eq!(run(Some(&CLEAN), base), (Ok(()), vec![("disable", 0)]));
    }

    #[test]
    fn a_returned_status_fails_the_load_and_is_released_once() {
        assert_eq!(
            run(Some(&FAILING), base),
            (
                Err(NativeError::Telemetry),
                vec![("disable", 0), ("release", status().addr())]
            )
        );
    }

    #[test]
    fn no_way_to_make_the_call_fails_the_load_and_calls_nothing() {
        let cases: [(Option<&'static Api>, super::GetApiBase); 3] = [
            (Some(&CLEAN), no_base),
            (None, base),
            (Some(&MISSING), base),
        ];
        for (table, base) in cases {
            assert_eq!(run(table, base), (Err(NativeError::Telemetry), vec![]));
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_library_without_the_c_api_fails_the_load() {
        let system = crate::platform::library::tests::system_library();
        let library = crate::platform::library::Library::load(&system).expect("it loads");
        assert_eq!(
            super::disable(&library).map(drop),
            Err(NativeError::Telemetry)
        );
    }
}

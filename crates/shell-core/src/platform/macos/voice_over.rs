//! Whether `VoiceOver` is running, as `NSWorkspace.isVoiceOverEnabled` reports it with no
//! permission. Apple documents the property as observable by key-value observing, so the watch
//! hears its value at the start and each change after, on the main thread.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{
    NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration, NSString,
    ns_string,
};

/// The observed property's key path: its name, not its getter's.
const KEY_PATH: &str = "voiceOverEnabled";

/// What the observer tells each time it hears the property.
struct Heard(Box<dyn Fn(bool)>);

define_class!(
    /// Hears the shared workspace's `voiceOverEnabled` change and tells the watch's closure.
    // SAFETY: NSObject is the real superclass; the class adds only Foundation's key-value
    // observing callback, with its signature.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Heard]
    #[name = "KumochiVoiceOverObserver"]
    struct Observer;

    impl Observer {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(
            &self,
            _path: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&AnyObject>,
            _context: *mut c_void,
        ) {
            (self.ivars().0)(NSWorkspace::sharedWorkspace().isVoiceOverEnabled());
        }
    }
);

/// Tells `heard` whether `VoiceOver` is running, now and at each change, until it drops.
pub struct VoiceOverWatch {
    observer: Retained<Observer>,
}

impl VoiceOverWatch {
    #[must_use]
    pub fn new(heard: impl Fn(bool) + 'static, mtm: MainThreadMarker) -> Self {
        let observer = Observer::alloc(mtm).set_ivars(Heard(Box::new(heard)));
        // SAFETY: NSObject's designated initializer, on the instance just allocated.
        let observer: Retained<Observer> = unsafe { msg_send![super(observer), init] };
        // SAFETY: the observer answers the callback, the watch removes it before it can be freed,
        // and the context is null.
        unsafe {
            NSWorkspace::sharedWorkspace().addObserver_forKeyPath_options_context(
                &observer,
                ns_string!(KEY_PATH),
                NSKeyValueObservingOptions::Initial,
                std::ptr::null_mut(),
            );
        }
        Self { observer }
    }
}

impl Drop for VoiceOverWatch {
    fn drop(&mut self) {
        // SAFETY: the observer is the one `new` registered for this key path.
        unsafe {
            NSWorkspace::sharedWorkspace()
                .removeObserver_forKeyPath(&self.observer, ns_string!(KEY_PATH));
        }
    }
}

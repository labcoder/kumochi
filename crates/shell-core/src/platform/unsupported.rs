#[cfg(not(target_os = "macos"))]
use std::io;

/// No checked open of a picked file here: intake fails closed.
#[cfg(not(target_os = "macos"))]
pub(crate) mod picked {
    use std::fs::File;
    use std::path::Path;

    use crate::attach::{SealError, Unread};

    pub(crate) fn open(_: &Path) -> Result<(File, u64), SealError> {
        Err(SealError::Unavailable)
    }

    /// Never reached, since no file opens; a read's failure has no reason more precise here.
    pub(crate) fn unread(_: &std::io::Error) -> SealError {
        SealError::Unreadable(Unread::Failed)
    }

    /// Nothing to cancel: no picked file is ever opened here.
    pub(crate) fn cancel<T>(_: &std::thread::JoinHandle<T>) {}
}

/// No checked open of a named video here: its card says it can't be played.
#[cfg(not(target_os = "macos"))]
pub(crate) fn open_clip(
    _: &Path,
) -> Result<(std::path::PathBuf, std::fs::File, ()), crate::attach::Unread> {
    Err(crate::attach::Unread::Failed)
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn thumbnail(_: &Path, _: std::time::Duration) -> Option<([u32; 2], Vec<u8>)> {
    None
}

/// No contained worker here: what needs one fails closed.
#[cfg(not(target_os = "macos"))]
pub(crate) mod contained {
    use std::io;
    use std::time::Duration;

    use crate::platform::{ContainedChild, ContainedWorker};

    #[derive(Debug)]
    pub(crate) enum Ender {}

    impl Ender {
        pub(crate) fn end(&self) {
            match *self {}
        }

        pub(crate) fn ended_within(&self, _: Duration) -> bool {
            match *self {}
        }

        pub(crate) fn succeeded(&self) -> bool {
            match *self {}
        }
    }

    pub(crate) fn start(
        _: &ContainedWorker<'_>,
        _: &dyn Fn() -> Option<Duration>,
    ) -> io::Result<ContainedChild> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
#[cfg(not(target_os = "macos"))]
use std::path::Path;

#[cfg(not(target_os = "macos"))]
pub(crate) use pipe::PipeClient;

/// No named pipes here. macOS has its own `PipeClient` over the brain child's pair.
#[cfg(not(target_os = "macos"))]
mod pipe {
    use std::io::{self, Read, Write};
    use std::path::PathBuf;
    use std::time::Duration;

    #[derive(Debug)]
    pub(crate) enum PipeClient {}

    impl PipeClient {
        pub(crate) fn missing(_: &str) -> bool {
            false
        }

        pub(crate) fn open(_: &str) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub(crate) fn server_image(&self) -> io::Result<PathBuf> {
            match *self {}
        }

        pub(crate) fn abort(&self) {
            match *self {}
        }

        pub(crate) fn is_aborted(&self) -> bool {
            match *self {}
        }

        pub(crate) fn set_timeout(&self, _: Option<Duration>) {
            match *self {}
        }

        pub(crate) fn write_by(
            &self,
            _: &[u8],
            _: Option<std::time::Instant>,
        ) -> io::Result<usize> {
            match *self {}
        }
    }

    impl Read for &PipeClient {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            match **self {}
        }
    }

    impl Write for &PipeClient {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            match **self {}
        }

        fn flush(&mut self) -> io::Result<()> {
            match **self {}
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn session_id() -> io::Result<u32> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn launch_detached(_: &Path) -> io::Result<std::process::Child> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static DETACHED_LAYOUT: std::cell::Cell<Option<fn() -> bool>> =
        const { std::cell::Cell::new(None) };
}

/// Off Windows, lets a test fixture say whether this thread has a current keyboard layout, which
/// [`EventTime::layout_current`](super::delivery::EventTime::layout_current) then reports; on the
/// Mac, whose layout is always current, it changes nothing.
#[cfg(any(test, feature = "test-support"))]
pub fn detached_layout(current: fn() -> bool) {
    DETACHED_LAYOUT.set(Some(current));
}

/// With no key reader there's no layout to check, so no event's layout is current, unless a test
/// fixture stands in for one.
#[cfg(not(target_os = "macos"))]
pub(crate) fn layout_current(_: Option<super::delivery::KeyLayout>) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    {
        DETACHED_LAYOUT.get().is_some_and(|current| current())
    }
    #[cfg(not(any(test, feature = "test-support")))]
    false
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_os = "macos"))]
    use super::*;

    #[test]
    fn native_ipc_credentials_and_logging_refuse_without_a_backend() {
        #[cfg(not(target_os = "macos"))]
        {
            let unsupported = io::ErrorKind::Unsupported;
            assert_eq!(session_id().unwrap_err().kind(), unsupported);
            let (events, _) = async_channel::unbounded();
            assert!(matches!(
                crate::link::prepare(
                events,
                kumochi_protocol::message::AudioSession::Legacy,
                kumochi_protocol::message::Narration::Plain,
            ),
                Err(error) if error.kind() == unsupported
            ));
            assert_eq!(PipeClient::open("unused").unwrap_err().kind(), unsupported);
            assert_eq!(
                launch_detached(Path::new("unused")).unwrap_err().kind(),
                unsupported
            );
        }
        assert!(matches!(
            crate::credential::read(0),
            Err(crate::credential::CredentialError::Unsupported)
        ));
        assert!(matches!(
            crate::logging::init("unused"),
            Err(crate::logging::LoggingError::Unsupported)
        ));
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn unsupported_capture_returns_no_owner_and_retires_the_reservation() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;

        use kumochi_protocol::message::GestureId;

        use crate::platform::microphone::{CollectionGate, MicError, MicOwner};

        let gate = CollectionGate::default();
        let generation = gate.arm(GestureId(1)).unwrap();
        let reserved = generation.reserve().unwrap();
        let session = Arc::new(AtomicBool::new(true));
        assert!(matches!(
            MicOwner::start_reserved(reserved, Arc::clone(&session)),
            Err(MicError::Unsupported)
        ));
        assert!(generation.retired());
        assert!(matches!(
            MicOwner::start(generation, session),
            Err(MicError::Stale)
        ));
        assert!(gate.arm(GestureId(2)).is_ok());
    }
}

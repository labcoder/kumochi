//! The shell's end of a named pipe, with overlapped I/O so one thread can block reading while
//! another writes. Plain synchronous handles serialize the two, so a pending read would hold
//! back `Quitting`.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStringExt as _;
use std::os::windows::io::{AsHandle as _, AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, ERROR_TIMEOUT, GENERIC_READ,
    GENERIC_WRITE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, FlushFileBuffers, OPEN_EXISTING, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{GetNamedPipeServerProcessId, NMPWAIT_NOWAIT, WaitNamedPipeW};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, OpenProcess, PROCESS_NAME_FORMAT, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use super::os_code;

/// A connected client end of a pipe. Reading and writing through `&PipeClient` may happen on
/// two threads at once; two concurrent reads (or writes) would interleave and must not.
#[derive(Debug)]
pub(crate) struct PipeClient {
    handle: OwnedHandle,
    pub(in crate::platform) same_logon: Option<kumochi_process::SameLogon>,
    /// Milliseconds each read or write may take; `INFINITE` by default.
    timeout_ms: AtomicU32,
    /// Set by [`PipeClient::abort`]: every transfer fails from then on.
    aborted: AtomicBool,
}

impl PipeClient {
    /// Only a missing pipe permits a cold launch before the drawing sample settles.
    pub(crate) fn missing(name: &str) -> bool {
        let wide = HSTRING::from(name);
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        let available = unsafe { WaitNamedPipeW(&wide, NMPWAIT_NOWAIT) };
        !available.as_bool() && io::Error::last_os_error().kind() == io::ErrorKind::NotFound
    }

    /// Connects to the pipe `name`.
    ///
    /// # Errors
    /// `NotFound` when no server has created it, `ERROR_PIPE_BUSY` (231) when another client
    /// holds it, or any other OS error.
    pub(crate) fn open(name: &str) -> io::Result<Self> {
        let wide = HSTRING::from(name);
        // Identification level only, so the brain can check who we are but never act as us.
        let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        // SAFETY: `wide` is NUL-terminated and outlives the call; no template or attributes.
        let handle = unsafe {
            CreateFileW(
                &wide,
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                flags,
                None,
            )
        }
        .map_err(win32_io_error)?;
        // SAFETY: CreateFileW returned a valid handle that nothing else owns.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        Ok(Self {
            handle,
            same_logon: None,
            timeout_ms: AtomicU32::new(INFINITE),
            aborted: AtomicBool::new(false),
        })
    }

    /// Fails the transfers under way on any thread, and every later one, so the threads blocked
    /// on this pipe return. The pipe stays open until it's dropped.
    pub(crate) fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
        // SAFETY: cancels every transfer on this handle; each waits for its own operation to
        // finish before its buffer and `OVERLAPPED` go away (see `transfer`).
        if let Err(error) = unsafe { CancelIoEx(self.raw(), None) } {
            tracing::debug!(code = %os_code(&error), "no transfer was under way to cancel");
        }
    }

    /// Whether a local abort has permanently disabled transfers on this handle.
    pub(crate) fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    /// The executable of the process serving this pipe.
    ///
    /// # Errors
    /// Fails when the server's process can't be queried.
    pub(crate) fn server_image(&self) -> io::Result<PathBuf> {
        image_of(&open_process(self.server_pid()?)?, PROCESS_NAME_WIN32)
    }

    pub(crate) fn key_server_image(&mut self) -> io::Result<PathBuf> {
        let process = open_process(self.server_pid()?)?;
        let image = image_of(&process, PROCESS_NAME_WIN32)?;
        self.same_logon = kumochi_process::SameLogon::admit(process.as_handle());
        Ok(image)
    }

    pub(crate) fn server_pid(&self) -> io::Result<u32> {
        let mut pid = 0;
        // SAFETY: the handle is open for the borrow and `pid` is a writable u32.
        unsafe { GetNamedPipeServerProcessId(self.raw(), &raw mut pid) }?;
        Ok(pid)
    }

    /// Bounds each later read and write; `None` waits forever. A transfer that times out is
    /// cancelled and fails with `TimedOut`.
    pub(crate) fn set_timeout(&self, timeout: Option<Duration>) {
        let ms = timeout.map_or(INFINITE, millis);
        self.timeout_ms.store(ms, Ordering::Relaxed);
    }

    fn wait_ms(&self, by: Option<Instant>) -> u32 {
        by.map_or_else(
            || self.timeout_ms.load(Ordering::Relaxed),
            |end| millis(end.saturating_duration_since(Instant::now())),
        )
    }

    fn raw(&self) -> HANDLE {
        HANDLE(self.handle.as_raw_handle())
    }

    /// Runs one overlapped read or write and waits for it. `start` must use the buffer the
    /// caller borrows for the whole call, so it outlives the operation.
    fn transfer(
        &self,
        by: Option<Instant>,
        start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> windows::core::Result<usize> {
        // SAFETY: plain call creating an unnamed manual-reset event.
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
        // SAFETY: the event handle is valid and owned only here.
        let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
        let mut overlapped = OVERLAPPED {
            hEvent: HANDLE(event.as_raw_handle()),
            ..Default::default()
        };
        if self.is_aborted() {
            return Err(ERROR_OPERATION_ABORTED.to_hresult().into());
        }
        if let Err(error) = start(self.raw(), &raw mut overlapped)
            && error.code() != ERROR_IO_PENDING.to_hresult()
        {
            return Err(error);
        }
        // An abort between the check above and the start found nothing to cancel.
        if self.is_aborted() {
            // SAFETY: cancels only this operation; the wait below lets it finish before
            // `overlapped` and the buffer go away.
            if let Err(error) = unsafe { CancelIoEx(self.raw(), Some(&raw const overlapped)) } {
                tracing::debug!(code = %os_code(&error), "cancel found the transfer already done");
            }
        }
        // SAFETY: the event handle is open for the borrow.
        let waited =
            unsafe { WaitForSingleObject(HANDLE(event.as_raw_handle()), self.wait_ms(by)) };
        if waited == WAIT_TIMEOUT {
            // SAFETY: cancels only this operation; the wait below lets it finish before
            // `overlapped` and the buffer go away.
            if let Err(error) = unsafe { CancelIoEx(self.raw(), Some(&raw const overlapped)) } {
                tracing::debug!(code = %os_code(&error), "cancel found the transfer already done");
            }
        }
        let mut done = 0u32;
        // SAFETY: `overlapped` and the caller's buffer outlive the operation, because waiting
        // (`bwait` true) returns only once it has completed or been cancelled.
        let result =
            unsafe { GetOverlappedResult(self.raw(), &raw const overlapped, &raw mut done, true) };
        if waited != WAIT_OBJECT_0 && result.is_err() {
            return Err(ERROR_TIMEOUT.to_hresult().into());
        }
        result?;
        Ok(usize::try_from(done).expect("u32 fits in usize on Windows"))
    }

    pub(crate) fn write_by(&self, buf: &[u8], by: Option<Instant>) -> io::Result<usize> {
        if by.is_some_and(|end| Instant::now() >= end) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // SAFETY: `buf` outlives the operation (see `transfer`); `overlapped` is valid.
        self.transfer(by, |handle, overlapped| unsafe {
            WriteFile(handle, Some(buf), None, Some(overlapped))
        })
        .map_err(transfer_error)
    }
}

fn millis(t: Duration) -> u32 {
    u32::try_from(t.as_millis()).unwrap_or(INFINITE - 1)
}

impl Read for &PipeClient {
    /// A closed server reads as end of stream.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // SAFETY: `buf` outlives the operation (see `transfer`); `overlapped` is valid.
        match self.transfer(None, |handle, overlapped| unsafe {
            ReadFile(handle, Some(buf), None, Some(overlapped))
        }) {
            Err(error) if error.code() == ERROR_BROKEN_PIPE.to_hresult() => Ok(0),
            result => result.map_err(transfer_error),
        }
    }
}

impl Write for &PipeClient {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_by(buf, None)
    }

    /// Waits until the brain has read everything written.
    fn flush(&mut self) -> io::Result<()> {
        // SAFETY: the handle is open for the borrow.
        unsafe { FlushFileBuffers(self.raw()) }.map_err(io::Error::from)
    }
}

fn transfer_error(error: windows::core::Error) -> io::Error {
    if kumochi_protocol::constants::SCOPED_GATE
        && error.code() == ERROR_OPERATION_ABORTED.to_hresult()
    {
        io::ErrorKind::ConnectionAborted.into()
    } else {
        error.into()
    }
}

/// Process `pid`, to ask only what any program may.
pub(super) fn open_process(pid: u32) -> io::Result<OwnedHandle> {
    // SAFETY: plain call; failure is returned as an error.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }?;
    // SAFETY: `raw` is a process handle owned only here; OwnedHandle closes it once.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw.0) })
}

/// The program's file that `process` runs, named as `format` says.
pub(super) fn image_of(process: &OwnedHandle, format: PROCESS_NAME_FORMAT) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 32 * 1024];
    let mut len = u32::try_from(buffer.len()).expect("32K fits in u32");
    // SAFETY: `buffer` holds `len` writable units, and `len` is updated to the units written.
    unsafe {
        QueryFullProcessImageNameW(
            HANDLE(process.as_raw_handle()),
            format,
            PWSTR(buffer.as_mut_ptr()),
            &raw mut len,
        )
    }?;
    buffer.truncate(usize::try_from(len).expect("u32 fits in usize on Windows"));
    Ok(PathBuf::from(OsString::from_wide(&buffer)))
}

/// The server and client ends of a new pipe, for tests that play the brain. The server end uses
/// the brain's 64 KiB buffers.
///
/// # Errors
/// Fails when the pipe can't be created or opened.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_pair(name: &str) -> io::Result<(PipeClient, PipeClient)> {
    Ok((test_server(name)?, PipeClient::open(name)?))
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_server(name: &str) -> io::Result<PipeClient> {
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    let wide = HSTRING::from(name);
    // SAFETY: `wide` is NUL-terminated and outlives the call; no security attributes.
    let server = unsafe {
        CreateNamedPipeW(
            &wide,
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 * 1024,
            64 * 1024,
            0,
            None,
        )
    };
    if server.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateNamedPipeW returned a valid handle that nothing else owns.
    let server = unsafe { OwnedHandle::from_raw_handle(server.0) };
    Ok(PipeClient {
        same_logon: None,
        handle: server,
        timeout_ms: AtomicU32::new(INFINITE),
        aborted: AtomicBool::new(false),
    })
}

/// The Windows session this process runs in.
///
/// # Errors
/// Fails when the OS can't report it.
pub fn session_id() -> io::Result<u32> {
    let mut session = 0;
    // SAFETY: plain call; `session` is a writable u32.
    unsafe { ProcessIdToSessionId(std::process::id(), &raw mut session) }?;
    Ok(session)
}

/// Converts a Win32 failure to an `io::Error` with the plain Win32 code, so `kind()` reports
/// `NotFound` and friends; `io::Error::from` keeps the HRESULT, which maps to no kind.
fn win32_io_error(error: windows::core::Error) -> io::Error {
    let hresult = error.code().0.cast_unsigned();
    if hresult & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error(i32::try_from(hresult & 0xFFFF).expect("16 bits fit in i32"))
    } else {
        error.into()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write as _};
    use std::time::{Duration, Instant};

    use super::{ERROR_TIMEOUT, INFINITE, PipeClient, test_pair};

    #[test]
    fn the_control_writer_finishes_the_private_frame_before_cancel() {
        use kumochi_protocol::frame::{self, Pipe};
        use kumochi_protocol::message::{ConnectionOp, ControlToBrain};
        use std::io::Read as _;
        let (server, client) = test_pair(&format!(
            r"\\.\pipe\{}-submission-{}",
            kumochi_protocol::constants::OBJECT_PREFIX,
            std::process::id()
        ))
        .unwrap();
        server.set_timeout(Some(Duration::from_secs(5)));
        client.set_timeout(Some(Duration::from_secs(5)));
        crate::link::LinkHandle::write_test_submission(client);
        let next = || {
            frame::read::<ControlToBrain>(&mut &server, Pipe::Control)
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            next(),
            ControlToBrain::Connection(ConnectionOp::SubmitAnthropicKey { request: 1 })
        );
        let mut got = [0; kumochi_protocol::key_submission::FRAME_LEN];
        (&server).read_exact(&mut got).unwrap();
        assert_eq!(got.as_slice(), crate::connections::Lent::prepared().bytes());
        assert_eq!(
            next(),
            ControlToBrain::Connection(ConnectionOp::CancelAnthropicKeyCheck { request: 1 })
        );
    }

    #[test]
    fn a_blocked_private_frame_uses_its_own_deadline() {
        let (_server, client) = test_pair(&format!(
            r"\\.\pipe\{}-private-wait-{}",
            kumochi_protocol::constants::OBJECT_PREFIX,
            std::process::id()
        ))
        .unwrap();
        client.set_timeout(Some(Duration::from_secs(10)));
        (&client).write_all(&vec![0; 64 * 1024]).unwrap();
        let frame = crate::connections::Lent::prepared();
        let client = &client;
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            scope.spawn(move || {
                let started = Instant::now();
                let deadline = Instant::now() + Duration::from_millis(137);
                let result = client.write_by(frame.bytes(), Some(deadline));
                tx.send((started.elapsed(), result)).unwrap();
            });
            let result = rx.recv_timeout(Duration::from_secs(3));
            client.abort();
            let (elapsed, result) = result.unwrap();
            assert!(elapsed >= Duration::from_millis(50));
            let error = result.unwrap_err();
            let expected: io::Error = windows::core::Error::from(ERROR_TIMEOUT.to_hresult()).into();
            assert_eq!(error.raw_os_error(), expected.raw_os_error());
        });
    }

    #[test]
    fn a_private_deadline_does_not_change_an_ordinary_write_or_its_timeout_error() {
        let (_server, client) = test_pair(&format!(
            r"\\.\pipe\{}-write-wait-{}",
            kumochi_protocol::constants::OBJECT_PREFIX,
            std::process::id()
        ))
        .unwrap();
        assert_eq!(client.wait_ms(None), INFINITE);
        client.set_timeout(Some(Duration::from_millis(137)));
        let error = client.write_by(b"x", Some(Instant::now())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(client.wait_ms(None), 137);
        let expected: io::Error = windows::core::Error::from(ERROR_TIMEOUT.to_hresult()).into();
        let mut client = &client;
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            scope.spawn(move || {
                tx.send(client.write(&vec![0; 256 * 1024])).unwrap();
            });
            let result = rx.recv_timeout(Duration::from_secs(5));
            client.abort();
            let error = result.unwrap().unwrap_err();
            assert_eq!(error.raw_os_error(), expected.raw_os_error());
            assert_eq!(error.kind(), expected.kind());
        });
    }

    #[test]
    fn a_missing_pipe_is_not_found() {
        let error = PipeClient::open(&format!(
            r"\\.\pipe\{}-test-no-such-pipe",
            kumochi_protocol::constants::OBJECT_PREFIX
        ))
        .expect_err("no server");
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error:?}");
    }
}

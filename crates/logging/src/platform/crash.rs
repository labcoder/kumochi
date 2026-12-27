//! Only a fatal Rust panic can leave a record. The hook passes the location, never the payload.

use std::io::{self, Write as _};
use std::panic::Location;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use kumochi_protocol::{BUILD_ID, constants};
use kumochi_storage::PanicFile;

#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "Darwin stack and system version calls")]
#[path = "crash/mac.rs"]
mod native;
#[cfg(windows)]
#[expect(unsafe_code, reason = "Windows stack and system version calls")]
#[path = "crash/windows.rs"]
mod native;

const FRAMES: usize = 32;

/// The same OS version as the panic record, without opening a log or reading a record.
pub fn system_version() -> String {
    native::version()
}

pub(super) struct Recorder {
    role: PanicFile,
    system: String,
    image: native::Image,
    symbols: Option<String>,
    started: AtomicBool,
}

impl Recorder {
    pub(super) fn new(prefix: &str) -> Option<Self> {
        if !cfg!(any(panic = "abort", test)) {
            return None;
        }
        let role = match prefix {
            constants::SHELL_LOG => PanicFile::Shell,
            constants::BRAIN_LOG => PanicFile::Brain,
            _ => return None,
        };
        let image = native::Image::current();
        Some(Self {
            role,
            system: system_version(),
            symbols: image.symbols(),
            image,
            started: AtomicBool::new(false),
        })
    }

    pub(super) fn write(
        &self,
        at: Option<&Location<'_>>,
        save: impl FnOnce(PanicFile, &[u8]) -> bool,
    ) -> bool {
        if self.started.swap(true, Ordering::Relaxed) {
            return false;
        }
        let mut buffer = [0; PanicFile::MAX_BYTES];
        let Ok(len) = self.format(&mut buffer, at) else {
            return false;
        };
        save(self.role, &buffer[..len])
    }

    fn format(&self, mut out: &mut [u8], at: Option<&Location<'_>>) -> io::Result<usize> {
        let capacity = out.len();
        let role = match self.role {
            PanicFile::Shell => "shell",
            PanicFile::Brain => "brain",
        };
        let time = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(io::Error::other)?;
        writeln!(out, "panic-v1 {role} unix-ms={}", time.as_millis())?;
        writeln!(
            out,
            "build={BUILD_ID} {} {} {}",
            std::env::consts::OS,
            self.system,
            std::env::consts::ARCH
        )?;
        if let Some(id) = &self.symbols {
            writeln!(out, "image={id}")?;
        }
        if let Some(at) = at {
            writeln!(out, "at={}:{}", super::source(at.file()), at.line())?;
        }
        write!(out, "stack")?;
        for offset in self.image.offsets() {
            write!(out, " {offset:x}")?;
        }
        writeln!(out)?;
        Ok(capacity - out.len())
    }
}

#[cfg(test)]
mod tests;

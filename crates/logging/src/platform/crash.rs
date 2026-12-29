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

/// Marks both saved records before offering either. A blank final line means already offered.
pub fn claim_panics(product: &std::path::Path) -> bool {
    kumochi_storage::claim_panics(product, |role, text| record(role, text).is_some())
        .unwrap_or(false)
}

fn name(role: PanicFile) -> &'static str {
    match role {
        PanicFile::Shell => "shell",
        PanicFile::Brain => "brain",
    }
}

fn record(role: PanicFile, text: &str) -> Option<()> {
    let mut lines = text.strip_suffix('\n')?.split('\n').peekable();
    let time = lines
        .next()?
        .strip_prefix("panic-v1 ")?
        .strip_prefix(name(role))?
        .strip_prefix(" unix-ms=")?;
    time.parse::<u128>().ok()?;
    let mut build = lines.next()?.strip_prefix("build=")?.split(' ');
    let (release, revision) = build.next()?.rsplit_once('+')?;
    let os = build.next()?;
    let version = build.next()?;
    let arch = build.next()?;
    if release.is_empty()
        || !release
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-_".contains(&b))
        || !(12..=64).contains(&revision.len())
        || !revision.bytes().all(|b| b.is_ascii_hexdigit())
        || os != std::env::consts::OS
        || !(version == "unknown" || version.split('.').all(|v| v.parse::<u32>().is_ok()))
        || arch != std::env::consts::ARCH
        || build.next().is_some()
    {
        return None;
    }
    if let Some(image) = lines.next_if_map(|line| line.strip_prefix("image=").ok_or(line)) {
        let guid = if os == "windows" {
            let (guid, age) = image.split_once('-')?;
            age.parse::<std::num::NonZeroU32>().ok()?;
            guid
        } else {
            image
        };
        if guid.len() != 32 || !guid.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        std::num::NonZeroU128::from_str_radix(guid, 16).ok()?;
    }
    if let Some(at) = lines.next_if_map(|line| line.strip_prefix("at=").ok_or(line)) {
        let (file, line) = at.rsplit_once(':')?;
        line.parse::<u32>().ok()?;
        if super::source(file) != file {
            return None;
        }
    }
    let mut stack = lines.next()?.split(' ');
    if stack.next()? != "stack" || lines.next().is_some() {
        return None;
    }
    for (index, frame) in stack.enumerate() {
        if index >= FRAMES || frame.len() > 8 || !frame.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(frame, 16).ok()?;
    }
    Some(())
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
        let role = name(self.role);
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

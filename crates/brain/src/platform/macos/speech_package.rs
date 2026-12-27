use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use kumochi_protocol::constants::BRAIN_HELPER;
use kumochi_protocol::voice::mac_arm64::{ORT, RECORD_BYTES, SHERPA, SignedFile, SignedLibraries};
#[cfg(not(test))]
use rustix::fs::lstat;
use rustix::fs::{Mode, OFlags, Stat, fstat, fstatfs, open};
use rustix::io::Errno;
#[cfg(test)]
use tests::lstat;

use super::leaf::Seat;
use crate::platform::library::{Library, PinError, check_pin, hex};
use crate::platform::sherpa::{self, NativeError};

mod signing;
#[cfg(test)]
pub(super) mod tests;

const SF_DATALESS: u32 = 0x4000_0000;
const READ: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW_ANY)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

pub(super) struct Package {
    record: Held,
    ort: Held,
    sherpa: Held,
}

pub(super) fn parent_matches(image: &Path, check: impl FnOnce() -> bool) -> bool {
    local_contents(image).is_ok() && check()
}

fn local_contents(image: &Path) -> Result<(PathBuf, libc::dev_t), NativeError> {
    let image = image.canonicalize().map_err(|_| NativeError::Unsafe)?;
    let relative = Path::new("Contents").join(BRAIN_HELPER);
    let app = image
        .ancestors()
        .nth(relative.components().count())
        .ok_or(NativeError::Unsafe)?;
    if app.extension() != Some("app".as_ref()) || !image.ends_with(&relative) {
        return Err(NativeError::Unsafe);
    }
    let volume = local_volume(app)?;
    let mut bin = app.to_owned();
    for component in relative.parent().ok_or(NativeError::Unsafe)? {
        bin.push(component);
        directory(&bin, volume)?;
    }
    Held::open(image, volume)?;
    let contents = bin.parent().ok_or(NativeError::Unsafe)?;
    directory(&contents.join("_CodeSignature"), volume)?;
    for name in [
        "Info.plist",
        "_CodeSignature/CodeResources",
        "embedded.provisionprofile",
    ] {
        Held::open(contents.join(name), volume)?;
    }
    Ok((contents.to_owned(), volume))
}

impl Package {
    pub(super) fn authenticate(seat: &Seat) -> Result<Self, NativeError> {
        if !cfg!(target_arch = "aarch64") || !objc2::available!(macos = 14.0) {
            return Err(NativeError::Abi);
        }
        let image = std::env::current_exe().map_err(|_| NativeError::Load)?;
        Self::checked(&image, |app| signing::validate(&seat.parent_code()?, app))
    }

    fn checked(
        image: &Path,
        validate: impl FnOnce(&Path) -> Option<()>,
    ) -> Result<Self, NativeError> {
        let (contents, volume) = local_contents(image)?;
        let frameworks = contents.join("Frameworks");
        let resources = contents.join("Resources");
        directory(&frameworks, volume)?;
        directory(&resources, volume)?;
        let mut package = Self {
            record: Held::open(resources.join("speech-libraries.bin"), volume)?,
            ort: Held::open(frameworks.join(ORT.name), volume)?,
            sherpa: Held::open(frameworks.join(SHERPA.name), volume)?,
        };
        validate(contents.parent().ok_or(NativeError::Unsafe)?).ok_or(NativeError::Unsafe)?;
        let mut bytes = [0; RECORD_BYTES];
        let record = &mut package.record.file;
        record
            .read_exact(&mut bytes)
            .map_err(|_| NativeError::Pin)?;
        if record.read(&mut [0]).map_err(|_| NativeError::Load)? != 0 {
            return Err(NativeError::Pin);
        }
        let pins = SignedLibraries::decode(&bytes).ok_or(NativeError::Pin)?;
        package.ort.check(pins.ort)?;
        package.sherpa.check(pins.sherpa)?;
        package.record.named()?;
        package.ort.named()?;
        package.sherpa.named()?;
        Ok(package)
    }

    pub(super) fn load(self) -> Result<sherpa::Sherpa, NativeError> {
        for lib in [&self.ort, &self.sherpa] {
            if Library::preloaded(&lib.path).map_err(|_| NativeError::Load)? {
                return Err(NativeError::Conflict);
            }
        }
        sherpa::Sherpa::resident(self.ort.load()?, || self.sherpa.load())
    }
}

struct Held {
    path: PathBuf,
    file: File,
}

impl Held {
    fn open(path: PathBuf, volume: libc::dev_t) -> Result<Self, NativeError> {
        let seen = lstat(&path).map_err(file_error)?;
        let file = open_file(&path, volume, &seen)?;
        Ok(Self { path, file })
    }

    fn named(&self) -> Result<(), NativeError> {
        let held = fstat(&self.file).map_err(file_error)?;
        let seen = lstat(&self.path).map_err(file_error)?;
        if seen.st_ino != held.st_ino {
            return Err(NativeError::Reparse);
        }
        open_file(&self.path, held.st_dev, &seen).map(drop)
    }

    fn check(&mut self, pin: SignedFile) -> Result<(), NativeError> {
        check_pin(&mut self.file, pin.bytes.get(), &hex(&pin.sha256), None).map_err(|error| {
            match error {
                PinError::Mismatch => NativeError::Pin,
                PinError::Io => NativeError::Load,
            }
        })
    }

    fn load(&self) -> Result<Library, NativeError> {
        self.named()?;
        Library::speech(&self.path).map_err(|_| NativeError::Load)
    }
}

fn local_volume(app: &Path) -> Result<libc::dev_t, NativeError> {
    let named = lstat(app).map_err(file_error)?;
    if named.st_flags & SF_DATALESS != 0 {
        return Err(NativeError::Unsafe);
    }
    let folder = open(app, READ | OFlags::DIRECTORY, Mode::empty()).map_err(file_error)?;
    let flags = fstatfs(&folder).map_err(file_error)?.f_flags;
    if i64::from(flags) & i64::from(libc::MNT_LOCAL) == 0 {
        return Err(NativeError::Unsafe);
    }
    Ok(fstat(folder).map_err(file_error)?.st_dev)
}

fn directory(path: &Path, volume: libc::dev_t) -> Result<(), NativeError> {
    let seen = lstat(path).map_err(file_error)?;
    if seen.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(NativeError::Reparse);
    }
    if seen.st_dev != volume || seen.st_flags & SF_DATALESS != 0 {
        return Err(NativeError::Unsafe);
    }
    Ok(())
}

fn open_file(path: &Path, volume: libc::dev_t, named: &Stat) -> Result<File, NativeError> {
    let check = |stat: &Stat| {
        if stat.st_mode & libc::S_IFMT != libc::S_IFREG || stat.st_nlink != 1 {
            return Err(NativeError::Reparse);
        }
        if stat.st_dev != volume || stat.st_flags & SF_DATALESS != 0 {
            return Err(NativeError::Unsafe);
        }
        Ok(())
    };
    check(named)?;
    let file = File::from(open(path, READ, Mode::empty()).map_err(file_error)?);
    let held = fstat(&file).map_err(file_error)?;
    check(&held)?;
    if held.st_ino != named.st_ino {
        return Err(NativeError::Reparse);
    }
    Ok(file)
}

fn file_error(error: Errno) -> NativeError {
    match error {
        Errno::NOENT => NativeError::Missing,
        Errno::LOOP | Errno::NOTDIR => NativeError::Reparse,
        _ => NativeError::Load,
    }
}

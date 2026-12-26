use std::fs::File;
use std::ops::ControlFlow;
use std::path::Path;

use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat};

use super::{Entry, Listed, Skip, Visitor};

pub(crate) fn anchor(_: &Path) -> Result<File, Skip> {
    Ok(File::open("/")?)
}

/// The host path may cross from the system volume to the user's local data
/// volume. Below the granted directory even a local mount is a boundary.
pub(crate) fn descend(parent: &File, name: &str) -> Result<File, Skip> {
    let before =
        fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(std::io::Error::from)?;
    if !check(&before)?.directory {
        return Err(Skip::Special);
    }
    let flags = OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let dir =
        File::from(fs::openat(parent, name, flags, Mode::empty()).map_err(std::io::Error::from)?);
    let after = fs::fstat(&dir).map_err(std::io::Error::from)?;
    if before.st_dev != after.st_dev || check(&before)? != check(&after)? {
        return Err(Skip::Changed);
    }
    #[cfg(target_os = "macos")]
    if fs::fstatfs(&dir).map_err(std::io::Error::from)?.f_flags & libc::MNT_LOCAL.cast_unsigned()
        == 0
    {
        return Err(Skip::Special);
    }
    Ok(dir)
}

fn check(stat: &Stat) -> Result<Entry, Skip> {
    #[cfg(target_os = "macos")]
    if stat.st_flags & 0x4000_0000 != 0 {
        return Err(Skip::Offline);
    }
    let directory = match FileType::from_raw_mode(stat.st_mode) {
        FileType::Directory => true,
        FileType::RegularFile if stat.st_nlink == 1 => false,
        FileType::RegularFile | FileType::Symlink => return Err(Skip::Link),
        _ => return Err(Skip::Special),
    };
    Ok(Entry {
        id: stat.st_ino,
        directory,
    })
}

pub(crate) fn list(parent: &File, visit: &mut Visitor<'_>) -> Result<(), Skip> {
    let device = fs::fstat(parent).map_err(std::io::Error::from)?.st_dev;
    for row in Dir::read_from(parent).map_err(std::io::Error::from)? {
        let row = row.map_err(std::io::Error::from)?;
        let name = row.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let listed = Listed {
            name: name.to_str().map_err(|_| Skip::InvalidName),
            regular: row.file_type() == FileType::RegularFile,
            inspect: &|| {
                let stat = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(std::io::Error::from)?;
                if stat.st_dev != device {
                    return Err(Skip::Special);
                }
                check(&stat)
            },
        };
        if let ControlFlow::Break(()) = visit(listed) {
            break;
        }
    }
    Ok(())
}

pub(crate) fn open(parent: &File, name: &str, expected: Entry) -> Result<File, Skip> {
    let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW;
    #[cfg(target_os = "linux")]
    let file = {
        use rustix::fs::ResolveFlags;
        use std::os::fd::AsRawFd as _;

        let held = fs::openat2(
            parent,
            name,
            flags | OFlags::PATH,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_XDEV | ResolveFlags::NO_SYMLINKS,
        )
        .map_err(std::io::Error::from)?;
        if check(&fs::fstat(&held).map_err(std::io::Error::from)?)? != expected {
            return Err(Skip::Changed);
        }
        File::open(format!("/proc/self/fd/{}", held.as_raw_fd()))?
    };
    #[cfg(not(target_os = "linux"))]
    let file = {
        let kind = if expected.directory {
            OFlags::DIRECTORY
        } else {
            OFlags::RDONLY
        };
        let flags = flags | kind | OFlags::NONBLOCK | OFlags::NOCTTY;
        File::from(fs::openat(parent, name, flags, Mode::empty()).map_err(std::io::Error::from)?)
    };
    let opened = fs::fstat(&file).map_err(std::io::Error::from)?;
    if check(&opened)? != expected
        || opened.st_dev != fs::fstat(parent).map_err(std::io::Error::from)?.st_dev
    {
        return Err(Skip::Changed);
    }
    Ok(file)
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn refuses_dataless_folders_before_entering() {
    let mut info = fs::fstat(anchor(Path::new("/")).unwrap()).unwrap();
    info.st_flags |= 0x4000_0000;
    assert_eq!(check(&info).err(), Some(Skip::Offline));
}

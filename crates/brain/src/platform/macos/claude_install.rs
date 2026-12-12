use std::ffi::OsStr;
use std::fs::File;
use std::io::Read as _;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};

use kumochi_protocol::constants::{MAC_CLAUDE_BIN, MAC_CLAUDE_VERSIONS};
use kumochi_protocol::message::ClaudeVersion;
use rustix::fs::{AtFlags, Mode, OFlags, Stat, fstat, open, openat, readlinkat, statat};
use rustix::io::Errno;

use crate::engines::claude_code::install::FindError::{self, NotFound, Shim};

const DIRECTORY: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW_ANY)
    .union(OFlags::CLOEXEC);
const SF_DATALESS: u32 = 0x4000_0000;
const MH_EXECUTE: u32 = 2;

pub(crate) fn locate(profile: &Path) -> Result<PathBuf, FindError> {
    if !profile.is_absolute()
        || profile.components().collect::<PathBuf>().as_os_str() != profile.as_os_str()
        || profile.components().any(|part| {
            part == Component::ParentDir || part.as_os_str().eq_ignore_ascii_case("node_modules")
        })
    {
        return Err(Shim);
    }
    let initial = |error| {
        if error == Errno::NOENT {
            NotFound
        } else {
            Shim
        }
    };
    let local = profile.join(".local");
    let root = open(&local, DIRECTORY, Mode::empty()).map_err(initial)?;
    let bin = Path::new(MAC_CLAUDE_BIN);
    let dir =
        openat(&root, bin.parent().ok_or(Shim)?, DIRECTORY, Mode::empty()).map_err(initial)?;
    let name = bin.file_name().ok_or(Shim)?;
    let entry = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW).map_err(initial)?;
    if entry.st_mode & libc::S_IFMT != libc::S_IFLNK {
        executable(&dir, name, &entry)?;
        return Ok(local.join(bin));
    }

    let link = readlinkat(&dir, name, Vec::new()).map_err(|_| Shim)?;
    let target = OsStr::from_bytes(link.as_bytes());
    let version = Path::new(target).file_name().ok_or(Shim)?;
    let text = version.to_str().ok_or(Shim)?;
    if text.parse::<ClaudeVersion>().map_err(|_| Shim)?.to_string() != text {
        return Err(Shim);
    }
    let path = local.join(MAC_CLAUDE_VERSIONS).join(version);
    if target != path.as_os_str()
        && target
            != Path::new("..")
                .join(MAC_CLAUDE_VERSIONS)
                .join(version)
                .as_os_str()
    {
        return Err(Shim);
    }
    let versions =
        openat(&root, MAC_CLAUDE_VERSIONS, DIRECTORY, Mode::empty()).map_err(|_| Shim)?;
    let entry = statat(&versions, version, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| Shim)?;
    executable(&versions, version, &entry)?;
    Ok(path)
}

fn executable(dir: &impl AsFd, name: &OsStr, named: &Stat) -> Result<(), FindError> {
    let eligible = |s: &Stat| {
        s.st_mode & libc::S_IFMT == libc::S_IFREG
            && s.st_uid == rustix::process::geteuid().as_raw()
            && s.st_nlink == 1
            && s.st_mode & 0o122 == 0o100
            && s.st_flags & SF_DATALESS == 0
    };
    if !eligible(named) {
        return Err(Shim);
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = openat(dir, name, flags, Mode::empty()).map_err(|_| Shim)?;
    let held = fstat(&fd).map_err(|_| Shim)?;
    if !eligible(&held) || (held.st_dev, held.st_ino) != (named.st_dev, named.st_ino) {
        return Err(Shim);
    }
    let mut header = [0; 32];
    File::from(fd).read_exact(&mut header).map_err(|_| Shim)?;
    let [magic, cpu, _, kind, commands, bytes, _, _] =
        std::array::from_fn(|i| u32::from_le_bytes(header.as_chunks::<4>().0[i]));
    let native = match std::env::consts::ARCH {
        "aarch64" => 0x0100_000c,
        "x86_64" => 0x0100_0007,
        _ => return Err(Shim),
    };
    if magic != libc::MH_MAGIC_64
        || cpu != native
        || kind != MH_EXECUTE
        || commands == 0
        || commands > bytes / 8
        || !bytes.is_multiple_of(8)
        || i64::from(bytes) + 32 > held.st_size
    {
        return Err(Shim);
    }
    Ok(())
}

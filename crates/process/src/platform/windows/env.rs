//! A child's environment: the system values a child needs, read from the OS rather than its
//! parent's own environment, and the block `CreateProcessW` takes.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};

use windows_sys::Win32::System::SystemInformation::{
    GetSystemDirectoryW, GetSystemWindowsDirectoryW,
};

/// `SystemRoot`, `SystemDrive` and `PATH` (the system folder, then the Windows folder), from the
/// OS. Children such as Claude Code start `where.exe` and `reg.exe`, which live there.
///
/// # Errors
/// When the OS doesn't give the folders, or the Windows folder has no drive letter.
pub fn system_env() -> io::Result<Vec<(OsString, OsString)>> {
    // SAFETY: `buf` holds `len` writable units for the duration of each call.
    let windows = folder(|buf, len| unsafe { GetSystemWindowsDirectoryW(buf, len) })?;
    // SAFETY: as above.
    let system = folder(|buf, len| unsafe { GetSystemDirectoryW(buf, len) })?;
    let units: Vec<u16> = windows.encode_wide().collect();
    let drive = match units.as_slice() {
        [letter, colon, ..]
            if *colon == u16::from(b':')
                && u8::try_from(*letter).is_ok_and(|byte| byte.is_ascii_alphabetic()) =>
        {
            OsString::from_wide(&units[..2])
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the Windows folder has no drive letter",
            ));
        }
    };
    let mut path = system;
    path.push(";");
    path.push(&windows);
    Ok(vec![
        ("SystemRoot".into(), windows),
        ("SystemDrive".into(), drive),
        ("PATH".into(), path),
    ])
}

/// Calls `read` with a growing buffer until the folder fits.
fn folder(read: impl Fn(*mut u16, u32) -> u32) -> io::Result<OsString> {
    let mut buf = vec![0_u16; 261];
    loop {
        let len =
            u32::try_from(buf.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        let wrote = usize::try_from(read(buf.as_mut_ptr(), len))
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        if wrote == 0 {
            return Err(io::Error::last_os_error());
        }
        if wrote < buf.len() {
            buf.truncate(wrote);
            return Ok(OsString::from_wide(&buf));
        }
        buf.resize(wrote, 0);
    }
}

const NUL: u16 = 0;
const EQUALS: u16 = 0x3D;

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what)
}

/// A `CREATE_UNICODE_ENVIRONMENT` block: `NAME=value` entries sorted by ordinal uppercase,
/// each NUL-terminated, then one more NUL. An empty set is two NULs, never a null pointer, which
/// would inherit the parent's environment.
///
/// # Errors
/// `InvalidInput` for a name that's empty, holds `=` or NUL, or repeats another without regard
/// to case, or a value holding NUL.
pub fn environment_block(env: &[(OsString, OsString)]) -> io::Result<Vec<u16>> {
    let mut vars = Vec::with_capacity(env.len());
    for (name, value) in env {
        let name: Vec<u16> = name.encode_wide().collect();
        let value: Vec<u16> = value.encode_wide().collect();
        if name.is_empty() || name.contains(&EQUALS) || name.contains(&NUL) {
            return Err(invalid("bad environment name"));
        }
        if value.contains(&NUL) {
            return Err(invalid("environment value holds NUL"));
        }
        let folded: Vec<u16> = name.iter().map(|&unit| upper(unit)).collect();
        vars.push((folded, name, value));
    }
    vars.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    if vars.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(invalid("environment name repeated"));
    }
    let mut block = Vec::new();
    for (_, name, value) in vars {
        block.extend(name);
        block.push(EQUALS);
        block.extend(value);
        block.push(NUL);
    }
    if block.is_empty() {
        block.push(NUL);
    }
    block.push(NUL);
    Ok(block)
}

/// One UTF-16 unit in uppercase where it maps to exactly one unit, as Windows compares names.
fn upper(unit: u16) -> u16 {
    char::from_u32(u32::from(unit))
        .and_then(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(u), None) => u16::try_from(u32::from(u)).ok(),
                _ => None,
            }
        })
        .unwrap_or(unit)
}

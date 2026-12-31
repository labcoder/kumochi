use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;
use std::path::Path;

use core_foundation::url::CFURL;
use kumochi_process::SigningInfo;
use rustix::fs::{Mode, OFlags, fstat, open};
use rustix::process::Pid;
use security_framework::os::macos::code_signing::{
    Flags, GuestAttributes, SecCode, SecRequirement, SecStaticCode,
};

use super::super::leaf::parent_code::{AuditToken, guest};
use crate::engines::claude_code::install::FindError;

pub(super) const VENDOR: &str = r#"anchor apple generic and identifier "com.anthropic.claude-code"
    and certificate 1[field.1.2.840.113635.100.6.2.6] exists
    and certificate leaf[field.1.2.840.113635.100.6.1.13] exists
    and certificate leaf[subject.OU] = "Q6L2SF6YDW""#;

#[derive(Clone, serde::Deserialize, serde::Serialize)]
pub(crate) struct Image {
    path: OsString,
    file: (libc::dev_t, libc::ino_t, i64, i64),
    hash: Vec<u8>,
}

fn stamp(path: &Path) -> io::Result<(libc::dev_t, libc::ino_t, i64, i64)> {
    let flags = OFlags::NOFOLLOW_ANY | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = fstat(open(path, flags, Mode::empty())?)?;
    Ok((file.st_dev, file.st_ino, file.st_ctime, file.st_ctime_nsec))
}

impl Image {
    pub(crate) fn installed(home: &Path) -> Result<Self, FindError> {
        let path = super::super::claude_install::locate(home)?;
        Self::discover(&path).ok_or(FindError::Untrusted)
    }

    pub(super) fn path(&self) -> &Path {
        Path::new(&self.path)
    }

    pub(super) fn current(&self) -> bool {
        stamp(self.path()).ok() == Some(self.file)
    }

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self::verify(&std::env::current_exe().unwrap(), "always").unwrap()
    }

    #[cfg(test)]
    pub(crate) fn fixture_at(path: &Path) -> Self {
        Self {
            file: stamp(path).unwrap(),
            path: path.into(),
            ..Self::fixture()
        }
    }

    pub(super) fn discover(path: &Path) -> Option<Self> {
        Self::verify(path, VENDOR)
    }

    pub(super) fn verify(path: &Path, requirement: &str) -> Option<Self> {
        let file = stamp(path).ok()?;
        let url = CFURL::from_path(path, false)?;
        let code = SecStaticCode::from_path(&url, Flags::NONE).ok()?;
        code.check_validity(Flags::NO_NETWORK_ACCESS, &requirement.parse().ok()?)
            .ok()?;
        let hash = SigningInfo::sealed(&code)?.unique()?.bytes().to_vec();
        (stamp(path).ok()? == file).then_some(Self {
            path: path.as_os_str().to_owned(),
            file,
            hash,
        })
    }

    pub(super) fn same_build(token: &AuditToken) -> bool {
        let Ok(own) = SecCode::for_self(Flags::NONE) else {
            return false;
        };
        let Some(pin) =
            SigningInfo::running(&own).and_then(|info| Self::pin(info.unique()?.bytes()))
        else {
            return false;
        };
        own.check_validity(Flags::NO_NETWORK_ACCESS, &pin).is_ok()
            && guest(token)
                .is_some_and(|peer| peer.check_validity(Flags::NO_NETWORK_ACCESS, &pin).is_ok())
    }

    fn pin(digest: &[u8]) -> Option<SecRequirement> {
        let mut clause = String::from("cdhash H\"");
        for byte in digest {
            write!(clause, "{byte:02x}").ok()?;
        }
        clause.push('"');
        clause.parse().ok()
    }

    pub(super) fn matches(&self, child: Pid) -> bool {
        let Some(pin) = Self::pin(&self.hash) else {
            return false;
        };
        let mut attrs = GuestAttributes::new();
        attrs.set_pid(child.as_raw_pid());
        SecCode::copy_guest_with_attribues(None, &attrs, Flags::NONE)
            .and_then(|guest| guest.check_validity(Flags::NO_NETWORK_ACCESS, &pin))
            .is_ok()
            && self.current()
    }
}

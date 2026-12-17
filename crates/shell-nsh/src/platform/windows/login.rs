//! Open when Windows starts: the per-user Run value, named for this edition so a Dev build never
//! touches an installed Kumochi, holding this executable's quoted path, and Task Manager's Startup
//! apps record of it. The system's entry is the setting's only record.

use std::ffi::c_void;

use kumochi_protocol::constants::ProductIdentity;
use kumochi_shell_core::strings::Text;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
    RegGetValueW, RegSetKeyValueW,
};
use windows::core::HSTRING;

use crate::platform::{Login, LoginChange, LoginState, LoginWords, login_state};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

impl Login for super::Windows {
    const LOGIN: bool = !kumochi_protocol::constants::SCOPED_GATE;

    const WORDS: LoginWords = LoginWords {
        label: Text::SettingsOpenAtLoginWindows,
        refused: Text::SettingsLoginRefusedWindows,
        held: Text::SettingsLoginStartupApps,
        unread: Text::SettingsLoginUnreadWindows,
    };

    fn login() -> Option<LoginState> {
        Entry::user().state(&command()?)
    }

    fn set_login(to: LoginChange) -> bool {
        command().is_some_and(|command| Entry::user().set(to, &command))
    }
}

/// This executable's quoted path, as the Run value holds it.
fn command() -> Option<String> {
    if kumochi_protocol::constants::SCOPED_GATE {
        return None;
    }
    Some(format!("\"{}\"", std::env::current_exe().ok()?.display()))
}

/// Where the entry lives: the Run key, the Startup apps key beside it and the value's name.
struct Entry {
    root: HKEY,
    run: HSTRING,
    approved: HSTRING,
    name: HSTRING,
}

impl Entry {
    fn user() -> Self {
        Self {
            root: HKEY_CURRENT_USER,
            run: RUN.into(),
            approved: APPROVED.into(),
            name: ProductIdentity::ACTIVE.display_name.into(),
        }
    }

    fn state(&self, command: &str) -> Option<LoginState> {
        let run = self.run_value().ok()?;
        let approved = self.approved_flag().ok()?;
        Some(login_state(run.as_deref(), command, approved))
    }

    /// Writes or removes the value. An entry the user turned off in Startup apps is theirs: on
    /// is refused, and the record is never touched. A disabled record without a value reads off,
    /// so on writes the value for Task Manager to list.
    fn set(&self, to: LoginChange, command: &str) -> bool {
        if to == LoginChange::Off {
            // SAFETY: the key and value names are live NUL-terminated wide strings.
            let deleted = unsafe { RegDeleteKeyValueW(self.root, &self.run, &self.name) };
            return deleted.is_ok() || deleted == ERROR_FILE_NOT_FOUND;
        }
        match self.state(command) {
            Some(LoginState::Off) => {}
            state => return state == Some(LoginState::On),
        }
        let data: Vec<u16> = command.encode_utf16().chain([0]).collect();
        let Ok(size) = u32::try_from(data.len() * 2) else {
            return false;
        };
        // SAFETY: `data` is a live NUL-terminated UTF-16 string of `size` bytes, as REG_SZ takes.
        let written = unsafe {
            RegSetKeyValueW(
                self.root,
                &self.run,
                &self.name,
                REG_SZ.0,
                Some(data.as_ptr().cast::<c_void>()),
                size,
            )
        };
        written.is_ok()
    }

    /// The Run value, `None` when there's none.
    fn run_value(&self) -> Result<Option<String>, WIN32_ERROR> {
        let mut size = 0;
        // SAFETY: a size query: no buffer, `size` a live DWORD.
        let asked = unsafe {
            RegGetValueW(
                self.root,
                &self.run,
                &self.name,
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&raw mut size),
            )
        };
        if asked == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if asked.is_err() {
            return Err(asked);
        }
        let mut data = vec![0u16; usize::try_from(size).map_or(0, |size| size.div_ceil(2))];
        // SAFETY: `data` holds `size` writable bytes, and `size` says so.
        let read = unsafe {
            RegGetValueW(
                self.root,
                &self.run,
                &self.name,
                RRF_RT_REG_SZ,
                None,
                Some(data.as_mut_ptr().cast::<c_void>()),
                Some(&raw mut size),
            )
        };
        if read == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if read.is_err() {
            return Err(read);
        }
        let end = data
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(data.len());
        Ok(Some(String::from_utf16_lossy(&data[..end])))
    }

    /// The first byte of Startup apps' record of the value, `None` when there's none.
    fn approved_flag(&self) -> Result<Option<u8>, WIN32_ERROR> {
        let mut data = [0u8; 64];
        let mut size = u32::try_from(data.len()).unwrap_or(0);
        // SAFETY: `data` holds `size` writable bytes, and `size` says so.
        let read = unsafe {
            RegGetValueW(
                self.root,
                &self.approved,
                &self.name,
                RRF_RT_REG_BINARY,
                None,
                Some(data.as_mut_ptr().cast::<c_void>()),
                Some(&raw mut size),
            )
        };
        if read == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if read.is_err() {
            return Err(read);
        }
        Ok((size > 0).then_some(data[0]))
    }
}

#[cfg(test)]
mod tests;

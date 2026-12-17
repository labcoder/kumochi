//! The adapter against scratch keys of its own under the user's hive: never the real Run key.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::System::Registry::{REG_BINARY, RegDeleteTreeW};

use super::*;

const COMMAND: &str = r#""C:\Programs\Kumochi\kumochi.exe""#;

/// A scratch Run key and Startup apps key under a top-level key of their own, removed when
/// dropped. No key is shared, so one test's cleanup can't delete a key another is writing under.
struct Scratch {
    parent: HSTRING,
    entry: Entry,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let parent = format!(
            r"Software\Kumochi Tests login-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        Self {
            entry: Entry {
                root: HKEY_CURRENT_USER,
                run: format!(r"{parent}\Run").into(),
                approved: format!(r"{parent}\Approved").into(),
                name: "Kumochi Test".into(),
            },
            parent: parent.into(),
        }
    }

    /// Startup apps' record of the value, as Task Manager writes it: a flag byte, then a time.
    fn approve(&self, flag: u8) {
        let data = [flag, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        // SAFETY: `data` is a live buffer of the size given.
        let written = unsafe {
            RegSetKeyValueW(
                self.entry.root,
                &self.entry.approved,
                &self.entry.name,
                REG_BINARY.0,
                Some(data.as_ptr().cast::<c_void>()),
                12,
            )
        };
        assert!(written.is_ok(), "the scratch record");
    }

    fn put(&self, command: &str) {
        let data: Vec<u16> = command.encode_utf16().chain([0]).collect();
        let size = u32::try_from(data.len() * 2).expect("a short value");
        // SAFETY: `data` is a live NUL-terminated UTF-16 string of `size` bytes.
        let written = unsafe {
            RegSetKeyValueW(
                self.entry.root,
                &self.entry.run,
                &self.entry.name,
                REG_SZ.0,
                Some(data.as_ptr().cast::<c_void>()),
                size,
            )
        };
        assert!(written.is_ok(), "the scratch value");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // SAFETY: the scratch parent's name is a live NUL-terminated wide string.
        let removed = unsafe { RegDeleteTreeW(self.entry.root, &self.parent) };
        assert!(
            removed.is_ok() || std::thread::panicking(),
            "removed the scratch keys"
        );
    }
}

/// On writes this executable's quoted path and reads back on; off removes it, and a second off
/// is no failure. Mutations: write the path unquoted; fail an off with nothing to remove.
#[test]
fn on_writes_the_quoted_path_and_off_removes_it() {
    let scratch = Scratch::new();
    let entry = &scratch.entry;
    assert_eq!(entry.state(COMMAND), Some(LoginState::Off));
    assert!(entry.set(LoginChange::On, COMMAND));
    assert_eq!(entry.run_value(), Ok(Some(COMMAND.to_owned())));
    assert_eq!(entry.state(COMMAND), Some(LoginState::On));
    assert!(entry.set(LoginChange::Off, COMMAND));
    assert_eq!(entry.run_value(), Ok(None));
    assert!(
        entry.set(LoginChange::Off, COMMAND),
        "nothing left to remove"
    );
    assert_eq!(entry.state(COMMAND), Some(LoginState::Off));
}

/// A value another copy left reads off, and on takes it over for this executable.
#[test]
fn on_takes_over_another_copy_s_value() {
    let scratch = Scratch::new();
    scratch.put(r#""D:\old\kumochi.exe""#);
    assert_eq!(scratch.entry.state(COMMAND), Some(LoginState::Off));
    assert!(scratch.entry.set(LoginChange::On, COMMAND));
    assert_eq!(scratch.entry.state(COMMAND), Some(LoginState::On));
}

/// The user turned the entry off in Startup apps: it reads so, on refuses without writing, and
/// neither on nor off touches their record. Mutations: write the value anyway; clear the record.
#[test]
fn a_startup_apps_choice_is_the_user_s() {
    let scratch = Scratch::new();
    let entry = &scratch.entry;
    scratch.put(r#""D:\old\kumochi.exe""#);
    scratch.approve(3);
    assert_eq!(entry.state(COMMAND), Some(LoginState::OffInStartupApps));
    assert!(!entry.set(LoginChange::On, COMMAND), "refused");
    assert_eq!(
        entry.run_value(),
        Ok(Some(r#""D:\old\kumochi.exe""#.to_owned())),
        "nothing written"
    );
    assert!(entry.set(LoginChange::Off, COMMAND));
    assert_eq!(entry.approved_flag(), Ok(Some(3)), "their record stays");
    scratch.approve(2);
    assert!(entry.set(LoginChange::On, COMMAND), "turned back on there");
    assert_eq!(entry.state(COMMAND), Some(LoginState::On));
}

/// The row speaks of Windows and Task Manager's Startup apps, never of a Mac's settings.
/// Mutation: give Windows the Mac's words.
#[test]
fn the_row_names_windows_own_settings() {
    let strings = kumochi_shell_core::strings::Strings::english();
    let words = <crate::platform::Os as Login>::WORDS;
    assert_eq!(
        [words.label, words.refused, words.held, words.unread].map(|text| strings.get(text)),
        [
            "Open when Windows starts",
            "Windows said no to that one.",
            "Turned off in Task Manager's Startup apps. Turn it back on there.",
            "Couldn't read this from Windows.",
        ]
    );
}

/// The value names this executable by its whole path in quotes, so a path with spaces opens it.
/// Mutation: write the path unquoted.
#[test]
fn the_command_is_this_executable_quoted() {
    let exe = std::env::current_exe().expect("this test's executable");
    let command = command().expect("a command");
    assert_eq!(
        command.strip_prefix('"').and_then(|c| c.strip_suffix('"')),
        exe.to_str()
    );
}

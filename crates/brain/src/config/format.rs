//! Normal startup admits the settings format before opening persistent profile state.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use kumochi_protocol::constants::CONFIG_FILE;
use kumochi_protocol::message::ThreadId;
use toml::{Table, Value};

use super::Config;
use crate::BrainError;
use crate::platform::{self, SettingsRead};

const KEY: &str = "settings_format";
const VERSION: i64 = 1;

pub(crate) fn header() -> String {
    format!("{KEY} = {VERSION}\n")
}

fn current(table: &Table) -> bool {
    table.get(KEY).and_then(Value::as_integer) == Some(VERSION)
}

/// An already-authorized erase can keep known legacy voice listings without starting
/// that profile. An unknown format doesn't authorize interpreting its retention list.
pub(super) fn retention(text: &str) -> Option<Table> {
    let table = text.parse::<Table>().ok()?;
    (!table.contains_key(KEY) || current(&table)).then_some(table)
}

/// Called under the profile writer lock, before the store or authority can be initialized.
pub(crate) fn admit(
    dir: Option<&Path>,
    store: &Path,
    authority: &Path,
) -> Result<Config, BrainError> {
    let dir = dir.ok_or(BrainError::SettingsFormat)?;
    let path = dir.join(CONFIG_FILE);
    let table = match platform::read_settings(dir).map_err(|error| {
        if let SettingsRead::Read(kind) = error {
            tracing::warn!(?kind, "can't read the settings format");
        }
        BrainError::SettingsFormat
    })? {
        Some(text) => text
            .parse::<Table>()
            .ok()
            .filter(current)
            .ok_or(BrainError::SettingsFormat)?,
        None => {
            if !untouched(store, authority, &path) {
                return Err(BrainError::SettingsFormat);
            }
            let text = header();
            platform::write_settings(&path, text.as_bytes())
                .map_err(|_| BrainError::SettingsFormat)?;
            text.parse().expect("the settings format header is TOML")
        }
    };
    Ok(Config::read(Some(path), table, ThreadId(0)))
}

/// True only if there is no settings file or temp, store, authority, or recovery artifact.
pub(crate) fn untouched(store: &Path, authority: &Path, settings: &Path) -> bool {
    let databases = [store, authority].into_iter().flat_map(|path| {
        ["", "-wal", "-shm", "-journal"].map(|suffix| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        })
    });
    databases
        .chain(crate::store::purge_files(store))
        .chain([
            settings.to_owned(),
            settings.with_file_name(format!("{CONFIG_FILE}.tmp")),
        ])
        .all(|path| fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Scratch;

    #[test]
    fn a_fresh_profile_gets_a_current_marker_and_then_reads_saved_appearance() {
        let scratch = Scratch::new("settings-format-fresh");
        let dir = scratch.dir().to_owned();
        let store = scratch.db();
        let authority = dir.join("authority");
        let path = dir.join(CONFIG_FILE);
        let _fresh = admit(Some(&dir), &store, &authority).expect("fresh profile");
        assert_eq!(fs::read_to_string(&path).unwrap(), "settings_format = 1\n");
        fs::write(&store, "store now exists").unwrap();
        fs::write(
            &path,
            "settings_format = 1\n[appearance]\nlook = 'day'\nbackdrop = 'solid'\n",
        )
        .unwrap();
        let reopened = admit(Some(&dir), &store, &authority).expect("current profile");
        assert_eq!(
            reopened.view().appearance.look,
            kumochi_protocol::message::Look::Day
        );
        assert_eq!(
            reopened.view().appearance.backdrop,
            kumochi_protocol::message::Backdrop::Solid
        );
    }

    #[test]
    fn incompatible_settings_refuse_without_rewriting_or_creating_the_store() {
        let scratch = Scratch::new("settings-format-incompatible");
        let dir = scratch.dir().to_owned();
        fs::create_dir_all(&dir).unwrap();
        let store = scratch.db();
        let authority = dir.join("authority");
        let path = dir.join(CONFIG_FILE);
        for text in [
            "",
            "settings_format = 0\n",
            "settings_format = 2\n",
            "settings_format = '1'\n",
            "settings_format = [",
        ] {
            fs::write(&path, text).unwrap();
            assert!(
                matches!(
                    admit(Some(&dir), &store, &authority),
                    Err(BrainError::SettingsFormat)
                ),
                "{text:?}"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            assert!(!store.exists());
            assert!(!authority.exists());
        }
    }

    #[test]
    fn a_missing_marker_with_old_profile_files_is_not_fresh() {
        let scratch = Scratch::new("settings-format-missing");
        let dir = scratch.dir().to_owned();
        fs::create_dir_all(&dir).unwrap();
        let store = scratch.db();
        let authority = dir.join("authority");
        let purge = crate::store::purge_files(&store).next().unwrap();
        let temp = dir.join(format!("{CONFIG_FILE}.tmp"));
        for evidence in [&store, &authority, &purge, &temp] {
            fs::write(evidence, "old profile").unwrap();
            assert!(
                matches!(
                    admit(Some(&dir), &store, &authority),
                    Err(BrainError::SettingsFormat)
                ),
                "{evidence:?}"
            );
            assert!(!dir.join(CONFIG_FILE).exists());
            assert_eq!(fs::read_to_string(evidence).unwrap(), "old profile");
            fs::remove_file(evidence).unwrap();
        }
    }

    #[test]
    fn retention_reads_legacy_and_current_voice_lists_but_not_an_unknown_format() {
        use kumochi_protocol::voice::VoicePart;

        let listing = "[voice]\ninstalled = ['spoken-replies']\n";
        for text in [
            listing.to_owned(),
            format!("settings_format = 1\n{listing}"),
        ] {
            assert_eq!(
                Config::retained_parts(&text),
                Some(vec![VoicePart::SpokenReplies])
            );
        }
        assert_eq!(
            Config::retained_parts(&format!("settings_format = 2\n{listing}")),
            None
        );
    }
}

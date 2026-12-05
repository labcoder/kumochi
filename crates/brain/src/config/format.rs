//! Normal startup admits the settings format before opening persistent profile state.

use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use kumochi_protocol::constants::{
    CONFIG_FILE, SETTINGS_FORMAT_KEY as KEY, SETTINGS_FORMAT_VERSION as VERSION,
};
use kumochi_protocol::message::ThreadId;
use toml::{Table, Value};

use super::Config;
use crate::BrainError;
use crate::platform::{self, SettingsRead, SettingsWrite};

const LOCAL_MARKER: &str = "profile-settings-v1";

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
    admit_confirming(dir, store, authority, File::sync_all)
}

fn admit_confirming(
    dir: Option<&Path>,
    store: &Path,
    authority: &Path,
    confirm: impl FnOnce(&File) -> std::io::Result<()>,
) -> Result<Config, BrainError> {
    let dir = dir.ok_or(BrainError::SettingsUnavailable)?;
    let path = dir.join(CONFIG_FILE);
    let text = platform::read_settings(dir).map_err(|error| {
        if let SettingsRead::Read(kind) = error {
            tracing::warn!(?kind, "can't read the settings format");
        }
        BrainError::SettingsUnavailable
    })?;
    let local = authority.with_file_name(LOCAL_MARKER);
    let split_roots = authority.parent() != Some(dir);
    let local_exists = if split_roots {
        local_marked(&local)?
    } else {
        false
    };
    if split_roots && !local_exists && !absent(databases_and_recovery(store, authority))? {
        return Err(BrainError::SettingsFormat);
    }
    let table = if let Some(text) = text {
        text.parse::<Table>()
            .ok()
            .filter(current)
            .ok_or(BrainError::SettingsFormat)?
    } else {
        if !absent(databases_and_recovery(store, authority).chain([path.clone()]))? {
            return Err(BrainError::SettingsFormat);
        }
        let text = header();
        platform::write_settings(&path, text.as_bytes()).map_err(|error| match error {
            SettingsWrite::Unchanged(_) => BrainError::SettingsUnavailable,
            SettingsWrite::Unconfirmed => BrainError::SettingsUnconfirmed,
        })?;
        text.parse().expect("the settings format header is TOML")
    };
    if split_roots {
        let parent = authority.parent().ok_or(BrainError::SettingsUnavailable)?;
        platform::product_folder(parent).map_err(|_| BrainError::SettingsUnavailable)?;
        let marker = OpenOptions::new()
            .write(true)
            .create_new(!local_exists)
            .open(local)
            .map_err(|_| BrainError::SettingsUnavailable)?;
        let meta = marker
            .metadata()
            .map_err(|_| BrainError::SettingsUnavailable)?;
        if !meta.is_file() || meta.len() != 0 {
            return Err(BrainError::SettingsFormat);
        }
        confirm(&marker).map_err(|_| BrainError::SettingsUnconfirmed)?;
    }
    Ok(Config::read(Some(path), table, ThreadId(0)))
}

fn local_marked(path: &Path) -> Result<bool, BrainError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() == 0 => Ok(true),
        Ok(_) => Err(BrainError::SettingsFormat),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(BrainError::SettingsUnavailable),
    }
}

/// True only if there is no settings file or temp, store, authority, or recovery artifact.
pub(crate) fn untouched(store: &Path, authority: &Path, settings: &Path) -> bool {
    absent(databases_and_recovery(store, authority).chain([
        settings.to_owned(),
        settings.with_file_name(format!("{CONFIG_FILE}.tmp")),
    ]))
    .unwrap_or(false)
}

fn databases_and_recovery<'a>(
    store: &'a Path,
    authority: &'a Path,
) -> impl Iterator<Item = PathBuf> + 'a {
    let databases = [store, authority].into_iter().flat_map(|path| {
        ["", "-wal", "-shm", "-journal"].map(|suffix| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        })
    });
    databases.chain(crate::store::purge_files(store))
}

fn absent(paths: impl Iterator<Item = PathBuf>) -> Result<bool, BrainError> {
    for path in paths {
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(BrainError::SettingsUnavailable),
            Ok(_) => return Ok(false),
        }
    }
    Ok(true)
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
        for evidence in [&store, &authority, &purge] {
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
    fn a_fresh_profile_can_retry_after_an_interrupted_marker_write() {
        let scratch = Scratch::new("settings-format-temp");
        let dir = scratch.dir();
        fs::create_dir_all(dir).unwrap();
        let temp = dir.join(format!("{CONFIG_FILE}.tmp"));
        let authority = dir.join("authority");
        fs::create_dir(&temp).unwrap();
        assert!(matches!(
            admit(Some(dir), &scratch.db(), &authority),
            Err(BrainError::SettingsUnavailable)
        ));
        fs::remove_dir(&temp).unwrap();
        fs::write(&temp, "interrupted").unwrap();
        assert!(admit(Some(dir), &scratch.db(), &authority).is_ok());
        assert_eq!(
            fs::read_to_string(dir.join(CONFIG_FILE)).unwrap(),
            "settings_format = 1\n"
        );
        assert!(!temp.exists());
    }

    #[test]
    fn shared_roaming_settings_do_not_authorize_an_old_local_store() {
        let scratch = Scratch::new("settings-format-roaming");
        let dir = scratch.dir();
        let old = dir.join("old");
        let fresh = dir.join("fresh");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&fresh).unwrap();
        let store = old.join("store");
        fs::write(&store, "old store").unwrap();
        let fresh_store = fresh.join("store");
        let fresh_authority = fresh.join("authority");
        assert!(admit(Some(dir), &fresh_store, &fresh_authority).is_ok());
        fs::write(&fresh_store, "new store").unwrap();
        assert!(admit(Some(dir), &fresh_store, &fresh_authority).is_ok());
        assert!(matches!(
            admit(Some(dir), &store, &old.join("authority")),
            Err(BrainError::SettingsFormat)
        ));
        assert_eq!(fs::read_to_string(store).unwrap(), "old store");
        assert!(!old.join(LOCAL_MARKER).exists());
    }

    #[test]
    fn a_visible_local_marker_does_not_admit_startup_until_its_flush_succeeds() {
        let scratch = Scratch::new("settings-format-visible-marker");
        let dir = scratch.dir();
        let local = dir.join("local");
        fs::create_dir_all(&local).unwrap();
        let store = local.join("store");
        let authority = local.join("authority");
        for _ in 0..2 {
            let result = admit_confirming(Some(dir), &store, &authority, |_| {
                Err(std::io::Error::other("fixture refuses the flush"))
            });
            assert!(matches!(result, Err(BrainError::SettingsUnconfirmed)));
            assert_eq!(fs::metadata(local.join(LOCAL_MARKER)).unwrap().len(), 0);
            assert!(!store.exists());
            assert!(!authority.exists());
        }
        assert!(admit(Some(dir), &store, &authority).is_ok());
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

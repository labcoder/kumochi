use std::fs::File;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;

use unicode_normalization::UnicodeNormalization as _;

use super::{Document, Folder, MAX_DEPTH, Skip, Unread, disk, running, text};

impl Folder {
    /// Both arguments come from the host, using absolute, long paths. Retain this
    /// folder, not the display path, as the authority for reads.
    pub(crate) fn open(root: &Path, private: &[PathBuf]) -> Result<Self, Skip> {
        disk::local_only(|| {
            let key = absolute(root)?;
            if private.is_empty() {
                return Err(Skip::Private);
            }
            let mut blocked = Vec::new();
            for path in private {
                let own = absolute(path)?;
                if key.starts_with(&own) {
                    return Err(Skip::Private);
                }
                if let Ok(relative) = own.strip_prefix(&key) {
                    blocked.push(relative.to_owned());
                }
            }
            let mut dir = disk::anchor(root)?;
            for part in root.components() {
                if let Component::Normal(name) = part {
                    let name = name.to_str().ok_or(Skip::InvalidName)?;
                    valid(name)?;
                    dir = disk::descend(&dir, name)?;
                }
            }
            blocked.sort_unstable();
            let mut private = Vec::new();
            for path in blocked {
                if !private
                    .iter()
                    .any(|(ancestor, _)| path.starts_with(ancestor))
                {
                    let id = private_id(&dir, &path)?;
                    private.push((path, id));
                }
            }
            Ok(Self { root: dir, private })
        })
    }

    pub(super) fn admit(&self, path: &Path, entry: disk::Entry) -> Result<(), Skip> {
        if !self.private.is_empty() {
            let key = folded(path)?;
            if self
                .private
                .iter()
                .any(|(blocked, id)| key.starts_with(blocked) || *id == Some(entry.id))
            {
                return Err(Skip::Private);
            }
        }
        Ok(())
    }

    pub(crate) fn read(&mut self, path: &Path, stop: &AtomicBool) -> Result<Document, Unread> {
        disk::local_only(|| {
            if path.as_os_str().len() > 16 * 1024
                || path
                    .components()
                    .any(|part| !matches!(part, Component::Normal(_)))
            {
                return Err(Skip::InvalidName);
            }
            let mut opened = None;
            let mut relative = PathBuf::new();
            for (depth, part) in path.iter().enumerate() {
                running(stop)?;
                if depth >= MAX_DEPTH {
                    return Err(Skip::TooDeep);
                }
                let name = part.to_str().ok_or(Skip::InvalidName)?;
                valid(name)?;
                relative.push(name);
                let parent = opened.as_ref().unwrap_or(&self.root);
                let entry = disk::lookup(parent, name, stop)?;
                self.admit(&relative, entry)?;
                opened = Some(disk::open(parent, name, entry)?);
            }
            let file = opened.ok_or(Skip::InvalidName)?;
            text::read(&file, path, stop)
        })
        .map_err(|reason| Unread {
            path: path.to_owned(),
            reason,
        })
    }
}

fn private_id(root: &File, path: &Path) -> Result<Option<u64>, Skip> {
    let mut opened = None;
    let mut parts = path.iter().peekable();
    while let Some(part) = parts.next() {
        let parent = opened.as_ref().unwrap_or(root);
        let mut found = None;
        disk::list(parent, &mut |listed| {
            if let Ok(name) = listed.name
                && fold(name).as_str() == part
            {
                found = Some((listed.inspect)().map(|entry| (name.to_owned(), entry)));
                return std::ops::ControlFlow::Break(());
            }
            std::ops::ControlFlow::Continue(())
        })?;
        let Some((name, entry)) = found.transpose()? else {
            return Ok(None);
        };
        let admission = valid(&name);
        if parts.peek().is_none() || matches!(admission, Err(Skip::Private)) {
            return Ok(Some(entry.id));
        }
        admission?;
        if !entry.directory {
            return Err(Skip::Special);
        }
        opened = Some(disk::open(parent, &name, entry)?);
    }
    Err(Skip::Private)
}

fn absolute(path: &Path) -> Result<PathBuf, Skip> {
    if !path.is_absolute()
        || path.components().any(|c| match c {
            Component::ParentDir => true,
            Component::Normal(name) => name
                .to_str()
                .is_none_or(|name| matches!(valid(name), Err(Skip::InvalidName))),
            _ => false,
        })
    {
        return Err(Skip::InvalidName);
    }
    folded(path)
}

fn folded(path: &Path) -> Result<PathBuf, Skip> {
    let text = path.to_str().ok_or(Skip::InvalidName)?;
    Ok(PathBuf::from(fold(
        text.strip_prefix(r"\\?\").unwrap_or(text),
    )))
}

pub(super) fn fold(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.nfc().flat_map(char::to_lowercase).collect()
    }
}

pub(super) fn valid(name: &str) -> Result<String, Skip> {
    if name.trim().is_empty()
        || name.ends_with([' ', '.'])
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '~'])
        || name.chars().any(char::is_control)
    {
        return Err(Skip::InvalidName);
    }
    let lower = fold(name);
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    if matches!(
        stem,
        "aux" | "con" | "nul" | "prn" | "conin$" | "conout$" | "clock$"
    ) || ["com", "lpt"].iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|tail| tail.chars().count() == 1 && "0123456789¹²³".contains(tail))
    }) {
        return Err(Skip::InvalidName);
    }
    if lower.ends_with(".icloud") {
        return Err(Skip::Offline);
    }
    if lower.starts_with('.')
        || matches!(
            stem,
            "appdata"
                | "programdata"
                | "library"
                | "keychains"
                | "keychain"
                | "vault"
                | "user data"
                | "profiles"
                | "local state"
                | "web data"
                | "login data"
                | "login data for account"
                | "cookies"
                | "logins"
                | "key4"
                | "key3"
                | "signons"
                | "saved logins"
                | "session"
                | "sessions"
                | "auth"
                | "hosts"
                | "settings"
                | "config"
                | "preferences"
                | "secure preferences"
                | "id_rsa"
                | "id_dsa"
                | "id_ecdsa"
                | "id_ed25519"
        )
        || lower.starts_with("login data-")
        || lower.starts_with("cookies-")
        || lower.split(|c: char| !c.is_alphanumeric()).any(|word| {
            matches!(
                word,
                "credentials"
                    | "passwords"
                    | "password"
                    | "token"
                    | "tokens"
                    | "secret"
                    | "secrets"
                    | "oauth"
            )
        })
        || matches!(
            lower.rsplit('.').next(),
            Some(
                "pem"
                    | "p12"
                    | "pfx"
                    | "key"
                    | "kdbx"
                    | "keychain-db"
                    | "sqlite"
                    | "sqlite3"
                    | "db"
                    | "sqlite-wal"
                    | "db-wal"
            )
        )
    {
        return Err(Skip::Private);
    }
    Ok(lower)
}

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
            let mut root_name = String::new();
            for part in root.components() {
                if let Component::Normal(name) = part {
                    let name = name.to_str().ok_or(Skip::InvalidName)?;
                    let key = valid(name)?;
                    store(&root_name, &key)?;
                    root_name = key;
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
                    let id = private_id(&dir, &root_name, &path)?;
                    private.push((path, id));
                }
            }
            Ok(Self {
                root: dir,
                root_name,
                private,
            })
        })
    }

    pub(super) fn admit(&self, path: &Path, entry: disk::Entry) -> Result<(), Skip> {
        if entry.directory {
            let parent = path
                .parent()
                .and_then(Path::file_name)
                .and_then(|n| n.to_str());
            let parent = parent.map(fold);
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or(Skip::InvalidName)?;
            store(parent.as_deref().unwrap_or(&self.root_name), &fold(name))?;
        }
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

fn private_id(root: &File, root_name: &str, path: &Path) -> Result<Option<u64>, Skip> {
    let mut opened = None;
    let mut parts = path.iter().peekable();
    let mut parent_name = root_name;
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
        let key = part.to_str().ok_or(Skip::InvalidName)?;
        let admission = valid(&name).and_then(|_| store(parent_name, key));
        parent_name = key;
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

fn store(parent: &str, name: &str) -> Result<(), Skip> {
    if matches!(
        (parent, name),
        (
            "library",
            "keychains"
                | "application support"
                | "preferences"
                | "containers"
                | "group containers"
                | "cookies"
                | "safari"
        ) | ("appdata", "local" | "locallow" | "roaming")
            | ("microsoft", "vault" | "credentials" | "protect")
            | ("firefox" | "thunderbird", "profiles")
            | (
                "chrome" | "edge" | "brave-browser" | "chromium",
                "user data"
            )
    ) {
        return Err(Skip::Private);
    }
    Ok(())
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
        || name.contains(['/', '\\', ':'])
        || cfg!(windows) && name.contains(['*', '?', '"', '<', '>', '|', '~'])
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
    if private_name(&lower) {
        return Err(Skip::Private);
    }
    Ok(lower)
}

fn private_name(lower: &str) -> bool {
    matches!(
        lower,
        ".ds_store"
            | ".claude"
            | ".claude.json"
            | ".credentials.json"
            | ".codex"
            | ".gemini"
            | ".anthropic"
            | ".openai"
            | ".ssh"
            | ".aws"
            | ".config"
            | ".azure"
            | ".gnupg"
            | ".kube"
            | ".docker"
            | ".mozilla"
            | ".thunderbird"
            | ".password-store"
            | ".netrc"
            | ".npmrc"
            | ".git"
            | ".git-credentials"
            | ".authinfo"
            | ".env"
            | ".local"
            | "credentials"
            | "credentials.json"
            | "credentials.ini"
            | "credentials.yml"
            | "credentials.yaml"
            | "tokens"
            | "token.json"
            | "tokens.json"
            | "oauth.json"
            | "secrets.json"
            | "passwords"
            | "passwords.csv"
            | "passwords.json"
            | "passwords.txt"
            | "login data"
            | "login data for account"
            | "local state"
            | "web data"
            | "cookies"
            | "logins.json"
            | "key4.db"
            | "key3.db"
            | "signons.sqlite"
            | "saved logins"
            | "auth.json"
            | "hosts.yml"
            | "settings.json"
            | "preferences"
            | "secure preferences"
            | "id_rsa"
            | "id_dsa"
            | "id_ecdsa"
            | "id_ed25519"
    ) || lower.starts_with(".env.")
        || lower.starts_with(".claude.json.")
        || lower.starts_with(".credentials.json.")
        || lower.starts_with("login data-")
        || lower.starts_with("cookies-")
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
}

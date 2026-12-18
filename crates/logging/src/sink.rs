//! File ownership boundary for the shared logger.

use std::io;

use time::Date;

pub(crate) mod owner;

/// Why a log file couldn't be opened or pruned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Creating, opening or writing the file failed.
    #[error("log object operation failed")]
    Open(io::ErrorKind),
    /// The file or its folder failed admission: owner, mode, type or identity.
    #[error("log object admission refused")]
    SecurityRefused,
    /// A READY check could not revalidate the held directory chain.
    #[error("held log storage no longer passes admission")]
    StorageRefused,
}

#[derive(Debug, Default)]
pub(crate) struct Retention {
    pub(crate) skipped: usize,
    pub(crate) incomplete: bool,
}

pub(crate) trait Log: Send + Sync {
    fn append(&self, bytes: &[u8]) -> io::Result<()>;
    fn flush(&self) -> io::Result<()>;
}

pub(crate) trait Store: Send + 'static {
    type Log: Log + 'static;
    fn check_storage(&self) -> Result<(), Error>;
    fn open(&mut self, day: Date) -> Result<Self::Log, Error>;
    fn retain(&mut self, current: &Self::Log) -> Result<Retention, Error>;
    fn reopen_removed(&mut self, current: &Self::Log) -> Result<Option<Self::Log>, Error>;
}

pub(crate) fn filename(prefix: &str, day: Date) -> Result<String, Error> {
    if prefix.is_empty()
        || !prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        || !(1..=9999).contains(&day.year())
    {
        return Err(Error::Open(io::ErrorKind::InvalidInput));
    }
    Ok(format!("{prefix}.{day}.log"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_names_are_exact_and_reject_invalid_prefixes_or_years() {
        let date = Date::from_calendar_date(2026, time::Month::November, 8).unwrap();
        assert_eq!(
            filename("shell-dev", date).unwrap(),
            "shell-dev.2026-11-08.log"
        );
        for prefix in ["", "../escape", "a.b", "a/b", "a\\b"] {
            assert_eq!(
                filename(prefix, date),
                Err(Error::Open(io::ErrorKind::InvalidInput))
            );
        }
        assert_eq!(
            filename("shell-dev", Date::MIN),
            Err(Error::Open(io::ErrorKind::InvalidInput))
        );
    }
}

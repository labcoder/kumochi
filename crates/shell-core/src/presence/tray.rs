//! The tray menu every shell shows: its items, and what a pick from it was. Plain data; each
//! system's tray draws it.

/// What one menu shows, borrowed from the owner for as long as the menu is open.
#[derive(Debug)]
pub struct TrayMenu<'a> {
    /// The Open item, if this shell offers it.
    pub open: Option<&'a str>,
    /// The Open as window item, if this shell offers it.
    pub open_window: Option<&'a str>,
    /// The Settings item, if this shell offers it.
    pub settings: Option<&'a str>,
    /// The title of the submenu that holds `positions`.
    pub position_menu: &'a str,
    /// The nine dock positions, in the order [`TrayPick::Position`] indexes.
    pub positions: &'a [String; 9],
    /// The Stop or Clear item, while the peek offers the drawing's Esc.
    pub escape: Option<&'a str>,
    /// The Retry item, if this shell offers it.
    pub retry: Option<&'a str>,
    /// The Restart to update item, above Quit, while a newer version can be installed.
    pub update: Option<&'a str>,
    /// The Quit item.
    pub quit: &'a str,
    /// The position to check, `0..9`.
    pub position: usize,
    /// Retry is greyed out, and refused, unless this is set.
    pub retry_enabled: bool,
}

/// What the user picked from the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayPick {
    Open,
    OpenWindow,
    Settings,
    /// One of the nine positions, `0..9`.
    Position(usize),
    /// Stop or Clear, only while it was shown.
    Escape,
    /// Retry, only while it was enabled.
    Retry,
    /// Restart to update, only while it was shown.
    Update,
    /// Quit.
    Quit,
}

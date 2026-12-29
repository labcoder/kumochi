//! Where the app view is: its tab, its Settings section, and where the keyboard goes when either
//! changes. The docked panel presents it now; the window shares it in D7.

use super::wanted::{Landing, Tab};

/// A Settings section, in sidebar order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    General,
    #[default]
    Appearance,
    Connections,
    Models,
    Voice,
    Shortcut,
    Privacy,
    About,
}

/// A Settings row a link can name. Its section is where the row lives, so the two can't
/// disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Privacy's "Kumo can see what you see" switch.
    ShowScreen,
    ReportProblem,
}

impl Row {
    #[must_use]
    pub fn section(self) -> Section {
        match self {
            Self::ShowScreen => Section::Privacy,
            Self::ReportProblem => Section::About,
        }
    }
}

/// Where a link into Settings lands: a section, or a row that implies its section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTarget {
    Section(Section),
    Row(Row),
}

/// How a tab came to be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    /// An arrow, Home or End moved the tab list's focus onto it.
    Roved,
    /// A click, or Enter or Space on the focused tab.
    Activated,
}

/// Where the keyboard goes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Composer,
    Tabs,
    Section(Section),
    Row(Row),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Navigation {
    tab: Tab,
    section: Section,
}

impl Default for Navigation {
    /// Every ordinary opening lands on Chat.
    fn default() -> Self {
        Self {
            tab: Tab::Chat,
            section: Section::default(),
        }
    }
}

impl Navigation {
    pub fn tab(self) -> Tab {
        self.tab
    }

    pub fn section(self) -> Section {
        self.section
    }

    /// Selects `tab`. Roving keeps the keyboard on the tabs; activating a tab moves it into what
    /// the tab is for: the message box for Chat, the section for Settings.
    pub fn choose(&mut self, tab: Tab, intent: Intent) -> Focus {
        self.tab = tab;
        match (intent, tab) {
            (Intent::Roved, _) | (Intent::Activated, Tab::Tasks) => Focus::Tabs,
            (Intent::Activated, Tab::Chat) => Focus::Composer,
            (Intent::Activated, Tab::Settings) => Focus::Section(self.section),
        }
    }

    /// Goes to `landing` as a press there would, and to the message box for an open or new task.
    pub fn land(&mut self, landing: Landing) -> Focus {
        match landing {
            Landing::Tab(tab) => self.choose(tab, Intent::Activated),
            Landing::Settings(target) => self.settings(Some(target)),
            Landing::Task => {
                self.tab = Tab::Tasks;
                Focus::Composer
            }
        }
    }

    /// Opens Settings at `target` (Ctrl+, opens it at the current section), from any tab.
    pub fn settings(&mut self, target: Option<SettingsTarget>) -> Focus {
        let focus = match target {
            Some(SettingsTarget::Section(section)) => {
                self.section = section;
                Focus::Section(section)
            }
            Some(SettingsTarget::Row(row)) => {
                self.section = row.section();
                Focus::Row(row)
            }
            None => Focus::Section(self.section),
        };
        self.tab = Tab::Settings;
        focus
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roving_stays_on_the_tabs_and_activating_moves_into_the_tab() {
        let mut at = Navigation::default();
        assert_eq!(at.tab(), Tab::Chat);
        assert_eq!(at.choose(Tab::Settings, Intent::Roved), Focus::Tabs);
        assert_eq!(at.choose(Tab::Chat, Intent::Roved), Focus::Tabs);
        assert_eq!(at.tab(), Tab::Chat, "roving selects as it moves");
        assert_eq!(
            at.choose(Tab::Chat, Intent::Activated),
            Focus::Composer,
            "Enter or Space on the selected Chat tab"
        );
        assert_eq!(at.choose(Tab::Tasks, Intent::Activated), Focus::Tabs);
        assert_eq!(
            at.choose(Tab::Settings, Intent::Activated),
            Focus::Section(Section::Appearance)
        );
    }

    #[test]
    fn settings_opens_at_its_target_or_where_it_was_left() {
        let mut at = Navigation::default();
        assert_eq!(
            at.settings(Some(SettingsTarget::Section(Section::Privacy))),
            Focus::Section(Section::Privacy)
        );
        at.choose(Tab::Chat, Intent::Activated);
        assert_eq!(
            at.section(),
            Section::Privacy,
            "the section outlives the tab"
        );
        assert_eq!(at.settings(None), Focus::Section(Section::Privacy));
        assert_eq!(at.tab(), Tab::Settings);
        at.choose(Tab::Tasks, Intent::Roved);
        assert_eq!(
            at.settings(None),
            Focus::Section(Section::Privacy),
            "from Tasks too"
        );
    }

    #[test]
    fn a_landing_goes_where_its_press_would_and_a_new_task_to_its_box() {
        let mut at = Navigation::default();
        assert_eq!(at.land(Landing::Tab(Tab::Tasks)), Focus::Tabs);
        assert_eq!(at.land(Landing::Tab(Tab::Chat)), Focus::Composer);
        assert_eq!(at.land(Landing::Task), Focus::Composer);
        assert_eq!(at.tab(), Tab::Tasks);
        let row = SettingsTarget::Row(Row::ShowScreen);
        assert_eq!(at.land(Landing::Settings(row)), Focus::Row(Row::ShowScreen));
    }

    #[test]
    fn a_row_target_lands_in_its_section() {
        let mut at = Navigation::default();
        assert_eq!(
            at.settings(Some(SettingsTarget::Row(Row::ShowScreen))),
            Focus::Row(Row::ShowScreen)
        );
        assert_eq!(
            at.section(),
            Section::Privacy,
            "the row implies its section"
        );
        assert_eq!(at.tab(), Tab::Settings);
        assert_eq!(Row::ShowScreen.section(), Section::Privacy);
        at.choose(Tab::Chat, Intent::Activated);
        assert_eq!(
            at.choose(Tab::Settings, Intent::Activated),
            Focus::Section(Section::Privacy),
            "a plain tab press keeps the section the row left"
        );
    }
}

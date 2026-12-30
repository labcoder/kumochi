//! Settings → About: a large Kumo, the name, version and build, where to read more, and the
//! licenses, and a draft the person can send in their mail app.

use std::fmt::Write as _;
use std::path::PathBuf;

use kumochi_protocol::BUILD_ID;
use kumochi_protocol::constants::{
    DISPLAY_NAME, DOCUMENTS, HELP_URL, SOURCE_URL, SUPPORT_ADDRESS, UPDATE_INSTALL_TRIES,
};
use kumochi_protocol::message::{UpdateCheck, UpdateDownload, UpdateView};
use kumochi_shell_core::button;
use kumochi_shell_core::strings::Text;
use nsh_base::collapsible;
use nsh_core::element::{
    Accessible, Element as _, ElementRef, ElementTarget, IntoElement, ParentElement, SharedString,
    Signal, Styled, computed, element_ref, px, reduce_motion, signal, view, when,
};
use nsh_core::geometry::relative;
use nsh_core::{LiveRegion, RevealOptions, ScrollAlignment};
use time::macros::format_description;
use time::{PrimitiveDateTime, UtcDateTime};

use super::super::erase::Screen;
use super::{GeneralPress, PreferencePress, PrivacyPress, problem};
use crate::platform::chat_view::{COPIED_FOR, Note, Notes, copy, now_ms};
use crate::platform::{Aids as _, Os};
use crate::ui::button::{Kind, action, action_button, compact_link_with_confirmation, growing};
use crate::ui::disclosure::trigger;
use crate::ui::setting::{large_text, row};
use crate::ui::switch::switch;
use crate::ui::text::{body, caption, heading, muted};
use crate::ui::theme::{Size, length};
use crate::words::catalog;

/// One of Kumochi's own packaged documents. It is the only way to name what About opens: no path
/// is ever passed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Document {
    License,
    Notices,
    /// The speech models people can install, each under its own license.
    Parakeet,
    Phonon,
    Supertonic,
    Lfm3Audio,
}

impl Document {
    pub(crate) const ALL: [Self; DOCUMENTS.len()] = [
        Self::License,
        Self::Notices,
        Self::Parakeet,
        Self::Phonon,
        Self::Supertonic,
        Self::Lfm3Audio,
    ];

    /// The name the package gives it.
    fn shipped(self) -> &'static str {
        DOCUMENTS[self.index()].1
    }

    /// The shipped name joined to this package's documents directory.
    pub(crate) fn path(self) -> Option<PathBuf> {
        Some(Os::documents_dir(&std::env::current_exe().ok()?)?.join(self.shipped()))
    }

    /// Whether it's there to open. Reads the file system, so never on the UI thread.
    pub(crate) fn found(self) -> bool {
        self.path().is_some_and(|path| path.is_file())
    }

    const fn index(self) -> usize {
        match self {
            Self::License => 0,
            Self::Notices => 1,
            Self::Parakeet => 2,
            Self::Phonon => 3,
            Self::Supertonic => 4,
            Self::Lfm3Audio => 5,
        }
    }

    fn label(self) -> Text {
        match self {
            Self::License => Text::AboutLicense,
            Self::Notices => Text::AboutNotices,
            Self::Parakeet => Text::AboutParakeet,
            Self::Phonon => Text::AboutPhonon,
            Self::Supertonic => Text::AboutSupertonic,
            Self::Lfm3Audio => Text::AboutLfm3Audio,
        }
    }
}

/// What About shows: the documents this build can open, and whether the last one failed to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AboutDisplay {
    pub(crate) shipped: [bool; Document::ALL.len()],
    pub(crate) failed: bool,
}

impl AboutDisplay {
    pub(crate) const fn offers(self, document: Document) -> bool {
        self.shipped[document.index()]
    }
}

pub(super) fn content(
    screen: Signal<Screen>,
    target: Option<ElementRef>,
    visible: impl Fn() -> bool + Copy + 'static,
    kumo: impl IntoElement,
    press: impl Fn(PreferencePress) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let found = computed(move || {
        let about = screen.with(|screen| screen.about);
        Document::ALL.map(|document| about.offers(document))
    });
    let failed = computed(move || screen.with(|screen| screen.about.failed));
    let link_failed = signal(false);
    let web = move |label, url| super::web(label, url, link_failed);
    let open = press.clone();
    let update = press.clone();
    view()
        .items_center()
        .gap(|| px(length(Size::GapGroupHeader, 8.0)))
        .pt(px(24.0))
        .child(kumo)
        .child(heading(
            DISPLAY_NAME,
            Size::TextHeading,
            Size::LeadingHeading,
        ))
        .child(muted(strings.about_version(env!("CARGO_PKG_VERSION"))))
        .child(build())
        .child(when(
            move || screen.with(|screen| screen.update.is_some()),
            move || {
                let press = update.clone();
                updates(screen, link_failed, move |update| {
                    press(PreferencePress::General(update));
                })
            },
        ))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .gap(px(8.0))
                .child(web(Text::AboutHelp, HELP_URL))
                .child(web(Text::AboutSource, SOURCE_URL)),
        )
        .child(when(
            move || visible() && found.get().contains(&true),
            move || {
                let open = open.clone();
                licenses(found.get(), move |doc| open(PreferencePress::Open(doc)))
            },
        ))
        .child(problem(
            move || failed.get() || link_failed.get(),
            Text::AboutOpenFailed,
        ))
        .children(target.map(|target| {
            when(visible, move || {
                let press = press.clone();
                report(screen, target, move || {
                    press(PreferencePress::Privacy(PrivacyPress::OpenFolder));
                })
            })
        }))
}

/// Where a copy that updates itself stands: the line that says so, Check for updates, and the
/// switch. A press while a check is asking joins it, and the button keeps the focus.
fn updates(
    screen: Signal<Screen>,
    link_failed: Signal<bool>,
    press: impl Fn(GeneralPress) + Clone + 'static,
) -> impl IntoElement {
    let strings = catalog();
    let update = computed(move || screen.with(|screen| screen.update.clone()));
    let automatic = move || update.get().is_some_and(|update| update.automatic);
    let failed = move || {
        update
            .get()
            .is_some_and(|update| update.check == UpdateCheck::Failed)
    };
    let status = computed(move || {
        let now = UtcDateTime::from_unix_timestamp(now_ms().div_euclid(1_000)).ok()?;
        let update = update.get()?;
        Some(status_lines(&update, now, crate::platform::local_time))
    });
    let check_label = move || {
        SharedString::from(catalog().get(if failed() {
            Text::AboutUpdateRetry
        } else {
            Text::AboutUpdateCheck
        }))
    };
    let label = strings.get(Text::AboutUpdateSwitch);
    let help = caption(strings.with_app(Text::AboutUpdateSwitchHelp));
    // Restart to update takes Check for updates' place while a newer version is here and its
    // installer may still be started.
    let installs = move || update.get().is_some_and(|update| update.installs());
    let unplaced = move || {
        let download = update.get().map(|update| update.download);
        download == Some(UpdateDownload::NoPlace)
    };
    let (check, restart, flip) = (press.clone(), press.clone(), press);
    view()
        .w_full()
        .items_center()
        .gap(px(4.0))
        .child(
            view()
                .items_center()
                .text_center()
                .accessibility_live_region(|| LiveRegion::Polite)
                .child(super::line(move || status.get()?.0))
                .child(super::line(move || status.get()?.1)),
        )
        .child(when(installs, move || {
            let restart = restart.clone();
            let label = SharedString::from(catalog().get(Text::AboutUpdateRestart));
            action_button(move || label.clone(), Kind::Secondary, || false)
                .on_press(move || restart(GeneralPress::RestartToUpdate))
        }))
        .child(when(
            move || automatic() && !installs(),
            move || {
                let check = check.clone();
                action_button(check_label, Kind::Secondary, || false)
                    .on_press(move || check(GeneralPress::CheckForUpdates))
            },
        ))
        // The download page: with updates off, and under the line that says this copy can't
        // update itself where it is.
        .child(when(
            move || !automatic() || unplaced(),
            move || {
                let page = update.get_untracked().map(|update| update.page.clone());
                action(
                    catalog().get(Text::AboutUpdateGet),
                    Kind::Link,
                    || false,
                    move || super::launch(page.clone().unwrap_or_default(), link_failed),
                )
            },
        ))
        .child(row(label.clone(), help, move |notes| {
            switch(
                label,
                automatic,
                || false,
                move |on| {
                    flip(GeneralPress::AutoUpdate(on));
                },
            )
            .accessibility_described_by(move || Option::<ElementTarget>::from(notes))
        }))
}

/// What About says of updates, a line and the help under it, at `now` where `local` gives the
/// civil time. In this order: a newer version is here and ready; updates are off; a pressed check
/// got no answer; where a newer version's download stands; this copy is up to date and when it
/// last checked. Nothing before the first answer.
fn status_lines(
    update: &UpdateView,
    now: UtcDateTime,
    local: impl Fn(UtcDateTime) -> Option<PrimitiveDateTime>,
) -> (Option<String>, Option<String>) {
    let strings = catalog();
    let newer = |text, percent| {
        let version = update.newer.as_deref().unwrap_or_default();
        Some(strings.update_newer(text, version, percent, env!("CARGO_PKG_VERSION")))
    };
    match (update.newer.is_some(), update.download) {
        (true, UpdateDownload::Ready) => {
            let (line, help) = match (update.tried, update.automatic) {
                (UPDATE_INSTALL_TRIES.., _) => (
                    Text::AboutUpdateInstallFailed,
                    Text::AboutUpdateInstallWaits,
                ),
                (0, true) => (Text::AboutUpdateReady, Text::AboutUpdateReadyHelp),
                (0, false) => (Text::AboutUpdateReady, Text::AboutUpdateReadyOffHelp),
                (_, true) => (
                    Text::AboutUpdateInstallFailed,
                    Text::AboutUpdateInstallAgain,
                ),
                (_, false) => (
                    Text::AboutUpdateInstallFailed,
                    Text::AboutUpdateReadyOffHelp,
                ),
            };
            (newer(line, 100), Some(strings.with_app(help)))
        }
        _ if !update.automatic => (Some(strings.with_app(Text::AboutUpdateOff)), None),
        _ if update.check == UpdateCheck::Failed => (
            Some(strings.get(Text::AboutUpdateFailed)),
            Some(strings.get(Text::AboutUpdateFailedHelp)),
        ),
        (true, UpdateDownload::Fetching(percent)) => {
            (newer(Text::AboutUpdateDownloading, percent), None)
        }
        (true, UpdateDownload::Cut) => (newer(Text::AboutUpdateCut, 0), None),
        (true, UpdateDownload::Refused) => (newer(Text::AboutUpdateRefused, 0), None),
        (true, UpdateDownload::NoSpace) => (newer(Text::AboutUpdateNoSpace, 0), None),
        (true, UpdateDownload::NoPlace) => (newer(Text::AboutUpdateNoPlace, 0), None),
        (true, UpdateDownload::None) => (None, None),
        (false, _) => (up_to_date(update, now, local), None),
    }
}

/// "Up to date", with the day and time of the last check as the person's own clock has them.
fn up_to_date(
    update: &UpdateView,
    now: UtcDateTime,
    local: impl Fn(UtcDateTime) -> Option<PrimitiveDateTime>,
) -> Option<String> {
    let strings = catalog();
    let checked = UtcDateTime::from_unix_timestamp(i64::try_from(update.checked?).ok()?).ok()?;
    let (checked, today) = (local(checked)?, local(now)?.date());
    let time = || checked.format(format_description!("[hour]:[minute]")).ok();
    let (text, when) = if checked.date() == today {
        (Text::AboutUpdateToday, time()?)
    } else if checked.date().next_day() == Some(today) {
        (Text::AboutUpdateYesterday, time()?)
    } else {
        (
            Text::AboutUpdateOn,
            crate::words::date_label(&strings, checked.date()),
        )
    };
    Some(strings.update_checked(text, &when))
}

fn draft(details: &str) -> String {
    let mut url = format!("mailto:{SUPPORT_ADDRESS}");
    let subject = catalog().with_app(Text::ReportSubject);
    for (field, text) in [("?subject=", subject.as_str()), ("&body=", details)] {
        url.push_str(field);
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                url.push(char::from(byte));
            } else {
                write!(url, "%{byte:02X}").expect("writing to a string");
            }
        }
    }
    url
}

fn report(
    screen: Signal<Screen>,
    target: ElementRef,
    open_folder: impl Fn() + 'static,
) -> impl IntoElement {
    use nsh_core::element::ComponentBuilder as _;

    let strings = catalog();
    let failed = signal(false);
    let details = strings.report_details();
    let url = draft(&details);
    let folder_failed = computed(move || screen.with(|s| s.privacy.folder_failed));
    let help = strings.with_app(Text::ReportHelp);
    let attach = strings.get(Text::ReportAttach);
    let send = strings.get(Text::ReportProblem);
    let folder = strings.get(Text::PrivacyOpenFolder);
    view()
        .w_full()
        .items_center()
        .text_center()
        .gap(px(4.0))
        .child(
            action(
                send.clone(),
                Kind::Secondary,
                || false,
                move || super::launch(url.clone(), failed),
            )
            .element_ref(&target)
            .accessibility_label(send)
            .accessibility_description(help.clone()),
        )
        .child(muted(help))
        .child(problem(move || failed.get(), Text::ReportMailFailed))
        .child(body(SUPPORT_ADDRESS).max_w(relative(1.0)))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .justify_center()
                .gap(px(8.0))
                .child(copy_button(
                    Text::ReportCopyAddress,
                    Text::ReportCopyAddress,
                    SUPPORT_ADDRESS.to_owned(),
                ))
                .child(copy_button(
                    Text::ReportCopyDetails,
                    Text::ReportCopyDetails,
                    details,
                )),
        )
        .child(caption(attach.clone()))
        .child(
            action(folder.clone(), Kind::Link, || false, open_folder)
                .accessibility_label(folder)
                .accessibility_description(attach),
        )
        .child(problem(
            move || folder_failed.get(),
            Text::PrivacyFolderFailed,
        ))
}

/// [`BUILD_ID`] with places a line may break, so large text wraps it whole in a narrow panel.
fn wrappable_build_id() -> String {
    BUILD_ID.split_once('+').map_or_else(
        || BUILD_ID.to_owned(),
        |(version, commit)| {
            let (head, tail) = commit.split_at(commit.len() / 2);
            format!("{version}+\u{200B}{head}\u{200B}{tail}")
        },
    )
}

fn copy_button(label: Text, name: Text, value: String) -> impl IntoElement {
    let notes = Notes::new(COPIED_FOR);
    let copied = move || notes.note() == Some(Note::Copied);
    let word = move || {
        SharedString::from(catalog().get(match notes.note() {
            Some(Note::Copied) => Text::ChatCopied,
            Some(Note::CopyFailed) => Text::ChatCopyFailed,
            _ => label,
        }))
    };
    let copy_button =
        compact_link_with_confirmation(word, copied, catalog().get(Text::ChatCopied).into())
            .accessibility_label(move || {
                Some(if notes.note().is_some() {
                    word()
                } else {
                    catalog().get(name).into()
                })
            })
            .on_press(move || copy(value.clone(), notes));
    growing(copy_button, button::Size::Compact).flex_shrink(1.0)
}

/// Which build this is, both halves' own id, and a button that copies it.
fn build() -> impl IntoElement {
    // One line at the usual text size, stacked at larger text so each part wraps whole.
    view()
        .w_full()
        .items_center()
        .justify_center()
        .text_center()
        .style_when(
            || !large_text(),
            |style| style.flex_row().flex_wrap().gap(px(8.0)),
        )
        .child(muted(catalog().get(Text::SettingsVersion)))
        // A screen reader hears the id without its break points.
        .child(muted(wrappable_build_id()).label(BUILD_ID))
        .child(copy_button(
            Text::ChatCopy,
            Text::SettingsCopyBuild,
            BUILD_ID.to_owned(),
        ))
}

/// The licenses and notices the platform `found`, closed until asked for. Each Settings visit
/// mounts it again, so it never opens by itself.
fn licenses(
    found: [bool; Document::ALL.len()],
    open_document: impl Fn(Document) + Clone + 'static,
) -> impl IntoElement {
    let open = signal(false);
    let section = element_ref();
    let links = Document::ALL
        .into_iter()
        .zip(found)
        .filter(|(_, found)| *found)
        .map(|(document, _)| {
            let open_document = open_document.clone();
            action(
                catalog().get(document.label()),
                Kind::Link,
                || false,
                move || open_document(document),
            )
        });
    // The gap above keeps the line's focus ring in view when the page scrolls to it.
    view().element_ref(&section).w_full().pt(px(4.0)).child(
        collapsible()
            .items_center()
            .open(open)
            .content(
                view()
                    .items_center()
                    .text_center()
                    .pt(px(4.0))
                    .gap(|| px(if large_text() { 8.0 } else { 0.0 }))
                    .children(links),
            )
            .child(trigger(
                catalog().get(Text::AboutLicenses),
                open,
                move || {
                    open.update(|open| *open = !*open);
                    // At large text the list opens below what shows of the page.
                    if open.get_untracked() {
                        section.reveal(
                            RevealOptions::default()
                                .vertical(ScrollAlignment::Nearest)
                                .animated(!reduce_motion()),
                        );
                    }
                },
            )),
    )
}

#[cfg(test)]
mod tests {
    use std::path::{Component, Path};

    use kumochi_protocol::constants::DISPLAY_NAME;
    use kumochi_protocol::message::{UpdateCheck, UpdateDownload, UpdateView};
    use time::macros::{offset, utc_datetime};
    use time::{PrimitiveDateTime, UtcDateTime};

    use super::{Document, status_lines};

    const NOW: UtcDateTime = utc_datetime!(2026-12-28 22:30);
    const CHECKED: Option<UtcDateTime> = Some(utc_datetime!(2026-12-28 22:12));

    /// A clock two hours ahead of UTC.
    fn two_ahead(utc: UtcDateTime) -> Option<PrimitiveDateTime> {
        let local = utc.checked_to_offset(offset!(+2))?;
        Some(PrimitiveDateTime::new(local.date(), local.time()))
    }

    /// A view with the switch on.
    fn view(
        checked: Option<UtcDateTime>,
        newer: Option<&str>,
        check: UpdateCheck,
        download: UpdateDownload,
    ) -> UpdateView {
        UpdateView {
            automatic: true,
            checked: checked.map(|at| u64::try_from(at.unix_timestamp()).expect("after 1970")),
            newer: newer.map(str::to_owned),
            check,
            download,
            page: String::new(),
            tried: 0,
        }
    }

    /// `view` with the switch off.
    fn off(view: UpdateView) -> UpdateView {
        UpdateView {
            automatic: false,
            ..view
        }
    }

    /// Each view gives its line and the help under it.
    fn shows<const N: usize>(cases: [(UpdateView, &str, &str); N]) {
        for (view, line, help) in cases {
            let (shown, under) = status_lines(&view, NOW, two_ahead);
            assert_eq!(shown.unwrap_or_default(), line, "{view:?}");
            assert_eq!(under.unwrap_or_default(), help, "{view:?}");
        }
    }

    /// The line names the day and the time of the last check as the person's own clock has
    /// them, and says nothing of "up to date" before an answer or once a newer version is known.
    /// Reading the day in UTC would call a check after local midnight yesterday's.
    #[test]
    fn the_update_line_gives_the_last_check_in_local_time() {
        let (idle, none) = (UpdateCheck::Idle, UpdateDownload::None);
        let gone = format!("Updates are off. {DISPLAY_NAME} doesn't check or download.");
        let yesterday = Some(utc_datetime!(2026-12-28 07:12));
        let earlier = Some(utc_datetime!(2026-12-20 10:00));
        shows([
            (
                view(CHECKED, None, idle, none),
                "Up to date · checked today at 00:12",
                "",
            ),
            (
                view(CHECKED, None, UpdateCheck::Running, none),
                "Up to date · checked today at 00:12",
                "",
            ),
            (
                view(yesterday, None, idle, none),
                "Up to date · checked yesterday at 09:12",
                "",
            ),
            (
                view(earlier, None, idle, none),
                "Up to date · checked Dec 20, 2026",
                "",
            ),
            (view(None, None, idle, none), "", ""),
            (
                view(CHECKED, None, UpdateCheck::Failed, none),
                "Couldn't check for updates",
                "You're offline, or the update check got no answer.",
            ),
            (off(view(CHECKED, None, idle, none)), gone.as_str(), ""),
            (view(CHECKED, Some("1.1.0"), idle, none), "", ""),
        ]);
        let unknown = view(CHECKED, None, idle, none);
        assert_eq!(status_lines(&unknown, NOW, |_| None), (None, None));
    }

    /// A newer version gets the line for where its download stands. One that is ready says so
    /// even with updates off, and says then that it won't install by itself; with updates off
    /// nothing else is said of a download. One whose install was started and left this copy
    /// as it is says so, and whether it tries again.
    #[test]
    fn the_update_line_says_where_a_newer_version_stands() {
        let newer = |download| view(CHECKED, Some("1.1.0"), UpdateCheck::Idle, download);
        let gone = format!("Updates are off. {DISPLAY_NAME} doesn't check or download.");
        let ready = format!("{DISPLAY_NAME} 1.1.0 is ready");
        let current = env!("CARGO_PKG_VERSION");
        let tried = |tried, view| UpdateView { tried, ..view };
        let failed = format!(
            "{DISPLAY_NAME} couldn't install 1.1.0. You're still on {current}, and nothing of \
             yours was changed."
        );
        shows([
            (
                tried(1, newer(UpdateDownload::Ready)),
                failed.as_str(),
                &format!("It tries again the next time {DISPLAY_NAME} starts."),
            ),
            (
                tried(1, off(newer(UpdateDownload::Ready))),
                failed.as_str(),
                "Updates are off, so it installs only when you choose.",
            ),
            (
                tried(2, off(newer(UpdateDownload::Ready))),
                failed.as_str(),
                "It will wait for the next version.",
            ),
            (
                tried(2, newer(UpdateDownload::Fetching(42))),
                "Downloading 1.1.0 · 42%",
                "",
            ),
            (
                newer(UpdateDownload::Fetching(42)),
                "Downloading 1.1.0 · 42%",
                "",
            ),
            (off(newer(UpdateDownload::Cut)), gone.as_str(), ""),
            (
                newer(UpdateDownload::Ready),
                ready.as_str(),
                &format!("It installs the next time {DISPLAY_NAME} starts."),
            ),
            (
                off(newer(UpdateDownload::Ready)),
                ready.as_str(),
                "Updates are off, so it installs only when you choose.",
            ),
            (
                newer(UpdateDownload::Cut),
                &format!("The download didn't finish. {DISPLAY_NAME} will try again tomorrow."),
                "",
            ),
            (
                newer(UpdateDownload::Refused),
                &format!(
                    "The update didn't pass its check. 1.1.0 wasn't installed. You're still on \
                     {current}."
                ),
                "",
            ),
            (
                newer(UpdateDownload::NoSpace),
                &format!(
                    "There isn't enough room on this disk to update. Free up some space; \
                     {DISPLAY_NAME} tries again the next time it starts."
                ),
                "",
            ),
            (
                newer(UpdateDownload::NoPlace),
                &format!(
                    "{DISPLAY_NAME} can't update itself from this folder. Move it to your \
                     Applications folder and open it again, or get the latest version below."
                ),
                "",
            ),
        ]);
    }

    /// Each document is a bare file name, so joined to the package's documents directory it names
    /// a file in that directory and nowhere else.
    #[test]
    fn each_document_names_one_file_beside_the_executable() {
        for document in Document::ALL {
            let mut parts = Path::new(document.shipped()).components();
            assert!(
                matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none(),
                "{document:?}"
            );
        }
        assert_eq!(Document::Notices.shipped(), "third-party.txt");
        assert_eq!(Document::License.shipped(), "LICENSE.txt");
        assert_eq!(Document::Parakeet.shipped(), "parakeet-license.txt");
        assert_eq!(Document::Phonon.shipped(), "phonon-license.txt");
        assert_eq!(Document::Supertonic.shipped(), "supertonic-license.txt");
        assert_eq!(Document::Lfm3Audio.shipped(), "lfm3-audio-license.txt");
    }
}

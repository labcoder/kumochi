use std::fmt;

use kumochi_protocol::message::{
    AssistantName, ControlToBrain, NameError, SettingsOp, ThreadId, ThreadKind, ThreadOp,
    ThreadTitle,
};

use super::{Threads, row_label};
use crate::strings::Text;

pub enum Rename {
    Blocked,
    Close,
    Send(ControlToBrain),
}

impl fmt::Debug for Rename {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Blocked => "Rename::Blocked",
            Self::Close => "Rename::Close",
            Self::Send(_) => "Rename::Send",
        })
    }
}

impl Threads {
    pub fn prepare_rename(&self, thread: ThreadId, text: &str) -> Result<Rename, Text> {
        if self.open != Some(thread) {
            return Ok(Rename::Close);
        }
        if !self.can_rename(thread) {
            return Ok(Rename::Blocked);
        }
        let Some(row) = self.row(thread) else {
            return Ok(Rename::Close);
        };
        let message = match row.kind {
            ThreadKind::Main => AssistantName::new(text)
                .map(|name| ControlToBrain::Settings(SettingsOp::SetAssistantName(name))),
            ThreadKind::Thread => ThreadTitle::new(text)
                .map(|title| ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })),
        }
        .map_err(|error| match error {
            NameError::Empty => Text::RenameEmpty,
            NameError::TooLong if row.kind == ThreadKind::Main => Text::RenameNameTooLong,
            NameError::TooLong => Text::RenameTooLong,
            NameError::NotOneLine => Text::RenameOneLine,
        })?;
        let pending = row.kind == ThreadKind::Thread
            && (self.rename_overflow || self.unconfirmed.contains_key(&thread));
        let unchanged = !pending && text.trim() == row_label(row, self.settings.as_ref());
        Ok(if unchanged {
            Rename::Close
        } else {
            Rename::Send(message)
        })
    }
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::{
        constants::DEFAULT_ASSISTANT_NAME,
        message::{DataToBrain, DataToShell, ThreadRow},
    };

    use super::*;

    const MAIN: ThreadId = ThreadId(4);
    const TASK: ThreadId = ThreadId(5);

    fn editing(thread: ThreadId) -> Threads {
        let mut state = Threads::default();
        state.connected();
        state.rows = [
            (MAIN, ThreadKind::Main, ""),
            (TASK, ThreadKind::Thread, "Birthday"),
        ]
        .map(|(id, kind, title)| ThreadRow {
            id,
            title: title.into(),
            updated_ms: 0,
            kind,
            choice: None,
            task: None,
            last_line: String::new(),
        })
        .to_vec();
        state.show_for(Some(thread));
        state
    }

    fn rename_message(thread: ThreadId, text: &str) -> Result<Option<ControlToBrain>, Text> {
        editing(thread).prepare_rename(thread, text).map(|rename| {
            if let Rename::Send(message) = rename {
                Some(message)
            } else {
                None
            }
        })
    }

    #[test]
    fn unchanged_names_and_titles_send_no_rename() {
        assert!(matches!(
            editing(MAIN).prepare_rename(MAIN, &format!(" {DEFAULT_ASSISTANT_NAME} ")),
            Ok(Rename::Close)
        ));
        assert!(matches!(
            editing(TASK).prepare_rename(TASK, " Birthday "),
            Ok(Rename::Close)
        ));
        assert!(matches!(
            editing(MAIN).prepare_rename(MAIN, "   "),
            Err(Text::RenameEmpty)
        ));
    }

    #[test]
    fn a_task_can_be_renamed_back_before_the_list_confirms_the_first_title() {
        let mut state = editing(TASK);
        let Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title }))) =
            state.prepare_rename(TASK, "Celebration")
        else {
            panic!("the first rename must be sent");
        };
        assert_eq!(thread, TASK);
        assert_eq!(title.as_str(), "Celebration");
        state.renamed(thread, title.as_str());

        assert_eq!(state.row(TASK).expect("cached task").title, "Birthday");
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                if thread == TASK && title.as_str() == "Birthday"
        ));
    }

    #[derive(Clone, Copy)]
    enum PageOrder {
        PriorReadReplyThenNotice,
        PriorReadNoticeThenReply,
        RereadNoticeThenReply,
        RereadReplyThenNotice,
    }

    #[test]
    fn an_older_matching_page_cannot_confirm_a_rename_before_the_notice() {
        rename_back_with_matching_page(PageOrder::PriorReadReplyThenNotice);
    }

    #[test]
    fn an_older_matching_page_cannot_confirm_a_rename_after_the_notice() {
        rename_back_with_matching_page(PageOrder::PriorReadNoticeThenReply);
    }

    #[test]
    fn a_matching_page_marked_stale_after_a_rename_cannot_confirm_it() {
        rename_back_with_matching_page(PageOrder::RereadNoticeThenReply);
    }

    #[test]
    fn a_matching_reread_before_the_notice_cannot_confirm_a_rename_back() {
        rename_back_with_matching_page(PageOrder::RereadReplyThenNotice);
    }

    fn assert_retry(state: &Threads, expected: &str) {
        assert!(matches!(
            state.prepare_rename(TASK, &format!(" {expected} ")),
            Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                if thread == TASK && title.as_str() == expected
        ));
    }

    fn rename_back_with_matching_page(order: PageOrder) {
        let mut state = editing(TASK);
        let read = match order {
            PageOrder::PriorReadReplyThenNotice | PageOrder::PriorReadNoticeThenReply => {
                Some(state.list_request().expect("page before the renames"))
            }
            PageOrder::RereadNoticeThenReply | PageOrder::RereadReplyThenNotice => None,
        };
        let notice_first = matches!(
            order,
            PageOrder::PriorReadNoticeThenReply | PageOrder::RereadNoticeThenReply
        );
        state.renamed(TASK, "Celebration");
        state.renamed(TASK, "Birthday");
        let DataToBrain::PageRequest { request, .. } =
            read.unwrap_or_else(|| state.list_request().expect("page after the renames"))
        else {
            panic!("list request");
        };
        if notice_first {
            state.changed();
        }
        let mut row = state.row(TASK).expect("task").clone();
        if !matches!(order, PageOrder::RereadReplyThenNotice) {
            row.updated_ms = 7;
        }
        state.apply(DataToShell::ThreadList {
            request,
            threads: vec![row.clone()],
            next: None,
        });
        assert_eq!(state.row(TASK), Some(&row), "the page still projects");
        if !notice_first {
            assert_retry(&state, "Birthday");
            state.changed();
        }
        assert_retry(&state, "Birthday");

        if matches!(order, PageOrder::RereadReplyThenNotice) {
            let Some(DataToBrain::PageRequest { request, .. }) = state.list_request() else {
                panic!("reread after an unrelated notice");
            };
            state.apply(DataToShell::ThreadList {
                request,
                threads: vec![row.clone()],
                next: None,
            });
            assert_retry(&state, "Birthday");
        }
        state.renamed(TASK, "Birthday");
        let Some(DataToBrain::PageRequest { request: newer, .. }) = state.list_request() else {
            panic!("reread after the retry");
        };
        assert_ne!(request, newer);
        state.apply(DataToShell::ThreadList {
            request: newer,
            threads: vec![row],
            next: None,
        });
        assert_retry(&state, "Birthday");
    }

    #[test]
    fn only_a_fresh_matching_page_restores_dedup_for_a_single_target() {
        let mut state = editing(TASK);
        let mut row = state.row(TASK).expect("task").clone();
        row.title = "Celebration".into();
        let matching_page = |state: &mut Threads| {
            let Some(DataToBrain::PageRequest { request, .. }) = state.list_request() else {
                panic!("read the task page");
            };
            DataToShell::ThreadList {
                request,
                threads: vec![row.clone()],
                next: None,
            }
        };
        let prior = matching_page(&mut state);
        state.renamed(TASK, "Celebration");
        state.apply(prior);
        assert_eq!(state.row(TASK), Some(&row));
        assert_retry(&state, "Celebration");
        let invalidated_by_notice = matching_page(&mut state);
        state.changed();
        state.apply(invalidated_by_notice);
        assert_retry(&state, "Celebration");
        let fresh = matching_page(&mut state);
        state.apply(fresh);
        assert!(matches!(
            state.prepare_rename(TASK, " Celebration "),
            Ok(Rename::Close)
        ));
    }

    #[test]
    fn searching_and_reopening_a_task_does_not_make_its_old_title_unchanged() {
        let mut state = editing(TASK);
        let Some(DataToBrain::PageRequest { request, .. }) = state.list_request() else {
            panic!("initial task list requested");
        };
        state.apply(DataToShell::ThreadList {
            request,
            threads: state.rows.clone(),
            next: None,
        });
        state.renamed(TASK, "Celebration");
        state.select(None);
        state.search("Birthday");
        let Some(DataToBrain::PageRequest { request, .. }) = state.list_request() else {
            panic!("search results requested");
        };
        let row = state.row(TASK).expect("cached task").clone();
        assert_eq!(row.title, "Birthday");
        state.apply(DataToShell::ThreadList {
            request,
            threads: vec![row.clone()],
            next: None,
        });
        assert_eq!(state.rows, [row]);
        state.select(Some(TASK));
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                if thread == TASK && title.as_str() == "Birthday"
        ));
    }

    #[test]
    fn leaving_and_returning_to_tasks_keeps_an_old_title_retryable() {
        let mut state = editing(TASK);
        state.renamed(TASK, "Celebration");
        state.pause();
        state.show();
        assert_eq!(state.row(TASK).expect("cached task").title, "Birthday");
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                if thread == TASK && title.as_str() == "Birthday"
        ));
    }

    #[test]
    fn a_retired_rename_allows_a_retry_without_reusing_its_cursor_or_affecting_other_tasks() {
        let mut state = editing(TASK);
        let other = ThreadId(6);
        let mut row = state.row(TASK).expect("task").clone();
        row.id = other;
        state.rows.push(row);
        state.renamed(TASK, "Celebration");
        state.pause();
        state.show();
        state.select(Some(other));
        assert!(matches!(
            state.prepare_rename(other, "Birthday"),
            Ok(Rename::Close)
        ));
        state.select(Some(TASK));
        state.changed();
        let Some(DataToBrain::PageRequest { request, .. }) = state.list_request() else {
            panic!("first list requested on return");
        };
        state.apply(DataToShell::ThreadList {
            request,
            threads: state.rows.clone(),
            next: None,
        });
        assert_eq!(state.list_request(), None, "no old page reread");
        for _ in 0..2 {
            assert!(
                matches!(
                    state.prepare_rename(TASK, "Birthday"),
                    Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                        if thread == TASK && title.as_str() == "Birthday"
                ),
                "preparation without queue admission must not consume a retry"
            );
        }
        state.renamed(TASK, "Birthday");
        let Some(DataToBrain::PageRequest { request, .. }) = state.list_request() else {
            panic!("reread after accepted retry");
        };
        state.apply(DataToShell::ThreadList {
            request,
            threads: state.rows.clone(),
            next: None,
        });
        assert_retry(&state, "Birthday");
    }

    #[test]
    fn retired_renames_past_a_page_stay_retryable_and_leave_untouched_tasks_alone() {
        use kumochi_protocol::message::MAX_PAGE_ROWS;

        let mut state = editing(TASK);
        let oldest = ThreadId(100);
        let untouched = ThreadId(900);
        let mut row = state.row(TASK).expect("task").clone();
        row.id = oldest;
        row.title = "First".into();
        state.rows.push(row.clone());
        row.id = untouched;
        row.title = "Never renamed".into();
        state.rows.push(row);
        for id in 0..MAX_PAGE_ROWS {
            state.renamed(
                ThreadId(oldest.0 + u64::try_from(id).expect("page index")),
                "Celebration",
            );
            state.pause();
            state.show();
        }
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Close)
        ));
        state.renamed(TASK, "Celebration");
        state.pause();
        state.show();
        state.select(Some(oldest));
        assert!(matches!(
            state.prepare_rename(oldest, " First "),
            Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                if thread == oldest && title.as_str() == "First"
        ));
        state.select(Some(TASK));
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                if thread == TASK && title.as_str() == "Birthday"
        ));
        state.select(Some(untouched));
        assert!(matches!(
            state.prepare_rename(untouched, "Never renamed"),
            Ok(Rename::Close)
        ));
        state.select(Some(TASK));
        state.disconnected();
        state.connected();
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Close)
        ));
    }

    #[test]
    fn deleting_a_task_drops_its_retired_rename() {
        let mut state = editing(TASK);
        state.renamed(TASK, "Celebration");
        state.pause();
        state.show();
        state.deleted(TASK);
        assert!(!state.unconfirmed.contains_key(&TASK));
        assert_eq!(state.row(TASK), None);
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Close)
        ));
    }

    #[test]
    fn an_unconfirmed_title_can_be_retried_until_browse_shows_it() {
        let mut state = editing(TASK);
        state.renamed(TASK, "Celebration");
        for title in ["Birthday", "Celebration"] {
            let Some(DataToBrain::PageRequest { request, .. }) = state.list_request() else {
                panic!("read the renamed task's page");
            };
            let mut row = state.row(TASK).expect("task").clone();
            row.title = title.into();
            state.apply(DataToShell::ThreadList {
                request,
                threads: vec![row],
                next: None,
            });
            assert_eq!(state.row(TASK).expect("listed task").title, title);
            if title == "Birthday" {
                assert!(matches!(
                    state.prepare_rename(TASK, " Celebration "),
                    Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                        if thread == TASK && title.as_str() == "Celebration"
                ));
                state.renamed(TASK, "Celebration");
            } else {
                assert!(matches!(
                    state.prepare_rename(TASK, " Celebration "),
                    Ok(Rename::Close)
                ));
            }
        }
    }

    #[test]
    fn only_a_queued_rename_can_change_the_no_op_decision_and_disconnect_resets_it() {
        let mut state = editing(TASK);
        assert!(matches!(
            state.prepare_rename(TASK, "Celebration"),
            Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                if thread == TASK && title.as_str() == "Celebration"
        ));
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Close)
        ));

        state.renamed(TASK, "Celebration");
        assert!(matches!(
            state.prepare_rename(TASK, " "),
            Err(Text::RenameEmpty)
        ));
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Send(ControlToBrain::ThreadOp(ThreadOp::Rename { thread, title })))
                if thread == TASK && title.as_str() == "Birthday"
        ));
        state.disconnected();
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Blocked)
        ));
        state.connected();
        assert_eq!(state.row(TASK).expect("cached task").title, "Birthday");
        assert!(matches!(
            state.prepare_rename(TASK, "Birthday"),
            Ok(Rename::Close)
        ));
    }

    #[test]
    fn rename_uses_the_kind_and_validates_before_sending() {
        assert_eq!(
            rename_message(MAIN, " Cloud "),
            Ok(Some(ControlToBrain::Settings(
                SettingsOp::SetAssistantName(AssistantName::new("Cloud").expect("valid name"))
            )))
        );
        assert_eq!(
            rename_message(TASK, " Celebration "),
            Ok(Some(ControlToBrain::ThreadOp(ThreadOp::Rename {
                thread: TASK,
                title: ThreadTitle::new("Celebration").expect("valid title")
            })))
        );
        assert_eq!(rename_message(MAIN, ""), Err(Text::RenameEmpty));
        assert_eq!(
            rename_message(MAIN, &"a".repeat(25)),
            Err(Text::RenameNameTooLong)
        );
        assert_eq!(
            rename_message(TASK, &"a".repeat(81)),
            Err(Text::RenameTooLong)
        );
        assert_eq!(rename_message(TASK, "two\nlines"), Err(Text::RenameOneLine));
    }

    #[test]
    fn assistant_names_and_task_titles_have_different_character_limits() {
        let name = "🌥".repeat(24);
        assert_eq!(
            rename_message(MAIN, &name),
            Ok(Some(ControlToBrain::Settings(
                SettingsOp::SetAssistantName(AssistantName::new(&name).expect("24 characters"))
            )))
        );
        for title in ["🌥".repeat(80), "a".repeat(25)] {
            assert_eq!(
                rename_message(TASK, &title),
                Ok(Some(ControlToBrain::ThreadOp(ThreadOp::Rename {
                    thread: TASK,
                    title: ThreadTitle::new(&title).expect("valid task title")
                })))
            );
        }
        assert_eq!(rename_message(MAIN, "Cloud\u{7}"), Err(Text::RenameOneLine));
    }

    #[test]
    fn a_stale_editor_cannot_rename_a_thread_that_is_still_in_the_list() {
        let mut state = editing(TASK);
        state.select(Some(MAIN));
        assert!(matches!(
            state.prepare_rename(TASK, "Valid new title"),
            Ok(Rename::Close)
        ));
    }

    #[test]
    fn a_blocked_editor_stays_open_but_a_missing_row_closes_it() {
        let mut state = editing(TASK);
        state.disconnected();
        assert!(matches!(
            state.prepare_rename(TASK, "Valid new title"),
            Ok(Rename::Blocked)
        ));
        state.connected();
        state.deleting.push(TASK);
        assert!(matches!(
            state.prepare_rename(TASK, "Valid new title"),
            Ok(Rename::Blocked)
        ));
        state.deleting.clear();
        state.rows.retain(|row| row.id != TASK);
        assert!(matches!(
            state.prepare_rename(TASK, "Valid new title"),
            Ok(Rename::Close)
        ));
    }

    #[test]
    fn a_prepared_rename_does_not_debug_print_the_title() {
        let title = "private rename sentinel";
        let result = format!("{:?}", editing(TASK).prepare_rename(TASK, title));
        assert_eq!(result, "Ok(Rename::Send)");
        assert!(!result.contains(title));
        assert!(!result.contains(&format!("{:?}", title.as_bytes())));
    }
}

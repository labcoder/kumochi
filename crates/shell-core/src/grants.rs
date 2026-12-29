//! The system permissions a feature needs, as one machine: what each row last read, and at most
//! one attempt to get a permission across all rows. Plain state with no I/O and no text, like
//! [`crate::onboarding`]. The pump owns the one instance and carries out its [`Effect`]s; the
//! platform reads and asks. How it fits together: `docs/development/permissions.md`.

/// Something the system must allow before a feature works.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Grant {
    Microphone,
    Keys,
    Screen,
    /// Reading and using other apps. Nothing uses it yet: its row only asks and shows.
    Control,
}

/// What the system says for this process now, read without prompting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// No read accepted yet.
    Unknown,
    /// Not authorized here now: refused, switched off, never asked or not listed.
    Off,
    /// Authorized here now for the apps the person chose, not for all of them.
    Limited,
    /// Authorized here now.
    On,
}

impl Access {
    /// The system authorizes something here now, in full or in part.
    pub fn granted(self) -> bool {
        matches!(self, Self::Limited | Self::On)
    }
}

/// What the machine saw of a row this launch that its read doesn't say: the system itself only
/// says off or on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Witness {
    /// Nothing asked and nothing lost.
    None,
    /// An ask went out, and the row hasn't read granted since.
    Asked,
    /// The row read granted, and then off.
    Lost,
    /// The system refused a use of the grant, and no read said off: a read that says on is
    /// wrong, or is still to come. No read that says on counts until a use goes through, and a
    /// read that says off takes its place.
    Refused,
}

/// What this system calls the pane that holds [`Grant::Control`]; it picks the row's path in words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControlPane {
    #[default]
    Accessibility,
    DeviceControl,
    Override,
}

/// What a press could still do, as the backend last saw it. It picks the button; it proves nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// The system can still show its own question.
    Prompt,
    /// Only System Settings is left.
    Settings,
}

/// One accepted read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub access: Access,
    pub offer: Offer,
}

/// Which of the row's buttons was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The row's main button: Allow, or Open Settings.
    Main,
    /// Ask macOS instead.
    Request,
    /// Open, or Show, System Settings.
    Settings,
}

/// What the helper says beside the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guide {
    None,
    /// Turn on the switch that is already there.
    Switch,
    /// Turn on the entry in the list, or add it.
    List,
    /// Turn on the entry in the list, or drag the app into it.
    Tile,
    /// Add the app with the pane's button, then choose what it may use.
    Choose,
}

/// What an ask led to, as the backend reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The system's dialog is up; its answer comes back as [`Grants::answered`].
    Prompt,
    /// The system was asked and tells nothing more: the attempt is over.
    Handed,
    /// System Settings opened at the pane, and the backend follows its window.
    Settings(Guide),
}

/// Why nothing was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The link didn't open.
    Unopened,
    /// The process can't ask: it has no usage text, and asking could end it.
    Unprepared,
    /// The system won't ask again this launch.
    Spent,
    /// The pressing window wasn't active.
    Inactive,
}

/// Why an attempt ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// A read or the dialog said on.
    Allowed,
    /// The dialog said no.
    Answered,
    /// The system was asked and tells nothing more.
    Handed,
    Refused(Refused),
    /// Not now, in the row or on the helper.
    NotNow,
    /// The page that started it was dismissed.
    Dismissed,
    /// The page or the session stopped being valid before the ask went out.
    Invalid,
    /// System Settings' window is gone.
    Gone,
    Quit,
}

/// The pressing page and session, as the pump finds them when the attempt's check read lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Still shown and active, the same session, not quitting, the row's revision unchanged.
    Current,
    /// Anything else: the attempt ends `Invalid` before it asks.
    Stale,
}

/// A read's identity: only the row's one read in flight is accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadId(u64);

/// An attempt's identity: an answer for any other attempt is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttemptId(u64);

/// What the pump carries out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Read the grant without prompting, off the UI thread; answers [`Grants::read`].
    Read(Grant, ReadId),
    /// Carry out the press; answers [`Grants::asked`], and [`Grants::answered`] where a dialog
    /// answers.
    Ask(AttemptId, Grant, How),
    /// Start following the System Settings window the ask opened.
    Follow(AttemptId),
    /// Send the attempt's fixed link again.
    Show(AttemptId),
    /// The attempt ended: let go of everything it holds, without waiting.
    Release(AttemptId, End),
    /// The helper beside System Settings, or none.
    Helper(Option<(AttemptId, Grant, Guide)>),
    /// Tell a screen reader the grant is allowed now.
    Say(Grant),
}

/// Where the row's open attempt stands, for what the row draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// A fresh read decides whether anything needs asking.
    Checking,
    /// The ask went out and the backend hasn't said where it led.
    Launching,
    /// The system's own question is up.
    Question,
    /// System Settings was opened at the pane.
    Settings(Guide),
}

/// What a view draws for one row, with the revision its buttons send back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowState {
    /// The last accepted read.
    pub seen: Seen,
    /// The last read gave no answer; `seen` keeps the one before.
    pub failed: bool,
    /// What the machine saw while the row was off.
    pub witness: Witness,
    /// The row's last ask found no handler for its link to System Settings: the path in words
    /// is all that's sure, until an ask leads somewhere or the row reads granted.
    pub unopened: bool,
    /// The system can still ask this launch: the read offers its prompt and none went out yet.
    pub prompt: bool,
    /// This row's open attempt, with the ticket its Not now ends.
    pub open: Option<(AttemptId, Open)>,
    /// Rises whenever anything above changes.
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Checking(ReadId),
    Out(Option<Route>),
}

#[derive(Clone, Copy, Debug)]
struct Attempt {
    id: AttemptId,
    grant: Grant,
    /// The ask awaiting its report: as pressed until dispatch, as sent until its report, then
    /// Settings until Ask macOS instead sends another.
    how: How,
    /// Pressed on a row that read limited, to change the choice: only a full grant ends it allowed.
    limited: bool,
    phase: Phase,
}

impl Attempt {
    /// An ask is out and hasn't reported: the first one sent, or a handoff's Ask macOS instead.
    /// Any other report is stray and touches nothing, the prompt budget included.
    fn awaits_report(&self) -> bool {
        match self.phase {
            Phase::Checking(_) => false,
            Phase::Out(None) => true,
            Phase::Out(Some(_)) => self.how != How::Settings,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Row {
    grant: Grant,
    seen: Seen,
    reading: Option<ReadId>,
    again: ReadAgain,
    failed: bool,
    witness: Witness,
    unopened: bool,
    spent: bool,
    revision: u64,
}

impl Row {
    /// Takes `seen` as the row's truth. Off after granted is a loss; granted forgets what was seen,
    /// but for a refusal, which says that very read is wrong. Off explains a refusal, so a row
    /// refused before its first read is plain off.
    fn accept(&mut self, seen: Seen) {
        let refused = self.witness == Witness::Refused;
        self.witness = match (self.seen.access.granted(), seen.access.granted()) {
            (_, true) if refused => Witness::Refused,
            (_, true) => Witness::None,
            (true, false) => Witness::Lost,
            (false, false) if refused => Witness::None,
            (false, false) => self.witness,
        };
        self.unopened &= !seen.access.granted();
        self.seen = seen;
        self.failed = false;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ReadAgain {
    #[default]
    No,
    Refresh,
    AfterDrop,
}

/// The rows this build can use, and at most one attempt across all of them.
#[derive(Debug)]
pub struct Grants {
    rows: Vec<Row>,
    attempt: Option<Attempt>,
    next: u64,
}

impl Grants {
    /// The rows for `usable`, each unread; a grant named twice is one row.
    pub fn new(usable: &[Grant]) -> Self {
        let mut rows: Vec<Row> = Vec::with_capacity(usable.len());
        for &grant in usable {
            if rows.iter().all(|row| row.grant != grant) {
                rows.push(Row {
                    grant,
                    seen: Seen {
                        access: Access::Unknown,
                        offer: Offer::Settings,
                    },
                    reading: None,
                    again: ReadAgain::No,
                    failed: false,
                    witness: Witness::None,
                    unopened: false,
                    spent: false,
                    revision: 0,
                });
            }
        }
        Self {
            rows,
            attempt: None,
            next: 0,
        }
    }

    /// A page that draws `drawn` showed, the app became active under it, or System Settings
    /// stepped back: each of those rows is read once more, and no other, so a page never starts
    /// the read of a row it doesn't draw. A backend with one worker still holds every later read
    /// behind one that hangs. Never asks.
    pub fn refresh(&mut self, drawn: &[Grant]) -> Vec<Effect> {
        self.changing(|grants, effects| {
            for index in 0..grants.rows.len() {
                if drawn.contains(&grants.rows[index].grant) {
                    grants.want_read(index, effects);
                }
            }
        })
    }

    /// A read's answer, `None` when it failed. Dropped unless it's the row's one read in flight.
    /// `page`: what the pump found as it checked the open attempt's page and session just now.
    pub fn read(
        &mut self,
        grant: Grant,
        id: ReadId,
        seen: Option<Seen>,
        page: Page,
    ) -> Vec<Effect> {
        self.changing(|grants, effects| {
            let Some(index) = grants.index(grant) else {
                return;
            };
            let row = &mut grants.rows[index];
            if row.reading != Some(id) {
                return;
            }
            row.reading = None;
            if row.again == ReadAgain::AfterDrop {
                row.again = ReadAgain::No;
                grants.want_read(index, effects);
                return;
            }
            match seen {
                Some(seen) => row.accept(seen),
                None => row.failed = true,
            }
            if let Some(attempt) = grants.attempt.filter(|a| a.grant == grant) {
                let on = row.witness != Witness::Refused
                    && seen.is_some_and(|seen| {
                        seen.access == Access::On || (seen.access.granted() && !attempt.limited)
                    });
                match attempt.phase {
                    Phase::Checking(checked) if checked == id => {
                        if page == Page::Stale {
                            grants.finish(End::Invalid, effects);
                        } else if on {
                            grants.finish(End::Allowed, effects);
                        } else {
                            grants.dispatch(attempt, effects);
                        }
                    }
                    Phase::Out(_) if on => grants.finish(End::Allowed, effects),
                    Phase::Checking(_) | Phase::Out(_) => {}
                }
            }
            if std::mem::take(&mut grants.rows[index].again) != ReadAgain::No {
                grants.want_read(index, effects);
            }
        })
    }

    /// A press on `grant`'s row, as drawn at `revision`. The pump checks the page and the session
    /// first. The newest press wins: an attempt open on another row ends as its Not now ends it,
    /// and this press starts its own. On the open attempt's own row only Show System Settings and
    /// Ask macOS instead are taken, and only once System Settings was opened.
    pub fn press(&mut self, grant: Grant, revision: u64, how: How) -> Vec<Effect> {
        self.changing(|grants, effects| {
            let Some(index) = grants.index(grant) else {
                return;
            };
            let row = grants.rows[index];
            if row.revision != revision || (how == How::Request && !prompts(&row)) {
                return;
            }
            if grants.attempt.is_some_and(|a| a.grant != grant) {
                grants.finish(End::NotNow, effects);
            }
            let Some(attempt) = grants.attempt else {
                let id = AttemptId(grants.take_id());
                let read = ReadId(grants.take_id());
                let row = &mut grants.rows[index];
                row.reading = Some(read);
                row.again = ReadAgain::No;
                grants.attempt = Some(Attempt {
                    id,
                    grant,
                    how,
                    limited: row.seen.access == Access::Limited,
                    phase: Phase::Checking(read),
                });
                effects.push(Effect::Read(grant, read));
                return;
            };
            if !matches!(attempt.phase, Phase::Out(Some(Route::Settings(_)))) {
                return;
            }
            match how {
                How::Settings => effects.push(Effect::Show(attempt.id)),
                How::Request => {
                    grants.rows[index].spent = true;
                    grants.attempt = Some(Attempt {
                        how: How::Request,
                        ..attempt
                    });
                    effects.push(Effect::Ask(attempt.id, grant, How::Request));
                }
                How::Main => {}
            }
        })
    }

    /// The backend reports where the ask led.
    pub fn asked(&mut self, id: AttemptId, route: Result<Route, Refused>) -> Vec<Effect> {
        self.changing(|grants, effects| {
            let Some(attempt) = grants.live(id).filter(Attempt::awaits_report) else {
                return;
            };
            let Some(index) = grants.index(attempt.grant) else {
                return;
            };
            if route.is_ok() && grants.rows[index].witness != Witness::Refused {
                grants.rows[index].witness = Witness::Asked;
            }
            grants.rows[index].unopened = route == Err(Refused::Unopened);
            if matches!(
                route,
                Ok(Route::Prompt | Route::Handed) | Err(Refused::Spent)
            ) {
                grants.rows[index].spent = true;
            }
            if attempt.how != How::Settings
                && matches!(
                    route,
                    Ok(Route::Settings(_))
                        | Err(Refused::Unopened | Refused::Unprepared | Refused::Inactive)
                )
            {
                grants.rows[index].spent = false;
            }
            grants.attempt = Some(Attempt {
                how: How::Settings,
                ..attempt
            });
            if attempt.phase != Phase::Out(None) {
                return;
            }
            match route {
                Ok(Route::Prompt) => grants.set_phase(Phase::Out(Some(Route::Prompt))),
                Ok(Route::Handed) => grants.finish(End::Handed, effects),
                Ok(Route::Settings(guide)) => {
                    let guide = match (attempt.grant, guide) {
                        (Grant::Microphone, Guide::List | Guide::Tile) => Guide::Switch,
                        (_, guide) => guide,
                    };
                    grants.set_phase(Phase::Out(Some(Route::Settings(guide))));
                    effects.push(Effect::Follow(id));
                    effects.push(Effect::Helper(Some((id, attempt.grant, guide))));
                }
                Err(refused) => grants.finish(End::Refused(refused), effects),
            }
        })
    }

    /// The system's dialog answered, before or after [`Grants::asked`]. The answer is newer than
    /// any read in flight, which is retired. A no ends the attempt unless System Settings is open.
    pub fn answered(&mut self, id: AttemptId, access: Access) -> Vec<Effect> {
        self.changing(|grants, effects| {
            let Some(attempt) = grants.live(id) else {
                return;
            };
            let Phase::Out(route) = attempt.phase else {
                return;
            };
            let Some(index) = grants.index(attempt.grant) else {
                return;
            };
            let row = &mut grants.rows[index];
            row.accept(Seen {
                access,
                offer: Offer::Settings,
            });
            if !access.granted() {
                row.witness = Witness::Asked;
            }
            row.spent = true;
            row.reading = None;
            row.again = ReadAgain::No;
            if access.granted() {
                grants.finish(End::Allowed, effects);
            } else if !matches!(route, Some(Route::Settings(_))) {
                grants.finish(End::Answered, effects);
            }
        })
    }

    /// The tile's drag ended, wherever it landed: only a later read may update the row.
    pub fn dropped(&mut self, id: AttemptId) -> Vec<Effect> {
        self.changing(|grants, effects| {
            if let Some(index) = grants
                .live(id)
                .filter(|a| matches!(a.phase, Phase::Out(Some(Route::Settings(_)))))
                .and_then(|a| grants.index(a.grant))
            {
                if grants.rows[index].reading.is_some() {
                    grants.rows[index].again = ReadAgain::AfterDrop;
                } else {
                    grants.want_read(index, effects);
                }
            }
        })
    }

    /// The helper shows for handoff `id` and its row is due a read: read unless one is in flight,
    /// and nothing waits behind it, so no periodic read outlives the helper showing.
    pub fn due(&mut self, id: AttemptId) -> Vec<Effect> {
        self.changing(|grants, effects| {
            if let Some(index) = grants
                .live(id)
                .filter(|a| matches!(a.phase, Phase::Out(Some(Route::Settings(_)))))
                .and_then(|a| grants.index(a.grant))
                .filter(|&index| grants.rows[index].reading.is_none())
            {
                grants.want_read(index, effects);
            }
        })
    }

    /// Read `id` didn't run: what admitted it had gone when it would have started. The row keeps
    /// what it showed, and a read wanted meanwhile goes out now.
    pub fn unread(&mut self, grant: Grant, id: ReadId) -> Vec<Effect> {
        self.changing(|grants, effects| {
            let Some(index) = grants.index(grant) else {
                return;
            };
            if grants.rows[index].reading != Some(id) {
                return;
            }
            grants.rows[index].reading = None;
            if std::mem::take(&mut grants.rows[index].again) != ReadAgain::No {
                grants.want_read(index, effects);
            }
        })
    }

    /// The system refused a use of `grant`. A row that reads off already says why, and keeps
    /// what it saw; any other row keeps the refusal until [`Grants::used`] or a read that says
    /// off.
    pub fn refused(&mut self, grant: Grant) -> Vec<Effect> {
        self.changing(|grants, _| {
            if let Some(index) = grants.index(grant)
                && grants.rows[index].seen.access != Access::Off
            {
                grants.rows[index].witness = Witness::Refused;
            }
        })
    }

    /// A use of `grant` went through, which no read that says on can stand in for.
    pub fn used(&mut self, grant: Grant) -> Vec<Effect> {
        self.changing(|grants, _| {
            if let Some(index) = grants.index(grant)
                && grants.rows[index].witness == Witness::Refused
            {
                grants.rows[index].witness = Witness::None;
            }
        })
    }

    /// Ends attempt `id` for `why`: Not now, a dismissed page, a dead page or session, a Settings
    /// window that's gone, quit. A gone window is read once more, never taken as success.
    pub fn end(&mut self, id: AttemptId, why: End) -> Vec<Effect> {
        self.changing(|grants, effects| {
            let Some(attempt) = grants.live(id) else {
                return;
            };
            grants.finish(why, effects);
            if why == End::Gone
                && let Some(index) = grants.index(attempt.grant)
            {
                grants.want_read(index, effects);
            }
        })
    }

    /// The open attempt, whichever row it's for.
    pub fn open(&self) -> Option<AttemptId> {
        self.attempt.map(|attempt| attempt.id)
    }

    /// What a view draws for `grant`'s row; none for a grant this build has no row for.
    pub fn row(&self, grant: Grant) -> Option<RowState> {
        self.index(grant).map(|index| self.state(index))
    }

    fn state(&self, index: usize) -> RowState {
        let row = &self.rows[index];
        let open = self.attempt.filter(|a| a.grant == row.grant).map(|a| {
            let open = match a.phase {
                Phase::Checking(_) => Open::Checking,
                Phase::Out(None | Some(Route::Handed)) => Open::Launching,
                Phase::Out(Some(Route::Prompt)) => Open::Question,
                Phase::Out(Some(Route::Settings(guide))) => Open::Settings(guide),
            };
            (a.id, open)
        });
        RowState {
            seen: row.seen,
            failed: row.failed,
            witness: row.witness,
            unopened: row.unopened,
            prompt: prompts(row),
            open,
            revision: row.revision,
        }
    }

    /// Runs `change`, then raises the revision of every row whose state it changed.
    fn changing(&mut self, change: impl FnOnce(&mut Self, &mut Vec<Effect>)) -> Vec<Effect> {
        let before: Vec<RowState> = (0..self.rows.len()).map(|i| self.state(i)).collect();
        let mut effects = Vec::new();
        change(self, &mut effects);
        for (index, was) in before.into_iter().enumerate() {
            if self.state(index) != was {
                self.rows[index].revision += 1;
            }
        }
        effects
    }

    /// Reads the row now, or once more when its read in flight lands.
    fn want_read(&mut self, index: usize, effects: &mut Vec<Effect>) {
        if self.rows[index].reading.is_some() {
            if self.rows[index].again == ReadAgain::No {
                self.rows[index].again = ReadAgain::Refresh;
            }
            return;
        }
        let id = ReadId(self.take_id());
        self.rows[index].reading = Some(id);
        effects.push(Effect::Read(self.rows[index].grant, id));
    }

    /// The attempt's check found something to ask: the ask goes out.
    /// A main press once the launch's prompt is used can only open System Settings. An ask that could
    /// prompt takes the prompt as it goes out, so no order of reports can lose it; only a live
    /// report that nothing prompted gives it back.
    fn dispatch(&mut self, attempt: Attempt, effects: &mut Vec<Effect>) {
        let Some(index) = self.index(attempt.grant) else {
            return;
        };
        let row = &mut self.rows[index];
        let how = match attempt.how {
            How::Main if !prompts(row) => How::Settings,
            how => how,
        };
        if how != How::Settings {
            row.spent = true;
        }
        self.attempt = Some(Attempt {
            how,
            phase: Phase::Out(None),
            ..attempt
        });
        effects.push(Effect::Ask(attempt.id, attempt.grant, how));
    }

    /// Clears the open attempt, then lets go of what it holds.
    fn finish(&mut self, why: End, effects: &mut Vec<Effect>) {
        let Some(attempt) = self.attempt.take() else {
            return;
        };
        // The attempt's reads die with it: nothing it started may change the row or read again.
        let index = self.index(attempt.grant);
        if let Some(index) = index {
            self.rows[index].reading = None;
            self.rows[index].again = ReadAgain::No;
        }
        if matches!(attempt.phase, Phase::Out(Some(Route::Settings(_)))) {
            effects.push(Effect::Helper(None));
        }
        effects.push(Effect::Release(attempt.id, why));
        if why == End::Allowed {
            effects.push(Effect::Say(attempt.grant));
        }
    }

    fn set_phase(&mut self, phase: Phase) {
        if let Some(attempt) = &mut self.attempt {
            attempt.phase = phase;
        }
    }

    fn live(&self, id: AttemptId) -> Option<Attempt> {
        self.attempt.filter(|a| a.id == id)
    }

    fn index(&self, grant: Grant) -> Option<usize> {
        self.rows.iter().position(|row| row.grant == grant)
    }

    fn take_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

/// Whether the system can still ask: the last read offers its prompt and none went out this launch.
/// A refused use doesn't count against it: the system refuses an app it never asked about too.
fn prompts(row: &Row) -> bool {
    row.seen.offer == Offer::Prompt && !row.spent
}

pub mod follow;
pub mod place;

#[cfg(test)]
mod tests;

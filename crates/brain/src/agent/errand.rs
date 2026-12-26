use std::collections::{BTreeMap, BTreeSet};

use super::ability::{Effect, Offer, TIMER};
use super::check::{
    Decision, Folder, Permit, Question, Reader, Rights, Slot, Step, Value, View, check,
};
use super::trust::{By, Cover, File, Move, Place, Reach, Setting, Trust};

const STEPS: usize = 20;
const STALLED: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Working,
    NeedsYou(Need),
    Paused(Pause),
    Done(Finish),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Need {
    Clarification,
    Permission,
    Confirmation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pause {
    Stopped,
    Crash,
    Offline,
    Revoked,
    NotSaved,
    Uncertain,
    StepLimit,
    RepeatedAnswer,
    NoChange,
    FailedRead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Finish {
    Verified,
    Unable,
    Dismissed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ending {
    Worked,
    DidNothing,
    NotSent,
    Unknown,
}

#[derive(Clone, Copy)]
pub(crate) enum Finding {
    Result(Ending),
    Locations { from: Option<u64>, to: Option<u64> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Part(pub(crate) u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct At {
    pub(crate) boot: u64,
    pub(crate) wall: u64,
    pub(crate) ticks: u64,
}

impl At {
    fn after(self, seconds: u64) -> Option<Self> {
        Some(Self {
            wall: self.wall.checked_add(seconds)?,
            ticks: self.ticks.checked_add(seconds)?,
            ..self
        })
    }

    fn late(self, due: Self) -> Option<u64> {
        if self.boot == due.boot {
            self.ticks.checked_sub(due.ticks)
        } else {
            self.wall.checked_sub(due.wall)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Work {
    One(u64),
    Files(Vec<Move>),
    Timer(At),
}

impl Work {
    fn count(&self) -> usize {
        match self {
            Self::Files(list) => list.len(),
            _ => 1,
        }
    }
}

pub(crate) struct Attempt {
    pub(crate) id: View,
    pub(crate) work: Work,
    pub(crate) undo: Option<View>,
    pub(crate) endings: Vec<Ending>,
    offer: Offer,
    folder: Option<Folder>,
    recipient: Option<Reader>,
    floor: Trust,
}

impl Attempt {
    fn read(&self) -> bool {
        self.offer.tool.effect == Effect::Looks
    }

    fn visit(&self) -> Visit {
        Visit {
            id: self.id,
            index: self.endings.len(),
        }
    }

    fn ending(&self, index: usize, finding: Finding) -> Option<Ending> {
        match (&self.work, finding) {
            (Work::Files(list), Finding::Locations { from, to }) => {
                let id = list[index].file.id;
                Some(match (from == Some(id), to == Some(id)) {
                    (false, true) => Ending::Worked,
                    (true, false) => Ending::DidNothing,
                    _ => Ending::Unknown,
                })
            }
            (Work::Files(_), Finding::Result(Ending::Worked | Ending::DidNothing))
            | (_, Finding::Locations { .. }) => None,
            (_, Finding::Result(end)) => Some(end),
        }
    }

    fn reverse(&self, step: &Step<'_>, later: &[Self]) -> Option<Work> {
        let Work::Files(list) = &self.work else {
            return None;
        };
        if self.undo.is_some()
            || self.offer.tool.undo.is_none()
            || self.offer != step.offer
            || self.folder != step.folder
            || self.recipient.as_ref() != step.recipient
        {
            return None;
        }
        let changed: BTreeSet<_> = later
            .iter()
            .flat_map(Self::effects)
            .map(|(key, _)| key)
            .collect();
        // Last in, first out: files leave a new folder before the folder goes.
        let items = list
            .iter()
            .zip(&self.endings)
            .rev()
            .filter_map(|(item, end)| {
                (*end == Ending::Worked && !changed.contains(&item.file.id)).then_some(Move {
                    from: item.to,
                    to: item.from,
                    placed: By::Code,
                    ..*item
                })
            });
        Some(Work::Files(items.collect()))
    }

    fn items(&self) -> impl Iterator<Item = (&Move, Ending)> {
        let list = match &self.work {
            Work::Files(list) => &list[..],
            _ => &[],
        };
        list.iter().zip(self.endings.iter().copied())
    }

    fn effects(&self) -> impl Iterator<Item = (u64, Option<Place>)> {
        self.endings.iter().enumerate().filter_map(|(i, end)| {
            if self.read() || matches!(end, Ending::NotSent | Ending::DidNothing) {
                return None;
            }
            match &self.work {
                Work::One(key)
                    if *end == Ending::Unknown || self.offer.tool.effect != Effect::Small =>
                {
                    Some((*key, None))
                }
                Work::Files(list) => Some((
                    list[i].file.id,
                    (*end == Ending::Worked).then_some(list[i].to),
                )),
                _ => None,
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Visit {
    pub(crate) id: View,
    pub(crate) index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scan {
    pub(crate) attempt: View,
    revision: u64,
    admitted: usize,
}

pub(crate) struct Review<'a> {
    question: Question<'a>,
    work: Work,
    undo: Option<View>,
}

impl Review<'_> {
    pub(crate) fn question(&self) -> &Question<'_> {
        &self.question
    }

    pub(crate) fn work(&self) -> &Work {
        &self.work
    }
}

pub(crate) enum Event<'a> {
    Suggest(View, Step<'a>, Work),
    Undo(View, Step<'a>, View),
    Timer(View, At, u64),
    Tick(View, At),
    Ask(View),
    Unable(View),
    Finish(View),
    Verified(View, Vec<(Part, View)>),
    /// The yes, and what the person picked for it to cover from now on.
    Yes(Review<'a>, Option<Cover>),
    Correct(View, Vec<Part>),
    Changed(View),
    Saved(View),
    NotSaved(View),
    Ready(Visit, Option<File>),
    Observed(Visit, Finding),
    Inspected(Scan, Vec<Finding>),
    Stop,
    Offline,
    Recover(At),
    Resume(View),
    Dismiss(View),
}

pub(crate) enum Action<'a> {
    Ask(Review<'a>),
    Remember(Setting),
    Read(View, Step<'a>),
    Save(View, Step<'a>),
    Prepare(Visit),
    Send(Visit),
    Close,
    Inspect(Scan),
    Record(View),
    Verify(View),
    Missing(Vec<Part>),
    TimerNotSaved(View),
    Ring(View, u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Saving,
    Preparing,
    Sent,
    Inspecting(Scan),
    Verifying,
}

pub(crate) struct Errand {
    view: View,
    state: State,
    phase: Phase,
    parts: Vec<Part>,
    attempts: Vec<Attempt>,
    since_resume: usize,
    countdown: Option<(View, At)>,
}

impl Errand {
    pub(crate) fn new(errand: u64, parts: Vec<Part>) -> Option<Self> {
        (!parts.is_empty()).then_some(Self {
            view: View {
                errand,
                step: 1,
                revision: 1,
            },
            state: State::Working,
            phase: Phase::Idle,
            parts,
            attempts: Vec::new(),
            since_resume: 0,
            countdown: None,
        })
    }

    pub(crate) fn view(&self) -> View {
        self.view
    }

    pub(crate) fn state(&self) -> State {
        self.state
    }

    pub(crate) fn attempts(&self) -> &[Attempt] {
        &self.attempts
    }

    pub(crate) fn parts(&self) -> &[Part] {
        &self.parts
    }

    pub(crate) fn countdown(&self) -> Option<(View, At)> {
        self.countdown
    }

    pub(crate) fn apply<'a>(
        &mut self,
        event: Event<'a>,
        rights: &Rights<'_>,
        settings: &[Setting],
    ) -> Vec<Action<'a>> {
        let working = self.state == State::Working;
        let idle = working && self.phase == Phase::Idle && self.countdown.is_none();
        let local_timer = self.countdown.is_some() || self.saving_timer();
        let waiting = matches!(self.state, State::NeedsYou(_));
        let paused = matches!(self.state, State::Paused(_)) && self.phase == Phase::Idle;
        let saving = |id| self.phase == Phase::Saving && self.last().id == id;
        match event {
            Event::Suggest(id, step, work) if idle => {
                self.suggest(id, step, work, None, rights, settings)
            }
            Event::Undo(id, step, of) if idle && id == self.view => {
                let original = self.attempts.iter().position(|a| a.id == of);
                let Some(work) =
                    original.and_then(|i| self.attempts[i].reverse(&step, &self.attempts[i + 1..]))
                else {
                    return self.reject();
                };
                self.suggest(id, step, work, Some(of), rights, settings)
            }
            Event::Yes(card, picked) if waiting && card.question.view() == self.view => {
                self.state = State::Working;
                let reach = self.reach(&card.work);
                match check(card.question.confirm(picked), rights, settings, &reach) {
                    Decision::Go(permit) | Decision::Save(permit) => {
                        self.begin(permit, card.work, card.undo)
                    }
                    _ => self.pause(Pause::Revoked),
                }
            }
            Event::Ask(id) if idle && id == self.view => {
                self.state = State::NeedsYou(Need::Clarification);
                vec![]
            }
            Event::Unable(id) if idle && id == self.view => {
                self.state = State::Done(Finish::Unable);
                vec![]
            }
            Event::Finish(id) if idle && id == self.view => {
                self.phase = Phase::Verifying;
                vec![Action::Verify(id)]
            }
            Event::Verified(id, proofs) if self.phase == Phase::Verifying && id == self.view => {
                self.verify(&proofs)
            }
            Event::Saved(id) if saving(id) => {
                if matches!(self.last().work, Work::Timer(_)) {
                    self.end(Ending::Worked)
                } else {
                    self.prepare()
                }
            }
            Event::NotSaved(id) if saving(id) => self.not_saved(id),
            Event::Ready(at, file)
                if self.phase == Phase::Preparing && self.last().visit() == at =>
            {
                self.ready(at, file, rights, settings)
            }
            Event::Observed(at, found)
                if self.phase == Phase::Sent && self.last().visit() == at =>
            {
                self.last()
                    .ending(at.index, found)
                    .map_or_else(Vec::new, |end| self.end(end))
            }
            Event::Inspected(scan, findings) if self.phase == Phase::Inspecting(scan) => {
                self.inspected(scan, findings)
            }
            Event::Timer(id, now, seconds) if id == self.view && working => {
                self.timer(now, seconds, rights)
            }
            Event::Tick(id, now)
                if self.phase == Phase::Idle && self.countdown.is_some_and(|(v, _)| v == id) =>
            {
                self.tick(now)
            }
            Event::Correct(id, parts) if id == self.view && !parts.is_empty() => {
                self.parts = parts;
                if !matches!(self.state, State::Paused(_)) {
                    self.state = State::Working;
                }
                self.interrupt()
            }
            Event::Changed(id) if id == self.view && working && !local_timer => self.interrupt(),
            Event::Changed(id) if id == self.view && waiting => self.withdraw(),
            Event::Stop if waiting => self.dismiss(),
            Event::Stop if working => self.pause(Pause::Stopped),
            Event::Offline if working && !local_timer => self.pause(Pause::Offline),
            Event::Recover(now) => self.recover(now),
            Event::Resume(id) if id == self.view && paused => {
                self.since_resume = self.attempts.len();
                self.state = State::Working;
                self.reject()
            }
            Event::Dismiss(id) if id == self.view && (waiting || paused) => self.dismiss(),
            _ => vec![],
        }
    }

    fn withdraw<'a>(&mut self) -> Vec<Action<'a>> {
        self.state = State::NeedsYou(Need::Clarification);
        self.interrupt()
    }

    fn dismiss<'a>(&mut self) -> Vec<Action<'a>> {
        self.state = State::Done(Finish::Dismissed);
        vec![]
    }

    fn reject<'a>(&mut self) -> Vec<Action<'a>> {
        self.view.revision += 1;
        vec![]
    }

    fn last(&self) -> &Attempt {
        self.attempts
            .last()
            .expect("an active phase owns an attempt")
    }

    fn current(&mut self) -> &mut Attempt {
        self.attempts
            .last_mut()
            .expect("an active phase owns an attempt")
    }

    fn suggest<'a>(
        &mut self,
        id: View,
        step: Step<'a>,
        work: Work,
        undo: Option<View>,
        rights: &Rights<'_>,
        settings: &[Setting],
    ) -> Vec<Action<'a>> {
        let Some(suggestion) = Slot::new(self.view).answer(id, step) else {
            return vec![];
        };
        match check(suggestion, rights, settings, &self.reach(&work)) {
            Decision::No => self.reject(),
            Decision::Ask(question) => {
                if !self.allowed(question.step(), &work) {
                    return self.reject();
                }
                self.state = State::NeedsYou(if question.remembers() {
                    Need::Permission
                } else {
                    Need::Confirmation
                });
                vec![Action::Ask(Review {
                    question,
                    work,
                    undo,
                })]
            }
            Decision::Save(permit) | Decision::Go(permit) => {
                if !self.allowed(permit.step(), &work) {
                    return self.reject();
                }
                self.begin(permit, work, undo)
            }
        }
    }

    fn reach<'w>(&self, work: &'w Work) -> Reach<'w> {
        match work {
            Work::Files(list) => Reach::of(list, &self.made()),
            _ => Reach::default(),
        }
    }

    /// Files he made in this job, at the version he left them. One that went where the
    /// person's file was isn't his, however it got there.
    fn made(&self) -> BTreeSet<File> {
        let mut made = BTreeSet::new();
        let mut theirs = BTreeSet::new();
        for (item, end) in self.attempts.iter().flat_map(Attempt::items) {
            if !item.from.is_new() && !made.contains(&item.file) {
                theirs.insert(item.from);
            }
            match end {
                Ending::Worked | Ending::Unknown if theirs.contains(&item.to) => {
                    made.remove(&item.file);
                }
                Ending::Worked if item.from.is_new() => {
                    made.insert(item.file);
                }
                _ => {}
            }
        }
        made
    }

    fn allowed(&self, step: &Step<'_>, work: &Work) -> bool {
        let tool = step.offer.tool;
        let past = || self.attempts.iter().flat_map(Attempt::effects);
        match work {
            Work::Timer(_) => false,
            Work::One(key) => {
                tool.effect == Effect::Looks
                    || (step.offer != TIMER
                        && !tool.needs_folder
                        && !past().any(|(id, _)| id == *key))
            }
            Work::Files(list) => {
                let locations: BTreeMap<_, _> = past().collect();
                let mut unique = BTreeSet::new();
                tool.needs_folder
                    && tool.effect == Effect::Lasts
                    && !list.is_empty()
                    && list.iter().all(|m| {
                        m.from != m.to
                            && unique.insert(m.file.id)
                            && locations
                                .get(&m.file.id)
                                .is_none_or(|last| *last == Some(m.from))
                    })
            }
        }
    }

    fn begin<'a>(&mut self, permit: Permit<'a>, work: Work, undo: Option<View>) -> Vec<Action<'a>> {
        let floor = permit.floor();
        let (id, step, grant) = permit.take();
        let read = step.offer.tool.effect == Effect::Looks;
        if !read
            && matches!(work, Work::One(_))
            && self.attempts[self.since_resume..]
                .iter()
                .any(|a| !a.read() && a.id.revision == id.revision && a.work == work)
        {
            return self.pause(Pause::RepeatedAnswer);
        }
        let mut actions = Vec::new();
        if let Some(grant) = grant {
            actions.push(Action::Remember(grant));
        }
        self.attempts.push(Attempt {
            id,
            work,
            undo,
            endings: vec![],
            offer: step.offer,
            folder: step.folder,
            recipient: step.recipient.cloned(),
            floor,
        });
        self.view.step += 1;
        if read {
            self.phase = Phase::Sent;
            actions.push(Action::Read(id, step));
        } else {
            self.phase = Phase::Saving;
            actions.push(Action::Save(id, step));
        }
        actions
    }

    fn prepare<'a>(&mut self) -> Vec<Action<'a>> {
        self.phase = Phase::Preparing;
        vec![Action::Prepare(self.last().visit())]
    }

    fn ready<'a>(
        &mut self,
        at: Visit,
        file: Option<File>,
        rights: &Rights<'_>,
        settings: &[Setting],
    ) -> Vec<Action<'a>> {
        let active = self.last();
        let reader = active.recipient.as_ref();
        let item = match &active.work {
            Work::Files(list) => Some(list[at.index]),
            _ => None,
        };
        if rights.current != self.view
            || !rights.admits(active.offer, active.folder, reader)
            || rights.trust(item.as_slice(), None, &settings.iter(), reader) < Some(active.floor)
        {
            return self.pause(Pause::Revoked);
        }
        if item.is_some_and(|item| Some(item.file) != file) {
            return self.end(Ending::NotSent);
        }
        self.phase = Phase::Sent;
        vec![Action::Send(at)]
    }

    fn end<'a>(&mut self, end: Ending) -> Vec<Action<'a>> {
        let attempt = self.current();
        attempt.endings.push(end);
        if end == Ending::Unknown {
            attempt
                .endings
                .resize(attempt.work.count(), Ending::NotSent);
        } else if attempt.endings.len() < attempt.work.count() {
            return self.prepare();
        }
        self.record()
    }

    fn record<'a>(&mut self) -> Vec<Action<'a>> {
        self.phase = Phase::Idle;
        if self.state == State::Working {
            if self.last().endings.contains(&Ending::Unknown) {
                self.state = State::Paused(Pause::Uncertain);
            } else if let Work::Timer(due) = self.last().work
                && self.last().endings == [Ending::Worked]
            {
                self.countdown = Some((self.last().id, due));
            } else if let Some(reason) = self.limit() {
                self.state = State::Paused(reason);
            }
        }
        vec![Action::Record(self.last().id)]
    }

    fn limit(&self) -> Option<Pause> {
        let recent = &self.attempts[self.since_resume..];
        let last = self.last();
        if last.read() {
            if recent
                .iter()
                .rev()
                .filter(|a| a.read() && a.work == last.work)
                .take_while(|a| a.endings == [Ending::DidNothing])
                .count()
                >= STALLED
            {
                return Some(Pause::FailedRead);
            }
        } else if recent
            .iter()
            .rev()
            .filter(|a| !a.read())
            .take_while(|a| !a.endings.contains(&Ending::Worked))
            .count()
            >= STALLED
        {
            return Some(Pause::NoChange);
        }
        (recent.len() >= STEPS).then_some(Pause::StepLimit)
    }

    fn verify<'a>(&mut self, proofs: &[(Part, View)]) -> Vec<Action<'a>> {
        self.phase = Phase::Idle;
        let missing: Vec<_> = self
            .parts
            .iter()
            .copied()
            .filter(|part| {
                !proofs.iter().any(|(p, id)| {
                    p == part
                        && self.attempts.iter().any(|a| {
                            a.id == *id && a.endings.iter().all(|end| *end == Ending::Worked)
                        })
                })
            })
            .collect();
        if missing.is_empty() {
            self.state = State::Done(Finish::Verified);
            vec![]
        } else {
            self.view.revision += 1;
            vec![Action::Missing(missing)]
        }
    }

    fn pause<'a>(&mut self, reason: Pause) -> Vec<Action<'a>> {
        self.state = State::Paused(reason);
        self.interrupt()
    }

    fn not_saved<'a>(&mut self, id: View) -> Vec<Action<'a>> {
        if self.countdown.is_some() {
            self.current().endings.push(Ending::NotSent);
            self.phase = Phase::Idle;
            return vec![Action::Record(id), Action::TimerNotSaved(id)];
        }
        self.state = State::Paused(Pause::NotSaved);
        self.unsent()
    }

    fn unsent<'a>(&mut self) -> Vec<Action<'a>> {
        let attempt = self.current();
        attempt
            .endings
            .resize(attempt.work.count(), Ending::NotSent);
        let mut actions = vec![Action::Close];
        actions.extend(self.record());
        actions
    }

    fn interrupt<'a>(&mut self) -> Vec<Action<'a>> {
        self.view.revision += 1;
        self.countdown = None;
        match self.phase {
            Phase::Saving if self.saving_timer() => self.unsent(),
            Phase::Sent if self.last().read() => {
                let mut actions = vec![Action::Close];
                actions.extend(self.end(Ending::DidNothing));
                actions
            }
            Phase::Saving | Phase::Preparing | Phase::Sent => {
                let sent = self.last().endings.len() + usize::from(self.phase == Phase::Sent);
                self.inspect(sent)
            }
            Phase::Inspecting(_) => vec![],
            Phase::Idle | Phase::Verifying => {
                self.phase = Phase::Idle;
                vec![Action::Close]
            }
        }
    }

    fn inspect<'a>(&mut self, admitted: usize) -> Vec<Action<'a>> {
        let scan = Scan {
            attempt: self.last().id,
            revision: self.view.revision,
            admitted,
        };
        self.phase = Phase::Inspecting(scan);
        vec![Action::Close, Action::Inspect(scan)]
    }

    fn recover<'a>(&mut self, now: At) -> Vec<Action<'a>> {
        if self.saving_timer() {
            let mut actions = self.end(Ending::Worked);
            actions.extend(self.tick(now));
            return actions;
        }
        if self.countdown.is_some() {
            return self.tick(now);
        }
        if let Phase::Inspecting(scan) = self.phase {
            self.view.revision += 1;
            if self.state == State::Working {
                self.state = State::Paused(Pause::Crash);
            }
            return self.inspect(scan.admitted);
        }
        if matches!(self.phase, Phase::Saving | Phase::Sent | Phase::Preparing)
            && !self.last().read()
        {
            self.view.revision += 1;
            self.state = State::Paused(Pause::Crash);
            self.current().endings.clear();
            return self.inspect(self.last().work.count());
        }
        match self.state {
            State::Working => self.pause(Pause::Crash),
            State::NeedsYou(_) => self.withdraw(),
            State::Paused(_) | State::Done(_) => vec![],
        }
    }

    fn inspected<'a>(&mut self, scan: Scan, findings: Vec<Finding>) -> Vec<Action<'a>> {
        let attempt = self.current();
        if findings.len() != attempt.work.count() {
            return vec![];
        }
        let Some(rest) = findings
            .into_iter()
            .enumerate()
            .take(scan.admitted)
            .skip(attempt.endings.len())
            .map(|(i, found)| attempt.ending(i, found))
            .collect::<Option<Vec<_>>>()
        else {
            return vec![];
        };
        attempt.endings.extend(rest);
        attempt
            .endings
            .resize(attempt.work.count(), Ending::NotSent);
        self.record()
    }

    fn saving_timer(&self) -> bool {
        self.phase == Phase::Saving && matches!(self.last().work, Work::Timer(_))
    }

    fn timer<'a>(&mut self, now: At, seconds: u64, rights: &Rights<'_>) -> Vec<Action<'a>> {
        let replacing = self.saving_timer();
        if self.parts.len() != 1 || !(replacing || self.phase == Phase::Idle) {
            return vec![];
        }
        let Some(due) = now.after(seconds) else {
            return self.reject();
        };
        let step = Step {
            offer: TIMER,
            value: Value::Number(seconds, "seconds"),
            folder: None,
            recipient: None,
        };
        let Some(suggestion) = Slot::new(self.view).answer(self.view, step) else {
            return vec![];
        };
        let Decision::Save(permit) = check(suggestion, rights, &[], &Reach::default()) else {
            return self.reject();
        };
        let mut actions = Vec::new();
        if replacing {
            self.current().endings.push(Ending::NotSent);
            actions.push(Action::Record(self.last().id));
        }
        actions.extend(self.begin(permit, Work::Timer(due), None));
        actions
    }

    fn tick<'a>(&mut self, now: At) -> Vec<Action<'a>> {
        let Some((id, due)) = self.countdown else {
            return vec![];
        };
        let Some(late) = now.late(due) else {
            return vec![];
        };
        self.countdown = None;
        self.state = State::Done(Finish::Verified);
        vec![Action::Ring(id, late)]
    }
}

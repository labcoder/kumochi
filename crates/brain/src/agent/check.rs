use kumochi_protocol::message::ConnectionKind;

use super::ability::{Effect, Offer, Short};
use super::sums;
use super::trust::{Cover, Known, Move, Reach, Setting, Trust, nearest, writing};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Reader {
    pub(crate) connection: ConnectionKind,
    pub(crate) generation: u64,
    pub(crate) model: String,
}

/// An identity resolved by the host, never an unchecked path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Folder(pub(crate) u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct View {
    pub(crate) errand: u64,
    pub(crate) step: u64,
    pub(crate) revision: u64,
}

pub(crate) struct Rights<'a> {
    pub(crate) current: View,
    pub(crate) offered: &'a [Offer],
    /// Each folder in reach. Leave out a private folder: that refuses everything
    /// inside it too, whatever the settings say.
    pub(crate) folders: &'a [Known],
    /// The folder that stands for all the person's own files.
    pub(crate) all: Option<Folder>,
    pub(crate) reader: Option<&'a Reader>,
    /// The reader has seen a page, mail or document from someone else during this job.
    pub(crate) outside: bool,
}

impl Rights<'_> {
    pub(crate) fn admits(
        &self,
        offer: Offer,
        folder: Option<Folder>,
        recipient: Option<&Reader>,
    ) -> bool {
        self.offered.contains(&offer)
            && folder.is_some() == offer.tool.needs_folder
            && recipient.is_some() == offer.tool.needs_reader
            && folder.is_none_or(|id| self.folders.iter().any(|known| known.folder == id))
            && (recipient.is_none() || recipient == self.reader)
    }

    /// The least trust in any folder this list touches, or in `folder` if it touches none.
    /// `None` if one of them is out of reach.
    pub(crate) fn trust<'a>(
        &self,
        list: &[Move],
        folder: Option<Folder>,
        settings: &(impl Iterator<Item = &'a Setting> + Clone),
        reader: Option<&Reader>,
    ) -> Option<Trust> {
        let read = |folder| nearest(folder, self.folders, settings, reader);
        let write = |folder| writing(folder, self.folders, settings, reader);
        let mut items = list
            .iter()
            .flat_map(|item| {
                let reads = item.reads().into_iter().map(read);
                reads.chain(item.writes(self.folders).map(write))
            })
            .peekable();
        folder
            .filter(|_| items.peek().is_none())
            .into_iter()
            .map(read)
            .chain(items)
            .try_fold(Trust::Change, |least, trust| Some(least.min(trust?)))
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Value<'a> {
    Nothing,
    Words(&'a str),
    Number(u64, &'a str),
}

impl Value<'_> {
    fn fits(self, short: Short) -> bool {
        match (self, short) {
            (Self::Nothing, Short::Nothing) => true,
            (Self::Words(words), Short::Words) => {
                words.len() <= 16 * 1024 && !words.trim().is_empty() && !words.contains('\0')
            }
            (Self::Number(n, unit), Short::Number(expected)) => n > 0 && unit == expected,
            _ => false,
        }
    }
}

pub(crate) struct Step<'a> {
    pub(crate) offer: Offer,
    pub(crate) value: Value<'a>,
    pub(crate) folder: Option<Folder>,
    pub(crate) recipient: Option<&'a Reader>,
}

enum Consent {
    Unasked,
    Once,
    Remember(Setting),
}

pub(crate) struct Suggestion<'a> {
    view: View,
    step: Step<'a>,
    consent: Consent,
}

/// One slot per view. A late answer cannot take a new view's slot.
pub(crate) struct Slot(Option<View>);

impl Slot {
    pub(crate) fn new(view: View) -> Self {
        Self(Some(view))
    }

    pub(crate) fn answer<'a>(&mut self, view: View, step: Step<'a>) -> Option<Suggestion<'a>> {
        let view = self.0.take_if(|current| *current == view)?;
        Some(Suggestion {
            view,
            step,
            consent: Consent::Unasked,
        })
    }
}

pub(crate) struct Question<'a> {
    suggestion: Suggestion<'a>,
    covers: Vec<(Cover, Setting)>,
}

impl<'a> Question<'a> {
    pub(crate) fn view(&self) -> View {
        self.suggestion.view
    }

    pub(crate) fn step(&self) -> &Step<'a> {
        &self.suggestion.step
    }

    /// What a yes may cover from now on. The card starts on the first.
    pub(crate) fn covers(&self) -> impl Iterator<Item = Cover> {
        self.covers.iter().map(|(cover, _)| *cover)
    }

    pub(crate) fn remembers(&self) -> bool {
        !self.covers.is_empty()
    }

    /// Without a cover, or with one the card didn't offer, the yes is for this step only.
    pub(crate) fn confirm(self, picked: Option<Cover>) -> Suggestion<'a> {
        let mut covers = self.covers.into_iter();
        let covered = covers.find(|(cover, _)| Some(*cover) == picked);
        Suggestion {
            consent: covered.map_or(Consent::Once, |(_, setting)| Consent::Remember(setting)),
            ..self.suggestion
        }
    }
}

pub(crate) enum Decision<'a> {
    Go(Permit<'a>),
    Save(Permit<'a>),
    Ask(Question<'a>),
    No,
}

pub(crate) struct Permit<'a> {
    view: View,
    step: Step<'a>,
    remember: Option<Setting>,
    floor: Trust,
}

impl<'a> Permit<'a> {
    pub(crate) fn step(&self) -> &Step<'_> {
        &self.step
    }

    /// The least trust a folder may fall to before this stops.
    pub(crate) fn floor(&self) -> Trust {
        self.floor
    }

    pub(crate) fn take(self) -> (View, Step<'a>, Option<Setting>) {
        (self.view, self.step, self.remember)
    }

    pub(crate) fn sum(self) -> Option<sums::Amount> {
        match (self.step.offer.tool.name, self.step.value) {
            ("sum", Value::Words(expression)) => sums::calculate(expression),
            _ => None,
        }
    }
}

pub(crate) fn check<'a>(
    suggestion: Suggestion<'a>,
    rights: &Rights<'_>,
    settings: &[Setting],
    reach: &Reach<'_>,
) -> Decision<'a> {
    let Suggestion {
        view,
        step,
        consent,
    } = suggestion;
    let tool = step.offer.tool;
    if view != rights.current
        || !rights.admits(step.offer, step.folder, step.recipient)
        || !step.value.fits(tool.short)
    {
        return Decision::No;
    }
    let trust = rights.trust(reach.list, step.folder, &settings.iter(), step.recipient);
    let Some(trust) = trust.filter(|trust| *trust != Trust::Blocked) else {
        return Decision::No;
    };

    // The trust that lets this go ahead unasked. None: always ask.
    let need = match tool.effect {
        Effect::Looks | Effect::Small => Some(Trust::Add),
        // Someone else's words may be steering him, so after them trust covers less.
        Effect::Lasts if tool.needs_folder && rights.outside => reach.after,
        Effect::Lasts if tool.needs_folder => reach.need,
        Effect::Lasts | Effect::Send | Effect::Pay | Effect::DeletePermanently => None,
    };
    // The person's exact words are the yes, except where others would see it.
    let said = reach.said && need.is_some() && trust > Trust::Shared;
    let mut floor = need.map_or(trust, |need| need.min(trust));
    let mut remember = None;
    match consent {
        Consent::Unasked if !said && need.is_none_or(|need| trust < need) => {
            let once = need == Some(Trust::Add) && trust == Trust::Unset;
            let offer = |(cover, folder): (Cover, Option<Folder>)| {
                let setting = Setting {
                    folder: folder.filter(|_| once)?,
                    trust: Trust::Add,
                    reader: step.recipient.cloned(),
                };
                let trust = rights.trust(
                    reach.list,
                    step.folder,
                    &settings.iter().chain([&setting]),
                    step.recipient,
                );
                (trust >= Some(Trust::Add)).then_some((cover, setting))
            };
            let here = step.folder.filter(|_| step.folder != rights.all);
            let covers = [(Cover::AllFiles, rights.all), (Cover::ThisFolder, here)];
            return Decision::Ask(Question {
                covers: covers.into_iter().filter_map(offer).collect(),
                suggestion: Suggestion {
                    view,
                    step,
                    consent: Consent::Unasked,
                },
            });
        }
        Consent::Remember(grant) if trust == Trust::Unset => {
            floor = grant.trust;
            remember = Some(grant);
        }
        Consent::Unasked | Consent::Once | Consent::Remember(_) => {}
    }
    let permit = Permit {
        view,
        step,
        remember,
        floor,
    };
    if tool.effect == Effect::Looks {
        Decision::Go(permit)
    } else {
        Decision::Save(permit)
    }
}

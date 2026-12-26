use kumochi_protocol::message::ConnectionKind;

use super::ability::{Effect, Offer, Short};
use super::sums;
use super::trust::{Move, Reach, Setting, Trust, nearest};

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
    /// Each folder in reach, and the one it is in. Leave out a private folder:
    /// that refuses everything inside it too, whatever the settings say.
    pub(crate) folders: &'a [(Folder, Option<Folder>)],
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
            && folder.is_none_or(|id| self.folders.iter().any(|(known, _)| *known == id))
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
        let items = list.iter().flat_map(|item| item.touches(self.folders));
        let mut items = items.peekable();
        folder
            .filter(|_| items.peek().is_none())
            .into_iter()
            .chain(items)
            .try_fold(Trust::Change, |least, folder| {
                nearest(folder, self.folders, settings, reader).map(|trust| trust.min(least))
            })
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

pub(crate) struct Question<'a>(Suggestion<'a>);

impl<'a> Question<'a> {
    pub(crate) fn view(&self) -> View {
        self.0.view
    }

    pub(crate) fn step(&self) -> &Step<'a> {
        &self.0.step
    }

    pub(crate) fn remembers(&self) -> bool {
        matches!(self.0.consent, Consent::Remember(_))
    }

    pub(crate) fn confirm(self) -> Suggestion<'a> {
        self.0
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
        // Someone else's words may be steering him, so trust alone isn't enough after them.
        Effect::Lasts if tool.needs_folder && !rights.outside => reach.need,
        Effect::Lasts | Effect::Send | Effect::Pay | Effect::DeletePermanently => None,
    };
    let mut floor = need.map_or(trust, |need| need.min(trust));
    let mut remember = None;
    match consent {
        Consent::Unasked if need.is_none_or(|need| trust < need) => {
            let grant = step
                .folder
                .filter(|_| need == Some(Trust::Add) && trust == Trust::Unset)
                .map(|folder| Setting {
                    folder,
                    trust: Trust::Add,
                    reader: step.recipient.cloned(),
                })
                .filter(|grant| {
                    let settings = &settings.iter().chain([grant]);
                    rights.trust(reach.list, step.folder, settings, step.recipient)
                        >= Some(Trust::Add)
                });
            return Decision::Ask(Question(Suggestion {
                view,
                step,
                consent: grant.map_or(Consent::Once, Consent::Remember),
            }));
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

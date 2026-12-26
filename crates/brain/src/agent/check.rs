use kumochi_protocol::message::ConnectionKind;

use super::ability::{Effect, Offer, Short};
use super::sums;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Reader {
    pub(crate) connection: ConnectionKind,
    pub(crate) generation: u64,
    pub(crate) model: String,
}

/// An identity resolved by the host, never an unchecked path.
#[derive(Clone, Copy, PartialEq, Eq)]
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
    pub(crate) folders: &'a [Folder],
    pub(crate) reader: Option<&'a Reader>,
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
            && folder.is_none_or(|id| self.folders.contains(&id))
            && (recipient.is_none() || recipient == self.reader)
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

pub(crate) struct Grant {
    offer: Offer,
    folder: Option<Folder>,
    recipient: Option<Reader>,
}

enum Consent {
    Unasked,
    Once,
    Remember,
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
        matches!(self.0.consent, Consent::Remember)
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
    remember: Option<Grant>,
}

impl<'a> Permit<'a> {
    pub(crate) fn step(&self) -> &Step<'_> {
        &self.step
    }

    pub(crate) fn take(self) -> (View, Step<'a>, Option<Grant>) {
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
    allowed: &[Grant],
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

    let always = match tool.effect {
        Effect::Looks | Effect::Small => false,
        Effect::Lasts | Effect::Send | Effect::Pay | Effect::DeletePermanently => true,
    };
    let covers = |grant: &Grant| {
        grant.offer == step.offer
            && grant.folder == step.folder
            && grant.recipient.as_ref() == step.recipient
    };
    if matches!(consent, Consent::Unasked)
        && (always || step.folder.is_some() && !allowed.iter().any(covers))
    {
        let consent = if always {
            Consent::Once
        } else {
            Consent::Remember
        };
        return Decision::Ask(Question(Suggestion {
            view,
            step,
            consent,
        }));
    }
    let remember = (!always && matches!(consent, Consent::Remember)).then(|| Grant {
        offer: step.offer,
        folder: step.folder,
        recipient: step.recipient.cloned(),
    });
    let permit = Permit {
        view,
        step,
        remember,
    };
    if tool.effect == Effect::Looks {
        Decision::Go(permit)
    } else {
        Decision::Save(permit)
    }
}

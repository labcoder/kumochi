use std::collections::BTreeSet;

use super::check::{Folder, Reader};

/// What Kumo may do without asking in a folder and everything inside it.
/// Each level allows what the ones before it allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Trust {
    Blocked,
    /// Others see what is put here, or the host can't tell. Ask every time. Never stored.
    Shared,
    /// Ask every time.
    Ask,
    /// Nothing chosen: ask once, then remember. Never stored.
    Unset,
    /// Look, and add new things.
    Add,
    /// Also change what's there.
    Change,
}

/// What the person picked for a remembered yes to cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cover {
    AllFiles,
    ThisFolder,
}

/// The person's choice for one folder, from settings or from a remembered yes.
/// `Blocked` and `Ask` hold for every reader. More trust is only for the reader named.
pub(crate) struct Setting {
    pub(crate) folder: Folder,
    pub(crate) trust: Trust,
    pub(crate) reader: Option<Reader>,
}

/// A folder as the host found it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Known {
    pub(crate) folder: Folder,
    pub(crate) inside: Option<Folder>,
    /// The host made sure nobody else can see what is put here. False if it can't tell.
    pub(crate) unshared: bool,
}

/// This folder and each one around it, nearest first. `None` if one of them was withheld.
fn outward(folder: Folder, folders: &[Known]) -> Option<Vec<Known>> {
    let mut path = Vec::new();
    let mut next = Some(folder);
    while let Some(at) = next {
        let known = folders.iter().find(|known| known.folder == at)?;
        if path.len() == folders.len() {
            return None;
        }
        path.push(*known);
        next = known.inside;
    }
    Some(path)
}

/// The nearest setting that holds for this reader decides. Past a nearer one that trusts
/// only another reader, a restriction still holds but trust doesn't reach.
pub(super) fn nearest<'a>(
    folder: Folder,
    folders: &[Known],
    settings: &(impl Iterator<Item = &'a Setting> + Clone),
    reader: Option<&Reader>,
) -> Option<Trust> {
    let mut most = Trust::Change;
    for at in outward(folder, folders)? {
        let mut here = settings.clone().filter(|set| set.folder == at.folder);
        let held = here
            .clone()
            .filter(|set| set.trust < Trust::Add || set.reader.as_ref() == reader)
            .map(|set| set.trust)
            .min();
        if let Some(trust) = held {
            return Some(trust.min(most));
        }
        if here.next().is_some() {
            most = Trust::Unset;
        }
    }
    Some(Trust::Unset)
}

/// The same for changing what a folder holds. No setting covers a folder others can see.
pub(super) fn writing<'a>(
    folder: Folder,
    folders: &[Known],
    settings: &(impl Iterator<Item = &'a Setting> + Clone),
    reader: Option<&Reader>,
) -> Option<Trust> {
    let trust = nearest(folder, folders, settings, reader)?;
    let unshared = outward(folder, folders)?.iter().all(|at| at.unshared);
    Some(if unshared {
        trust
    } else {
        trust.min(Trust::Shared)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct File {
    pub(crate) id: u64,
    pub(crate) version: u64,
}

/// A location the host resolved, never a path from a suggestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Place {
    /// Among the person's files, directly in this folder.
    In(Folder, u64),
    /// In Kumo's own work area, where he makes a file or folder before putting it in place.
    New(u64),
    /// A copy in the work area. The original stays in this folder.
    CopyOf(Folder, u64),
    /// The bin, or where Kumo keeps a file he replaced.
    Out(u64),
}

impl Place {
    pub(super) fn is_new(self) -> bool {
        matches!(self, Self::New(_) | Self::CopyOf(..))
    }
}

/// What a file is, by its name and content. `Other` if the host can't tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Document,
    Folder,
    Other,
}

/// Who chose something. `Model` if our code can't show that it was one of the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// The person's own words or selection, which our code matched to exactly this.
    Person,
    Code,
    Model,
}

/// Our own code compared these two files and found every line of the old one in the new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Kept {
    old: File,
    new: File,
}

impl Kept {
    /// Each old line must still be there, in order. It may only have gained something
    /// after a comma or a semicolon at its end.
    pub(crate) fn compare((old, before): (File, &str), (new, after): (File, &str)) -> Option<Self> {
        let mut lines = after.lines();
        let mut kept = |old: &str| {
            lines.any(|new| {
                new.strip_prefix(old).is_some_and(|more| {
                    more.is_empty() || more.starts_with(", ") || more.starts_with("; ")
                })
            })
        };
        before.lines().all(&mut kept).then_some(Self { old, new })
    }
}

/// One item of a list. The gate never writes over what is at `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Move {
    pub(crate) file: File,
    pub(crate) from: Place,
    pub(crate) to: Place,
    pub(crate) kind: Kind,
    /// Who picked this file.
    pub(crate) picked: By,
    /// Who chose the folder and the name it goes to.
    pub(crate) placed: By,
    /// What it keeps of the file it replaces.
    pub(crate) kept: Option<Kept>,
}

impl Move {
    /// The folder a copy was read from.
    pub(super) fn reads(self) -> Option<Folder> {
        match self.from {
            Place::CopyOf(folder, _) => Some(folder),
            Place::In(..) | Place::New(_) | Place::Out(_) => None,
        }
    }

    /// Where it is and where it goes. If it is a folder, also itself and all those inside it,
    /// so one the host didn't list is out of reach.
    pub(super) fn writes(self, folders: &[Known]) -> impl Iterator<Item = Folder> {
        let ends = [self.from, self.to].into_iter();
        let ends = ends.filter_map(|place| match place {
            Place::In(folder, _) => Some(folder),
            Place::New(_) | Place::CopyOf(..) | Place::Out(_) => None,
        });
        let own = Folder(self.file.id);
        let known = folders.iter().any(|at| at.folder == own);
        let inside = folders.iter().map(|at| at.folder).filter(move |at| {
            known
                && outward(*at, folders)
                    .is_some_and(|path| path.iter().any(|outer| outer.folder == own))
        });
        let unlisted = !known && self.kind == Kind::Folder && matches!(self.from, Place::In(..));
        ends.chain(inside).chain(unlisted.then_some(own))
    }

    /// His own writing, a plain document, under a folder and name no model chose.
    fn is_plain_addition(&self) -> bool {
        matches!((self.from, self.to), (Place::New(_), Place::In(..)))
            && matches!(self.kind, Kind::Text | Kind::Document)
            && self.placed != By::Model
    }

    /// The person named this one file and its new name.
    fn is_exact_rename(&self) -> bool {
        matches!((self.from, self.to), (Place::In(from, _), Place::In(to, _)) if from == to)
            && self.picked == By::Person
            && self.placed == By::Person
            && self.kind != Kind::Folder
    }

    /// A new text that keeps every line of the one it replaces.
    fn adds_to(&self, old: &Self) -> bool {
        matches!(self.from, Place::New(_))
            && self.kind == Kind::Text
            && old.kind == Kind::Text
            && self.kept
                == Some(Kept {
                    old: old.file,
                    new: self.file,
                })
    }
}

/// What a list needs and where, worked out from its exact items. It never sees the suggestion.
#[derive(Default)]
pub(crate) struct Reach<'a> {
    /// The trust that covers it. `None` if none does.
    pub(super) need: Option<Trust>,
    /// The same once the reader has seen someone else's words.
    pub(super) after: Option<Trust>,
    /// The person's exact words asked for this and nothing more.
    pub(super) said: bool,
    pub(super) list: &'a [Move],
}

impl<'a> Reach<'a> {
    /// `made` holds what this job made, at the version it left behind.
    pub(crate) fn of(list: &'a [Move], made: &BTreeSet<File>) -> Self {
        let adds = |(at, item): (usize, &Move)| match (item.from, item.to) {
            (from, Place::In(..)) if from.is_new() => true,
            (Place::In(..), Place::In(..)) => made.contains(&item.file),
            // A file may only make way for the one thing that then takes its place.
            (Place::In(..), Place::Out(_)) => {
                let mut next = list[at + 1..].iter().filter(|next| next.to == item.from);
                match (next.next(), next.next()) {
                    (Some(next), None) => made.contains(&item.file) || next.adds_to(item),
                    _ => false,
                }
            }
            _ => false,
        };
        let mut need = Some(Trust::Add);
        for (at, item) in list.iter().enumerate() {
            if !adds((at, item)) {
                // He shows which of the person's files he picked, however much he is trusted.
                let shown = item.picked != By::Person && !made.contains(&item.file);
                need = need.filter(|_| !shown).map(|_| Trust::Change);
            }
        }
        Self {
            need: need.filter(|_| !list.is_empty()),
            after: (!list.is_empty() && list.iter().all(Move::is_plain_addition))
                .then_some(Trust::Add),
            said: matches!(list, [item] if item.is_exact_rename()),
            list,
        }
    }
}

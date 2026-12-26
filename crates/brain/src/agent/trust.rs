use std::collections::BTreeSet;

use super::check::{Folder, Reader};

/// What Kumo may do without asking in a folder and everything inside it.
/// Each level allows what the ones before it allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Trust {
    Blocked,
    /// Ask every time.
    Ask,
    /// Nothing chosen: ask once, then remember. Never stored.
    Unset,
    /// Look, and add new things.
    Add,
    /// Also change what's there.
    Change,
}

/// The person's choice for one folder, from settings or from a remembered yes.
/// `Blocked` and `Ask` hold for every reader. More trust is only for the reader named.
pub(crate) struct Setting {
    pub(crate) folder: Folder,
    pub(crate) trust: Trust,
    pub(crate) reader: Option<Reader>,
}

/// This folder and each one around it, nearest first. `None` if one of them was withheld.
fn outward(folder: Folder, folders: &[(Folder, Option<Folder>)]) -> Option<Vec<Folder>> {
    let mut path = vec![folder];
    for _ in folders {
        let (_, outer) = folders.iter().find(|(id, _)| path.last() == Some(id))?;
        match outer {
            Some(next) => path.push(*next),
            None => return Some(path),
        }
    }
    None
}

/// The nearest setting that holds for this reader decides. Past a nearer one that trusts
/// only another reader, a restriction still holds but trust doesn't reach.
pub(super) fn nearest<'a>(
    folder: Folder,
    folders: &[(Folder, Option<Folder>)],
    settings: &(impl Iterator<Item = &'a Setting> + Clone),
    reader: Option<&Reader>,
) -> Option<Trust> {
    let mut most = Trust::Change;
    for at in outward(folder, folders)? {
        let mut here = settings.clone().filter(|set| set.folder == at);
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

/// One item of a list. The gate never writes over what is at `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Move {
    pub(crate) file: File,
    pub(crate) from: Place,
    pub(crate) to: Place,
}

impl Move {
    /// Where it is and where it goes. If it is a folder, also itself and all those inside it.
    pub(super) fn touches(
        self,
        folders: &[(Folder, Option<Folder>)],
    ) -> impl Iterator<Item = Folder> {
        let from = match self.from {
            Place::In(folder, _) | Place::CopyOf(folder, _) => Some(folder),
            Place::New(_) | Place::Out(_) => None,
        };
        let to = match self.to {
            Place::In(folder, _) => Some(folder),
            Place::New(_) | Place::CopyOf(..) | Place::Out(_) => None,
        };
        let own = Folder(self.file.id);
        let known = folders.iter().any(|(id, _)| *id == own);
        let inside = folders.iter().filter(move |(id, _)| {
            known && outward(*id, folders).is_some_and(|path| path.contains(&own))
        });
        from.into_iter().chain(to).chain(inside.map(|(id, _)| *id))
    }
}

/// What a list needs and where, worked out from its exact items. It never sees the suggestion.
#[derive(Default)]
pub(crate) struct Reach<'a> {
    /// `None` without an exact list, so no trust covers it.
    pub(super) need: Option<Trust>,
    pub(super) list: &'a [Move],
}

impl<'a> Reach<'a> {
    /// `made` holds what this job made, at the version it left behind.
    pub(crate) fn of(list: &'a [Move], made: &BTreeSet<File>) -> Self {
        let adds = |item: &Move| match (item.from, item.to) {
            (from, Place::In(..)) if from.is_new() => true,
            (Place::In(..), Place::In(..)) => made.contains(&item.file),
            // His own file may only leave to make way for the one that replaces it.
            (Place::In(..), Place::Out(_)) => {
                made.contains(&item.file) && list.iter().any(|next| next.to == item.from)
            }
            _ => false,
        };
        Self {
            need: (!list.is_empty()).then(|| {
                if list.iter().all(adds) {
                    Trust::Add
                } else {
                    Trust::Change
                }
            }),
            list,
        }
    }
}

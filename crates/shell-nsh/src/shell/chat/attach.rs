//! The pump's half of attaching images: the box's presses, the file window's answer, the seal and
//! what the box shows of them. What each does to a conversation's images is shell-core's (`attach`).

use std::fmt;
use std::path::PathBuf;
use std::time::Instant;

use kumochi_protocol::geometry::{DisplayId, ReleasePointer};
use kumochi_shell_core::attach::{
    self, AttachId, Attachment, Blocked, FileLabel, NoPick, Press, SealAsk, SealError, Shown,
};
use kumochi_shell_core::custody::SlotKey;
use kumochi_shell_core::presence::typing::ScreenCheck;
use kumochi_shell_core::strings::Text;

use super::super::{Next, Owed, Shell};
use super::Model;

/// What the box asks about its conversation's images. Each names the conversation and the image it
/// was drawn for, so a late press on another one does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttachInput {
    /// The picture button or "Choose an image…": to add some, or to replace what failed or went.
    Choose {
        slot: SlotKey,
        over: Option<AttachId>,
    },
    /// A chip's remove button or "Continue without it".
    Remove { slot: SlotKey, id: AttachId },
}

/// What the file window answered. `Debug` prints no path.
pub(crate) enum FilePicked {
    Cancelled,
    Failed,
    Lost,
    Files(Vec<PathBuf>),
}

impl fmt::Debug for FilePicked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "Cancelled",
            Self::Failed => "Failed",
            Self::Lost => "Lost",
            Self::Files(_) => "Files",
        })
    }
}

/// A picked file to read and seal off the pump's thread. `Debug` prints no path.
pub(crate) struct SealImage {
    path: PathBuf,
    ask: SealAsk,
}

impl SealImage {
    /// Reads and seals it, blocking.
    pub(crate) fn run(self) -> (AttachId, Result<Attachment, SealError>) {
        let sealed = attach::seal_picked(&self.path, &self.ask);
        if let Err(error) = &sealed {
            tracing::info!(?error, "a picked image wasn't attached");
        }
        (self.ask.id, sealed)
    }

    #[cfg(test)]
    pub(crate) fn id_for_tests(&self) -> AttachId {
        self.ask.id
    }

    #[cfg(test)]
    pub(crate) fn file_for_tests(&self) -> String {
        let name = self.path.file_name().expect("a file");
        name.to_string_lossy().into_owned()
    }

    #[cfg(test)]
    pub(crate) fn cancel_for_tests(&self) -> attach::SealCancel {
        self.ask.cancel.clone()
    }
}

impl fmt::Debug for SealImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SealImage").field(&self.ask.id).finish()
    }
}

/// The box's images and their button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImageShown {
    /// In the order they were added.
    pub(crate) chips: Vec<(AttachId, Chip)>,
    /// Changes as any comes or goes.
    pub(crate) stamp: Option<AttachId>,
    /// How many of the files last chosen were added, when not all fitted.
    pub(crate) cut: Option<usize>,
    /// A file window is open, for this conversation or another.
    pub(crate) picking: bool,
    /// Why the button is off.
    pub(crate) off: Option<NoPick>,
    /// What a press of Send would be, words aside.
    pub(crate) press: Press,
}

impl ImageShown {
    /// The first that failed, or the line that all are gone: what waits for the user to choose.
    pub(crate) fn blocked(&self) -> Option<&(AttachId, Chip)> {
        (self.chips.iter()).find(|(_, chip)| matches!(chip, Chip::Blocked { .. }))
    }

    pub(crate) fn seen(&self) -> Seen {
        Seen {
            id: self.stamp,
            press: self.press,
            screen: None,
            aim: None,
        }
    }
}

/// The images or included screen a box showed as its press was made, and what that press would be.
/// The pump sends only what the user saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(super) id: Option<AttachId>,
    pub(super) press: Press,
    pub(super) screen: Option<ScreenCheck>,
    /// The input counter, then the pointer and its display, as a press with the screen ticked
    /// was posted ([`BoxInput::aimed`](super::boxed::BoxInput::aimed)); none before that, or when
    /// either couldn't be read.
    pub(super) aim: Option<(u64, ReleasePointer, Option<DisplayId>)>,
}

/// A box that shows no picture.
impl Default for Seen {
    fn default() -> Self {
        Self {
            id: None,
            press: Press::Plain,
            screen: None,
            aim: None,
        }
    }
}

impl Seen {
    /// What a press on this is once the pump has it, now that it would be `now`: only what was
    /// shown goes, and what was refused stays refused, for the reason shown.
    pub(super) fn holds(self, now: Self) -> Press {
        match (self.press, now.press) {
            (Press::Kept(why), _) | (_, Press::Kept(why)) => Press::Kept(why),
            _ if (Self { aim: None, ..self }) == now => now.press,
            _ if self.screen != now.screen => Press::Kept(Text::TypedScreenOther),
            _ => Press::Kept(Text::AttachOther),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Chip {
    Preparing(FileLabel),
    Ready(FileLabel),
    /// Why an image, or with no file all of them, isn't there, until the user chooses.
    Blocked {
        why: Text,
        file: Option<FileLabel>,
        /// Several went.
        several: bool,
    },
}

impl Model {
    /// What the box shows of `slot`'s images; none where no image can be attached.
    pub(super) fn image_shown(
        &self,
        slot: SlotKey,
        now: &attach::Context,
        off: Option<NoPick>,
    ) -> Option<ImageShown> {
        let attached = &self.compose.attached;
        attached.offered().then(|| ImageShown {
            chips: (attached.shown(slot).into_iter())
                .map(|(id, shown)| {
                    let chip = match shown {
                        Shown::Preparing(name) => Chip::Preparing(name.clone()),
                        Shown::Ready(name) => Chip::Ready(name.clone()),
                        Shown::Blocked(why, file) => Chip::Blocked {
                            why: why.text(),
                            file: file.cloned(),
                            several: matches!(why, Blocked::Removed { several: true, .. }),
                        },
                    };
                    (id, chip)
                })
                .collect(),
            stamp: attached.stamp(slot),
            cut: attached.cut(slot),
            picking: attached.picking(),
            off: off.or_else(|| attached.pickable(now).err()),
            press: attached.press(slot, now),
        })
    }
}

impl Shell {
    /// Whether a file window is open over one of the hosts.
    pub(in crate::platform::shell) fn picking_image(&self) -> bool {
        self.chat.0.borrow().compose.attached.picking()
    }

    pub(in crate::platform::shell) fn images_quit(&mut self) {
        self.chat.0.borrow_mut().compose.attached = attach::Attachments::default();
    }

    pub(super) fn pick_blocked(&self, m: &Model, now: Instant) -> Option<NoPick> {
        m.compose
            .included()
            .map(|_| NoPick::Screen)
            .or_else(|| self.capture.blocks_picker(now).then_some(NoPick::Capturing))
    }

    pub(super) fn attach_input(&mut self, input: AttachInput, at: Instant) {
        if self.inert() {
            return;
        }
        let mut m = self.chat.0.borrow_mut();
        if !m.compose.attached.offered() {
            return;
        }
        match input {
            AttachInput::Choose { slot, over } => {
                let now = self.attach_now(&m);
                if self.pick_blocked(&m, at).is_none()
                    && let Some(id) = m.compose.attached.pick(slot, over, &now)
                {
                    m.attach_changed(slot);
                    let room = m.compose.attached.room();
                    self.owed.push(Owed::Next(Next::PickImage { id, room }));
                }
            }
            AttachInput::Remove { slot, id } => {
                if m.compose.attached.remove(slot, id) {
                    m.attach_changed(slot);
                }
            }
        }
    }

    /// The file window `id` answered, wherever the box is by now.
    pub(in crate::platform::shell) fn image_picked(&mut self, id: AttachId, answer: FilePicked) {
        let mut m = self.chat.0.borrow_mut();
        let now = self.attach_now(&m);
        let picked = match &answer {
            FilePicked::Cancelled => attach::Picked::Cancelled,
            FilePicked::Failed => attach::Picked::Failed,
            FilePicked::Lost => {
                self.capture.route_lost();
                attach::Picked::Failed
            }
            FilePicked::Files(files) => attach::Picked::Files(files),
        };
        let asks = m.compose.attached.picked(id, picked, &now);
        if let Some(slot) = m.compose.attached.slot_of(id) {
            m.attach_changed(slot);
        }
        if let FilePicked::Files(files) = answer
            && !asks.is_empty()
        {
            let seals = (files.into_iter().zip(asks))
                .map(|(path, ask)| SealImage { path, ask })
                .collect();
            self.owed.push(Owed::Next(Next::SealImages(seals)));
        }
    }

    pub(in crate::platform::shell) fn image_sealed(
        &mut self,
        id: AttachId,
        sealed: Result<Attachment, SealError>,
    ) {
        let mut m = self.chat.0.borrow_mut();
        m.compose.attached.sealed(id, sealed);
    }
}

#[cfg(test)]
impl Seen {
    /// The counter, pointer and display its press read as it was posted.
    pub(crate) fn aim_for_tests(self) -> Option<(u64, ReleasePointer, Option<DisplayId>)> {
        self.aim
    }
}

#[cfg(test)]
impl Shell {
    /// The box's picture as its view would show it now.
    pub(crate) fn seen_for_tests(&self) -> Seen {
        let m = self.chat.0.borrow();
        let slot = m.compose.boxes.custody.box_slot();
        slot.map_or_else(Seen::default, |slot| m.seen_now(slot, &self.attach_now(&m)))
    }

    /// Lets this shell attach images on any system, as `ATTACH_IMAGES` does on Windows.
    pub(crate) fn offer_images_for_tests(&self) {
        self.chat.0.borrow_mut().compose.attached.offer_for_tests();
    }

    /// Attaches no image, as with `ATTACH_IMAGES` off or on a system that can't cap the worker.
    pub(crate) fn refuse_images_for_tests(&self) {
        self.chat.0.borrow_mut().compose.attached.refuse_for_tests();
    }
}

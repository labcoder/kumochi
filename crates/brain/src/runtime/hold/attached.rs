//! The images the user attached to a typed turn (OSC-857): their upload, assembled by the data
//! reader in one zeroed, dump-excluded buffer an image of exactly its declared length, bounded in
//! count, size, chunk and time, then held in the pair's one slot until its turn's run takes them
//! all or the turn is refused.
//! The turn queue carries only the turn, so a stop reaches the bytes at once. With
//! `ATTACH_IMAGES` off, every attached turn is refused in order and its upload's frames dropped.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use kumochi_protocol::constants::ATTACH_IMAGES;
use kumochi_protocol::message::{
    ConnectionKind, IMAGE_UPLOAD_TIME, MAX_IMAGE_BYTES, MAX_IMAGE_CHUNK, MAX_IMAGES,
};
use tokio::sync::Notify;
use tokio::time::Instant;
use zeroize::{Zeroize as _, Zeroizing};

use crate::context::{Jpeg, PictureRecipient, Screen};
use crate::coordinator::{
    AttachedTurn, Effect, ImageFrame, Input, NoImage, Picked, TypedKey, TypedPicture, TypedSnapshot,
};
use crate::runtime::{Brain, Full, Link, Origin};

const _: () = assert!(
    MAX_IMAGE_BYTES <= crate::screen::JPEG_CAP,
    "an attached image fits the picture cap"
);

/// The pair's one attached turn's images, from its upload's first frame until its run takes it.
#[derive(Debug, Default)]
enum Slot {
    #[default]
    Empty,
    /// Arriving, until its submit or deadline.
    Open(Upload),
    /// Whole and checked, with each image's size, waiting for its turn's run.
    Ready(Upload, Vec<[u32; 2]>),
}

/// One pair's attached images, shared by the data reader, which fills it, and the core, which
/// stops, expires and empties it. Never borrowed across an await.
#[derive(Debug, Default)]
pub(in crate::runtime) struct Uploads {
    slot: Slot,
    /// A turn whose upload began while another turn's images were ready: its frames are dropped and its
    /// submit is refused as busy.
    busy: Option<u32>,
    /// The highest turn the user stopped.
    stopped: Option<u32>,
    /// The turn the shell took back, one at a time: it sends no other attached turn before this
    /// one's answer.
    withdrawn: Option<u32>,
    /// Woken when an upload opens, so the core's deadline timer starts.
    opened: Arc<Notify>,
    /// A test's own switch, in place of `ATTACH_IMAGES`.
    #[cfg(test)]
    pub(super) on: Option<bool>,
}

/// One turn's upload.
#[derive(Debug)]
struct Upload {
    turn: u32,
    /// In the order they arrive, each whole before the next begins.
    images: Vec<Arriving>,
    deadline: Instant,
}

/// One image of an upload: its buffer holds exactly `len` bytes once whole, and is zeroed when
/// dropped.
struct Arriving {
    /// Declared first, so it drops after `Drop` zeroes the bytes and before they're freed.
    dump: Option<crate::platform::DumpExclusion>,
    bytes: Zeroizing<Vec<u8>>,
    len: usize,
}

impl Drop for Arriving {
    fn drop(&mut self) {
        self.bytes.zeroize();
    }
}

impl fmt::Debug for Arriving {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Arriving")
            .field("len", &self.len)
            .field("arrived", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl Arriving {
    fn new(len: usize) -> Self {
        let bytes = Zeroizing::new(Vec::with_capacity(len));
        Self {
            dump: crate::platform::DumpExclusion::new(bytes.as_ptr(), bytes.capacity()),
            bytes,
            len,
        }
    }

    /// How many of its bytes are still to come.
    fn left(&self) -> usize {
        self.len - self.bytes.len()
    }

    /// Its size, once it's a whole sealed JPEG that fits what the shell seals for `kind`.
    fn checked(&self, kind: ConnectionKind) -> Result<[u32; 2], NoImage> {
        if !self.bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || !self.bytes.ends_with(&[0xFF, 0xD9]) {
            return Err(NoImage::NotJpeg);
        }
        let size = sealed_size(&self.bytes).ok_or(NoImage::NotJpeg)?;
        fits(size, kind).then_some(size).ok_or(NoImage::Unfit)
    }

    /// The image for its run: the bytes and the dump registration covering them move together,
    /// with no copy.
    fn into_jpeg(mut self, size: [u32; 2]) -> Jpeg {
        let bytes = std::mem::take(&mut self.bytes);
        Jpeg::sealed(bytes, size, self.dump.take())
    }
}

/// The start of every JPEG the seal encodes: its start marker, then its one JFIF header, version
/// 1.2 with a 1:1 pixel aspect ratio and no thumbnail, as the pinned `image` encoder writes it.
const SEALED_START: [u8; 20] = [
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0, 1, 2, 0, 0, 1, 0, 1, 0, 0,
];

/// A sealed JPEG's width and height, read in place from its frame header without decoding
/// pixels. This checks the seal's marker framing, from its start marker to its end: the start
/// above; then only table segments and one baseline frame segment; then one scan whose data has
/// no marker but stuffed bytes; then the end marker. It refuses every other segment anywhere:
/// source metadata (Exif, XMP, ICC, IPTC), comments, another JFIF header and restarts. It doesn't
/// check what the table, frame and scan segments hold, so it doesn't prove the seal wrote them or
/// that the pixels decode: it's a second barrier behind the worker's re-encode, which is what
/// leaves no source bytes. One walk both checks the framing and reads the size, so no second
/// parser reads the segments another way.
fn sealed_size(bytes: &[u8]) -> Option<[u32; 2]> {
    if !bytes.starts_with(&SEALED_START) {
        return None;
    }
    let mut at = SEALED_START.len();
    let mut size = None;
    loop {
        let &[0xFF, marker, high, low] = bytes.get(at..at + 4)? else {
            return None;
        };
        let end = at + 2 + usize::from(u16::from_be_bytes([high, low]));
        let body = bytes.get(at + 4..end)?;
        at = end;
        match marker {
            0xDB | 0xC4 => {}
            0xC0 if size.is_none() => {
                let &[_, h1, h0, w1, w0, ..] = body else {
                    return None;
                };
                let word = |high, low| u32::from(u16::from_be_bytes([high, low]));
                size = Some([word(w1, w0), word(h1, h0)]);
            }
            0xDA => return size.filter(|_| entropy_then_end(&bytes[at..])),
            _ => return None,
        }
    }
}

/// Whether `scan` is entropy-coded data, with no marker but stuffed bytes, and then the end
/// marker.
fn entropy_then_end(scan: &[u8]) -> bool {
    let Some(mut rest) = scan.strip_suffix(&[0xFF, 0xD9]) else {
        return false;
    };
    while let Some(at) = rest.iter().position(|&byte| byte == 0xFF) {
        if rest.get(at + 1) != Some(&0x00) {
            return false;
        }
        rest = &rest[at + 2..];
    }
    true
}

/// Whether `size` fits what the shell seals for `kind`: Claude Code's seed is narrower.
fn fits([width, height]: [u32; 2], kind: ConnectionKind) -> bool {
    let [max_width, max_height] = match kind {
        ConnectionKind::ClaudeCode => kumochi_attach_seal::CLAUDE_CODE_FIT,
        _ => kumochi_attach_seal::FIT,
    };
    (1..=max_width).contains(&width) && (1..=max_height).contains(&height)
}

impl Uploads {
    /// A new pair's: nothing held, nothing stopped. Whatever was held is zeroed.
    pub(super) fn opened(&mut self) {
        *self = Self {
            opened: Arc::clone(&self.opened),
            #[cfg(test)]
            on: self.on,
            ..Self::default()
        };
    }

    #[cfg(not(test))]
    #[expect(clippy::unused_self, reason = "a test has its own switch")]
    fn on(&self) -> bool {
        ATTACH_IMAGES
    }

    #[cfg(test)]
    fn on(&self) -> bool {
        self.on.unwrap_or(ATTACH_IMAGES)
    }

    /// What wakes the core when an upload opens.
    pub(super) fn woken(&self) -> Arc<Notify> {
        Arc::clone(&self.opened)
    }

    /// When the arriving upload runs out of time. A whole one waits for its run without a clock.
    pub(in crate::runtime) fn deadline(&self) -> Option<Instant> {
        match &self.slot {
            Slot::Open(upload) => Some(upload.deadline),
            Slot::Empty | Slot::Ready(..) => None,
        }
    }

    /// Zeroes the arriving upload once its time is up at `now`.
    pub(super) fn expire(&mut self, now: Instant) {
        if matches!(&self.slot, Slot::Open(upload) if upload.deadline <= now) {
            self.slot = Slot::Empty;
            tracing::info!("an image upload ran out of time");
        }
    }

    /// The user stopped every turn up to `through`: their images are zeroed now and never begin.
    pub(super) fn stop(&mut self, through: u32) {
        self.stopped = self.stopped.max(Some(through));
        if let Slot::Open(upload) | Slot::Ready(upload, _) = &self.slot
            && upload.turn <= through
        {
            self.slot = Slot::Empty;
        }
    }

    /// The shell took back `turn` alone: its image is zeroed now and never begins. A run that took
    /// the image already keeps it.
    pub(super) fn withdraw(&mut self, turn: u32) {
        self.withdrawn = Some(turn);
        if matches!(&self.slot, Slot::Open(upload) | Slot::Ready(upload, _) if upload.turn == turn)
        {
            self.slot = Slot::Empty;
        }
    }

    /// Whether `turn` was stopped or taken back before its run began.
    pub(super) fn stopped(&self, turn: u32) -> bool {
        self.stopped.is_some_and(|through| turn <= through) || self.withdrawn == Some(turn)
    }

    /// Takes `frame` at `now`. A frame no open upload takes is dropped, which zeroes its bytes;
    /// one that breaks the upload's order or bounds ends the connection.
    pub(in crate::runtime) fn frame(
        &mut self,
        frame: ImageFrame,
        now: Instant,
    ) -> Result<(), &'static str> {
        self.expire(now);
        if !self.on() {
            return Ok(());
        }
        match frame {
            ImageFrame::Begin { turn, lens } => {
                if matches!(self.slot, Slot::Open(_)) || self.busy.is_some() {
                    return Err("an image upload began over another");
                }
                let lens: Vec<_> = (lens.into_iter())
                    .map(|len| usize::try_from(len).unwrap_or(usize::MAX))
                    .collect();
                if !(1..=MAX_IMAGES).contains(&lens.len())
                    || !lens.iter().all(|len| (1..=MAX_IMAGE_BYTES).contains(len))
                {
                    return Err("an image upload's length is out of bounds");
                }
                if self.stopped(turn) {
                    return Ok(());
                }
                if matches!(self.slot, Slot::Ready(..)) {
                    self.busy = Some(turn);
                    return Ok(());
                }
                self.slot = Slot::Open(Upload {
                    turn,
                    images: lens.into_iter().map(Arriving::new).collect(),
                    deadline: now + IMAGE_UPLOAD_TIME,
                });
                self.opened.notify_one();
            }
            ImageFrame::Chunk { turn, bytes } => {
                if !(1..=MAX_IMAGE_CHUNK).contains(&bytes.0.len()) {
                    return Err("an image chunk's length is out of bounds");
                }
                let Slot::Open(upload) = &mut self.slot else {
                    return Ok(());
                };
                if upload.turn != turn {
                    return Err("an image chunk for another turn's upload");
                }
                let image = (upload.images.iter_mut())
                    .find(|image| image.left() > 0)
                    .filter(|image| bytes.0.len() <= image.left())
                    .ok_or("an image chunk past its upload's length")?;
                image.bytes.extend_from_slice(&bytes.0);
            }
            ImageFrame::Abort { turn } => {
                self.busy.take_if(|busy| *busy == turn);
                if matches!(&self.slot, Slot::Open(upload) if upload.turn == turn) {
                    self.slot = Slot::Empty;
                }
            }
        }
        Ok(())
    }

    /// Closes at turn `turn`'s submit whatever upload is still arriving: what it held, and whether
    /// `turn`'s own upload was refused as busy.
    fn closing(&mut self, turn: u32, now: Instant) -> (Option<Upload>, bool) {
        self.expire(now);
        let open = match std::mem::take(&mut self.slot) {
            Slot::Open(upload) => Some(upload),
            held => {
                self.slot = held;
                None
            }
        };
        (open, self.busy.take() == Some(turn))
    }

    /// Turn `turn`'s submit at `now`, naming no images: any upload still arriving is zeroed.
    pub(in crate::runtime) fn close(&mut self, turn: u32, now: Instant) {
        drop(self.closing(turn, now));
    }

    /// Turn `turn`'s submit at `now`, naming images for a model on `kind`: only its own upload,
    /// with every image whole, a JPEG and within that model's fit, is held for its run.
    pub(in crate::runtime) fn submit(
        &mut self,
        turn: u32,
        kind: ConnectionKind,
        now: Instant,
    ) -> Result<(), NoImage> {
        let (open, busy) = self.closing(turn, now);
        if !self.on() {
            return Err(NoImage::Dormant);
        }
        if self.stopped(turn) {
            return Err(NoImage::Stopped);
        }
        if busy {
            return Err(NoImage::Busy);
        }
        let upload = open
            .filter(|upload| upload.turn == turn)
            .filter(|upload| upload.images.iter().all(|image| image.left() == 0))
            .ok_or(NoImage::Missing)?;
        let sizes = (upload.images.iter())
            .map(|image| image.checked(kind))
            .collect::<Result<_, _>>()?;
        self.slot = Slot::Ready(upload, sizes);
        Ok(())
    }

    /// Turn `turn`'s held images, for its run; nothing for any other turn.
    fn take(&mut self, turn: u32) -> Option<Vec<Jpeg>> {
        match std::mem::take(&mut self.slot) {
            Slot::Ready(upload, sizes) if upload.turn == turn => Some(
                (upload.images.into_iter().zip(sizes))
                    .map(|(image, size)| image.into_jpeg(size))
                    .collect(),
            ),
            held => {
                self.slot = held;
                None
            }
        }
    }

    /// Drops turn `turn`'s held images, which zeroes them; another turn's stay.
    fn release(&mut self, turn: u32) {
        if matches!(&self.slot, Slot::Ready(upload, _) if upload.turn == turn) {
            self.slot = Slot::Empty;
        }
    }

    /// The turn whose images are held for its run, for tests.
    #[cfg(test)]
    pub(in crate::runtime) fn holds(&self) -> Option<u32> {
        match &self.slot {
            Slot::Ready(upload, _) => Some(upload.turn),
            Slot::Empty | Slot::Open(_) => None,
        }
    }
}

/// The pair's attached images, shared by its data reader and the core, and locked only between
/// awaits.
#[derive(Clone, Debug, Default)]
pub(in crate::runtime) struct Shared(Arc<Mutex<Uploads>>);

impl Shared {
    pub(in crate::runtime) fn lock(&self) -> MutexGuard<'_, Uploads> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A slot that takes attached images whatever `ATTACH_IMAGES` says.
    #[cfg(test)]
    pub(in crate::runtime) fn switched_on() -> Self {
        let shared = Self::default();
        shared.lock().on = Some(true);
        shared
    }
}

impl Brain {
    /// Takes attached turn `attached` in its place: its checks, then its thread's read, behind
    /// which later turns wait. What the core then handles, if anything yet.
    pub(in crate::runtime) fn attached_turn(
        &mut self,
        attached: AttachedTurn,
        link: &mut Link<'_, '_>,
    ) -> Result<Option<Input>, Full> {
        if let Err(no) = self.attached_checks(&attached) {
            return Ok(Some(self.attached_refused(&attached, no)));
        }
        let key = TypedKey {
            epoch: self.epoch,
            turn: attached.turn,
        };
        let Some(op) =
            self.coordinator
                .prepare_typed(key, attached.thread, self.snapshot(Origin::Kumo))
        else {
            return Ok(Some(self.attached_refused(&attached, NoImage::NotRead)));
        };
        self.holds.attached = Some(Box::new((key, attached)));
        self.apply(vec![Effect::Store(op)], Some(link))
            .map_err(|_| Full)?;
        Ok(None)
    }

    /// Whether turn `key`'s read is an attached turn's.
    pub(in crate::runtime) fn reads_attached(&self, key: TypedKey) -> bool {
        self.holds
            .attached
            .as_ref()
            .is_some_and(|pending| pending.0 == key)
    }

    /// Takes attached turn `key`'s read: its recipient, then its images for the run. What the core
    /// then handles: the picture, or the turn's refusal.
    pub(in crate::runtime) fn attached_prepared(
        &mut self,
        key: TypedKey,
        result: Result<TypedSnapshot, ()>,
    ) -> Option<Input> {
        let (_, attached) = *self.holds.attached.take_if(|pending| pending.0 == key)?;
        // A stop meanwhile wins over whatever the read says.
        let picked = if self.holds.uploads.lock().stopped(attached.turn) {
            Err(NoImage::Stopped)
        } else {
            result.map_err(|()| NoImage::NotRead).and_then(|snapshot| {
                let recipient = self.attached_recipient(&attached, &snapshot)?;
                let images = self.holds.uploads.lock().take(attached.turn);
                Ok((snapshot, recipient, images.ok_or(NoImage::Stopped)?))
            })
        };
        Some(match picked {
            Ok((snapshot, recipient, images)) => {
                tracing::info!("attached turn admitted");
                Input::TypedPicture(Box::new(TypedPicture {
                    snapshot,
                    text: attached.text,
                    screen: Screen::Images(images),
                    recipient,
                    picked: Picked::File,
                    sent_on: attached.sent_on.then_some(attached.to),
                }))
            }
            Err(no) => self.attached_refused(&attached, no),
        })
    }

    /// The checks before the read: a stop, then the words, which both refuse with no reason, then
    /// the image whole.
    fn attached_checks(&self, attached: &AttachedTurn) -> Result<(), NoImage> {
        if self.holds.uploads.lock().stopped(attached.turn) {
            return Err(NoImage::Stopped);
        }
        if attached.text.trim().is_empty() {
            return Err(NoImage::Blank);
        }
        attached.image
    }

    /// After the read: the read choice exactly the recipient the shell showed, that model taking
    /// images on its route, and its sign-in.
    fn attached_recipient(
        &self,
        attached: &AttachedTurn,
        snapshot: &TypedSnapshot,
    ) -> Result<PictureRecipient, NoImage> {
        let choice = snapshot
            .defaults
            .choice
            .as_ref()
            .filter(|choice| {
                choice.connection == attached.to.connection && choice.model == attached.to.slug
            })
            .ok_or(NoImage::ModelChanged)?;
        if !self
            .coordinator
            .takes_pictures(choice.connection, &choice.model)
        {
            return Err(NoImage::ModelCantSee);
        }
        self.coordinator
            .typed_recipient(snapshot)
            .ok_or(NoImage::NotRead)
    }

    /// Ends `attached`'s admission with `no`: its image is zeroed, and the core refuses it in
    /// its place with `no`'s reason.
    fn attached_refused(&mut self, attached: &AttachedTurn, no: NoImage) -> Input {
        self.holds.uploads.lock().release(attached.turn);
        tracing::info!(refused = ?no, "attached turn");
        Input::TypedRefused {
            turn: attached.turn,
            thread: attached.thread,
            reason: no.reason(),
        }
    }

    /// Takes an image frame in its place, as the data reader does.
    #[cfg(test)]
    pub(in crate::runtime) fn image_frame(
        &mut self,
        frame: ImageFrame,
    ) -> Result<(), crate::runtime::Ended> {
        self.holds
            .uploads
            .lock()
            .frame(frame, Instant::now())
            .map_err(crate::runtime::Ended::Broken)
    }
}

#[cfg(test)]
#[path = "attached_tests.rs"]
mod tests;

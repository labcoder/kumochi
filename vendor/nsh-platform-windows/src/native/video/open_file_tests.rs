// Added for Kumochi: playing one open file (docs/development/shell-nsh.md).
use std::{
    cell::UnsafeCell,
    fs::File,
    net::TcpListener,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0},
        Media::MediaFoundation::{
            IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MF_E_CANNOT_CREATE_SINK,
            MF_E_DRM_UNSUPPORTED, MF_MEDIA_ENGINE_EVENT_ERROR,
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
        },
        Storage::FileSystem::FILE_FLAG_OVERLAPPED,
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, STATFLAG_NONAME, STREAM_SEEK},
            IO::{CancelIoEx, DeviceIoControl, OVERLAPPED},
            Threading::{CreateEventW, INFINITE, WaitForSingleObject},
        },
    },
    core::AsImpl,
};

use super::*;
use crate::native::video::{engine, mf};

/// A second of ffmpeg's test pattern, 64 by 64, H.264, its `moov` after its `mdat`.
const CLIP: &[u8] = include_bytes!("clip.mp4");

/// A clip in a folder of this test's own.
struct Scratch(PathBuf);

impl Scratch {
    fn new(bytes: &[u8]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("nsh-open-file-{}-{next}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("clip.mp4");
        std::fs::write(&path, bytes).unwrap();
        Scratch(path)
    }

    fn open(&self) -> VideoFile {
        VideoFile::mp4(File::open(&self.0).unwrap())
            .unwrap()
            .expect("an MP4")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).ok();
    }
}

fn stream(bytes: &[u8]) -> (Scratch, IStream) {
    let scratch = Scratch::new(bytes);
    let stream = FileStream {
        file: scratch.open(),
        at: Mutex::new(0),
        open: Arc::new(AtomicBool::new(true)),
    };
    (scratch, stream.into())
}

fn read(stream: &IStream, want: u32) -> (HRESULT, Vec<u8>) {
    // Never initialized, as COM lets a caller leave it.
    let (mut buf, mut got) = (Vec::<u8>::with_capacity(want as usize), 0);
    // SAFETY: a live stream and a buffer of `want` bytes.
    let result = unsafe { stream.Read(buf.as_mut_ptr().cast(), want, Some(&mut got)) };
    assert!(got <= want);
    // SAFETY: the stream wrote the `got` bytes it reports, and `buf` has room for them.
    unsafe { buf.set_len(got as usize) };
    (result, buf)
}

fn seek(stream: &IStream, by: i64, origin: STREAM_SEEK) -> std::result::Result<u64, HRESULT> {
    let mut now = 0;
    // SAFETY: a live stream and an output pointer to a local.
    unsafe { stream.Seek(by, origin, Some(&mut now)) }
        .map(|()| now)
        .map_err(|error| error.code())
}

#[test]
fn the_stream_reads_the_open_file_and_stops_at_its_end() {
    let (_file, stream) = stream(b"\0\0\0\x08ftyp0123");
    assert_eq!(read(&stream, 8), (S_OK, b"\0\0\0\x08ftyp".to_vec()));
    assert_eq!(read(&stream, 0), (S_OK, vec![]));
    assert_eq!(read(&stream, 4), (S_OK, b"0123".to_vec()));
    assert_eq!(read(&stream, 1), (S_FALSE, vec![]));
    assert_eq!(seek(&stream, -3, STREAM_SEEK_END), Ok(9));
    assert_eq!(read(&stream, 4), (S_FALSE, b"123".to_vec()));
    assert_eq!(seek(&stream, -4, STREAM_SEEK_CUR), Ok(8));
    assert_eq!(seek(&stream, 13, STREAM_SEEK_SET), Ok(13));
    assert_eq!(read(&stream, 1), (S_FALSE, vec![]));
    assert_eq!(
        seek(&stream, -1, STREAM_SEEK_SET),
        Err(STG_E_INVALIDFUNCTION)
    );
    assert_eq!(seek(&stream, 0, STREAM_SEEK_CUR), Ok(13));
}

#[test]
fn the_stream_gives_its_length_and_no_name_and_takes_no_write() {
    let (_file, stream) = stream(b"\0\0\0\x08ftyp0123");
    let mut stat = STATSTG::default();
    // SAFETY: a call on a live stream with a pointer to a local.
    unsafe { stream.Stat(&mut stat, STATFLAG_NONAME) }.unwrap();
    assert_eq!((stat.cbSize, stat.pwcsName.is_null()), (12, true));
    // SAFETY: a call on a live stream with one byte to read.
    let written = unsafe { stream.Write([0u8; 1].as_ptr().cast(), 1, None) };
    assert_eq!(written, STG_E_ACCESSDENIED);
    // SAFETY: a call on a live stream.
    let resized = unsafe { stream.SetSize(0) }.map_err(|error| error.code());
    assert_eq!(resized, Err(STG_E_ACCESSDENIED));
}

#[implement(IMFMediaEngineNotify)]
struct Report(mpsc::Sender<i32>);

impl IMFMediaEngineNotify_Impl for Report_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> Result<()> {
        self.0.send(event as i32).ok();
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    ShowedAFrame,
    PlaysASound,
    /// With the engine's error and what lies behind it.
    Failed(u16, HRESULT),
    Nothing,
}

/// What an engine with `source`'s reader, if any, makes of what `load` gives it, within five
/// seconds of being asked to play.
fn play(source: Option<&Source>, load: impl FnOnce(&IMFMediaEngine)) -> Outcome {
    let (sent, events) = mpsc::channel();
    let reader = source.map(|source| &source.reader);
    let engine = engine(started(), None, &Report(sent).into(), reader).expect("a media engine");
    load(&engine);
    // SAFETY: a call on a live engine.
    unsafe { engine.SetMuted(true) }.unwrap();
    // SAFETY: as above.
    unsafe { engine.Play() }.ok();
    let until = Instant::now() + Duration::from_secs(5);
    let outcome = loop {
        let left = until.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(event) if event == MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY.0 => {
                break Outcome::ShowedAFrame;
            }
            // SAFETY: as above.
            Ok(event)
                if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0
                    && !unsafe { engine.HasVideo() }.as_bool() =>
            {
                break Outcome::PlaysASound;
            }
            Ok(event) if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 => {
                // SAFETY: as above.
                let error = unsafe { engine.GetError() }.unwrap();
                // SAFETY: a call on the error just made.
                let kind = unsafe { error.GetErrorCode() };
                // SAFETY: as above.
                let cause = unsafe { error.GetExtendedErrorCode() };
                let cause = cause.err().map_or(S_OK, |error| error.code());
                break Outcome::Failed(kind, cause);
            }
            Ok(_) => {}
            Err(_) => break Outcome::Nothing,
        }
    };
    // SAFETY: as above; the engine is not used afterwards.
    unsafe { engine.Shutdown() }.unwrap();
    outcome
}

/// COM for this test's thread, balanced by the process's exit, and Media Foundation.
fn started() -> Mf {
    // SAFETY: a plain call, repeated by the same thread at most.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .unwrap();
    mf::get().expect("Media Foundation")
}

/// What comes of `file`, and whether the MP4 reader took it.
fn play_file(file: &VideoFile) -> (Outcome, bool) {
    let source = Source::new(started(), file).unwrap();
    let outcome = play(Some(&source), |engine| source.load(engine).unwrap());
    // SAFETY: `Source::new` made the reader from this type.
    let reader = unsafe { AsImpl::<Mp4Reader>::as_impl(&source.reader) };
    (outcome, reader.open.load(Ordering::SeqCst))
}

/// A server on this machine that counts who connects and answers nobody.
fn server() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/clip.mp4", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    std::thread::spawn(move || {
        for _ in listener.incoming() {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    (address, calls)
}

/// A batch oplock on a file: Windows ends it when anyone else opens the file, and they wait until
/// it is dropped.
struct Oplock {
    file: File,
    /// Set when the request ends.
    ended: OwnedHandle,
    /// Windows writes to it until the request ends.
    request: Box<UnsafeCell<OVERLAPPED>>,
}

impl Oplock {
    fn new(path: &Path) -> Self {
        const FSCTL_REQUEST_BATCH_OPLOCK: u32 = 0x9_0008;
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let file = File::options()
                .read(true)
                .custom_flags(FILE_FLAG_OVERLAPPED.0)
                .open(path)
                .unwrap();
            // SAFETY: no pointers but a null name.
            let ended = unsafe { CreateEventW(None, true, false, None) }.unwrap();
            // SAFETY: the event just made, which nothing else owns.
            let ended = unsafe { OwnedHandle::from_raw_handle(ended.0) };
            let request = Box::new(UnsafeCell::new(OVERLAPPED {
                hEvent: HANDLE(ended.as_raw_handle()),
                ..Default::default()
            }));
            // SAFETY: a live overlapped handle; `drop` keeps the request until Windows is done
            // with it.
            let asked = unsafe {
                DeviceIoControl(
                    HANDLE(file.as_raw_handle()),
                    FSCTL_REQUEST_BATCH_OPLOCK,
                    None,
                    0,
                    None,
                    0,
                    None,
                    Some(request.get()),
                )
            };
            let refused = asked.map_err(|error| error.code());
            if refused == Err(ERROR_IO_PENDING.to_hresult()) {
                return Oplock {
                    file,
                    ended,
                    request,
                };
            }
            // A virus scanner may still have the new file open.
            assert!(Instant::now() < until, "no oplock: {refused:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Whether the request ends within `wait` milliseconds.
    fn ends(&self, wait: u32) -> bool {
        // SAFETY: a live event.
        unsafe { WaitForSingleObject(HANDLE(self.ended.as_raw_handle()), wait) == WAIT_OBJECT_0 }
    }
}

impl Drop for Oplock {
    fn drop(&mut self) {
        let file = HANDLE(self.file.as_raw_handle());
        // SAFETY: a live handle and its request; one that ended already is an error to ignore.
        unsafe { CancelIoEx(file, Some(self.request.get())) }.ok();
        assert!(self.ends(INFINITE), "Windows is done with the request");
    }
}

/// Sees anyone open a file to read it, this process included.
struct Watch {
    opened: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    fn new(path: &Path) -> Self {
        let (opened, done) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (seen, stop, path) = (opened.clone(), done.clone(), path.to_owned());
        let (sent, ready) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let oplock = Oplock::new(&path);
            sent.send(()).unwrap();
            while !stop.load(Ordering::SeqCst) {
                if oplock.ends(5) {
                    seen.store(true, Ordering::SeqCst);
                    break;
                }
            }
        });
        ready.recv().expect("an oplock");
        Watch {
            opened,
            done,
            thread: Some(thread),
        }
    }

    fn opened(&self) -> bool {
        self.opened.load(Ordering::SeqCst)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        self.thread.take().map(|thread| thread.join().ok());
    }
}

fn boxed(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let len = u32::try_from(body.len() + 8).unwrap();
    [&len.to_be_bytes()[..], kind, &body].concat()
}

/// Where the last box of `kind` starts: `ftyp` names `avc1` too, and `moov` comes last.
fn find(clip: &[u8], kind: &[u8; 4]) -> usize {
    let at = clip.windows(4).rposition(|name| name == kind);
    at.expect("the box") - 4
}

fn size(clip: &[u8], at: usize) -> usize {
    u32::from_be_bytes(clip[at..at + 4].try_into().unwrap()) as usize
}

/// `clip` with its box `kind` replaced by `new`, and the boxes around it, `parents`, resized.
fn replace(mut clip: Vec<u8>, parents: &[&[u8; 4]], kind: &[u8; 4], new: &[u8]) -> Vec<u8> {
    let at = find(&clip, kind);
    let old = size(&clip, at);
    for parent in parents {
        let start = find(&clip, parent);
        let len = u32::try_from(size(&clip, start) + new.len() - old).unwrap();
        clip[start..start + 4].copy_from_slice(&len.to_be_bytes());
    }
    clip.splice(at..at + old, new.iter().copied());
    clip
}

/// The clip with no picture data of its own, saying it is at `location`, at the same offsets.
fn elsewhere(location: &str) -> Vec<u8> {
    let mut clip = CLIP.to_vec();
    let data = find(&clip, b"mdat");
    let end = data + size(&clip, data);
    clip[data + 8..end].fill(0);
    located(clip, 0, location)
}

/// `clip` with `location` as where its pictures are, or, with the flag 1, in this file after all.
fn located(clip: Vec<u8>, flag: u8, location: &str) -> Vec<u8> {
    let entry = boxed(b"url ", &[&[0, 0, 0, flag], location.as_bytes(), &[0]]);
    let table = boxed(b"dref", &[&[0, 0, 0, 0, 0, 0, 0, 1], &entry]);
    let parents = [b"moov", b"trak", b"mdia", b"minf", b"dinf"];
    replace(clip, &parents, b"dref", &table)
}

/// A QuickTime reference movie: the address of another movie, and no tracks unless `tracks_too`.
fn reference_movie(location: &str, tracks_too: bool) -> Vec<u8> {
    let len = u32::try_from(location.len() + 1).unwrap().to_be_bytes();
    let reference = boxed(
        b"rdrf",
        &[&[0; 4], b"url ", &len, location.as_bytes(), &[0]],
    );
    let references = boxed(b"rmra", &[&boxed(b"rmda", &[&reference])]);
    let at = find(CLIP, b"moov");
    let tracks = &CLIP[at + 8..at + size(CLIP, at)];
    let movie = boxed(
        b"moov",
        &[if tracks_too { tracks } else { &[] }, &references],
    );
    replace(CLIP.to_vec(), &[], b"moov", &movie)
}

/// The clip with a PlayReady header that asks for its license at `location`, and its track marked
/// as `encrypted` or left as it was.
fn licensed(location: &str, encrypted: bool) -> Vec<u8> {
    const PLAYREADY: [u8; 16] = [
        0x9A, 0x04, 0xF0, 0x79, 0x98, 0x40, 0x42, 0x86, 0xAB, 0x92, 0xE6, 0x5B, 0xE0, 0x88, 0x5F,
        0x95,
    ];
    let header: Vec<u8> = format!(
        "<WRMHEADER xmlns=\"http://schemas.microsoft.com/DRM/2007/03/PlayReadyHeader\" \
         version=\"4.0.0.0\"><DATA><PROTECTINFO><KEYLEN>16</KEYLEN><ALGID>AESCTR</ALGID>\
         </PROTECTINFO><KID>AQEBAQEBAQEBAQEBAQEBAQ==</KID><LA_URL>{location}</LA_URL></DATA>\
         </WRMHEADER>"
    )
    .encode_utf16()
    .flat_map(u16::to_le_bytes)
    .collect();
    let len = u16::try_from(header.len()).unwrap();
    let object = [
        &(u32::from(len) + 10).to_le_bytes()[..],
        &1u16.to_le_bytes(),
        &1u16.to_le_bytes(),
        &len.to_le_bytes(),
        &header,
    ]
    .concat();
    let object_len = u32::try_from(object.len()).unwrap().to_be_bytes();

    let clip = CLIP.to_vec();
    let at = find(&clip, b"avc1");
    let entry = &clip[at + 8..at + size(&clip, at)];
    let key = [&[0, 0, 0, 0, 0, 0, 1, 8][..], &[1; 16]].concat();
    let protection = boxed(
        b"sinf",
        &[
            &boxed(b"frma", &[b"avc1"]),
            &boxed(b"schm", &[&[0; 4], b"cenc", &[0, 1, 0, 0]]),
            &boxed(b"schi", &[&boxed(b"tenc", &[&key])]),
        ],
    );
    let entry = boxed(b"encv", &[entry, &protection]);
    let parents = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd"];
    let clip = if encrypted {
        replace(clip, &parents, b"avc1", &entry)
    } else {
        clip
    };

    let details = find(&clip, b"udta");
    let details = &clip[details..details + size(&clip, details)];
    let system = boxed(b"pssh", &[&[0; 4], &PLAYREADY, &object_len, &object]);
    let both = [details, &system].concat();
    replace(clip.clone(), &[b"moov"], b"udta", &both)
}

#[test]
#[ignore = "needs Media Foundation, which Windows Server and N editions lack: cargo test -p nsh-platform-windows --lib -- --ignored --test-threads 1 open_file"]
fn an_open_file_plays_after_its_name_is_gone() {
    let clip = Scratch::new(CLIP);
    let file = clip.open();
    let moved = clip.0.with_extension("moved");
    std::fs::rename(&clip.0, &moved).unwrap();
    assert_eq!(play_file(&file), (Outcome::ShowedAFrame, true));
}

/// A file that starts as an MP4 when it is opened, and then holds `now`.
fn turned_into(now: &[u8]) -> (Scratch, VideoFile) {
    let scratch = Scratch::new(&boxed(b"ftyp", &[&vec![0; now.len() - 8]]));
    let file = scratch.open();
    std::fs::write(&scratch.0, now).unwrap();
    (scratch, file)
}

#[test]
#[ignore = "needs Media Foundation, which Windows Server and N editions lack: cargo test -p nsh-platform-windows --lib -- --ignored --test-threads 1 open_file"]
fn only_the_mp4_reader_gets_a_file() {
    let (address, calls) = server();
    let broadcast = format!("[Address]\r\nNSC Format Version=3.0\r\nUnicast URL={address}\r\n");
    // Two hundred samples of silence.
    let mut sound = b"RIFF\xB4\x01\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1F\0\0\x80\x3E\0\0\x02\0\x10\0data\x90\x01\0\0".to_vec();
    sound.resize(sound.len() + 400, 0);

    let (_scratch, file) = turned_into(&sound);
    let bytes = bytes(started(), &file, Arc::new(AtomicBool::new(true))).unwrap();
    let left_alone = play(None, |engine| give(engine, &bytes).unwrap());
    println!("control, a sound and the engine left alone: {left_alone:?}");
    // Another reader took it either way: a machine without a sound device fails only after that.
    let no_output = Outcome::Failed(4, MF_E_CANNOT_CREATE_SINK);
    assert!([Outcome::PlaysASound, no_output].contains(&left_alone));

    // The engine still tries its other readers, and the stream refuses them.
    let refused = (Outcome::Failed(4, STG_E_ACCESSDENIED), false);
    for (what, now) in [
        ("a sound", &sound[..]),
        (
            "captions",
            b"<SAMI><BODY><SYNC Start=0><P>x</P></SYNC></BODY></SAMI>",
        ),
        ("a broadcast's address", broadcast.as_bytes()),
        (
            "noise behind an MP4's head",
            b"\0\0\0\x08ftypZZZZZZZZZZZZZZZZZZZZZZZZ",
        ),
    ] {
        let (_scratch, file) = turned_into(now);
        let outcome = play_file(&file);
        println!("{what}: {outcome:?}");
        assert_eq!(outcome, refused, "{what}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
#[ignore = "needs Media Foundation, which Windows Server and N editions lack: cargo test -p nsh-platform-windows --lib -- --ignored --test-threads 1 open_file"]
fn no_mp4_makes_windows_open_another_file_or_address() {
    let other = Scratch::new(CLIP);
    let path = other.0.to_str().unwrap();
    let url = format!("file:///{}", path.replace('\\', "/"));
    let (address, calls) = server();
    let visits = || calls.load(Ordering::SeqCst);

    // The same engine, told to open the address and then the file: both are seen.
    let open = |source: &str| {
        play(None, |engine| {
            // SAFETY: a call on a live engine.
            unsafe { engine.SetSource(&BSTR::from(source)) }.unwrap();
        })
    };
    let watch = Watch::new(&other.0);
    let outcome = open(&address);
    println!("control, the address: {outcome:?}, {} visits", visits());
    assert_ne!(visits(), 0, "the server sees a visitor");
    assert!(!watch.opened(), "nobody opens the file unasked");
    let before = visits();
    let outcome = open(&url);
    println!("control, the file: {outcome:?}, opened: {}", watch.opened());
    assert_eq!((outcome, watch.opened()), (Outcome::ShowedAFrame, true));
    assert_eq!(visits(), before, "the file sends nobody to the server");
    drop(watch);

    // The rewritten boxes still make an MP4 Windows plays, when its own pictures are left to it.
    for (what, bytes) in [
        ("a data reference", located(CLIP.to_vec(), 1, &address)),
        ("a reference movie", reference_movie(&address, true)),
        ("a license", licensed(&address, false)),
    ] {
        let before = visits();
        let outcome = play_file(&Scratch::new(&bytes).open());
        println!("control, {what} beside its pictures: {outcome:?}");
        assert_eq!(outcome, (Outcome::ShowedAFrame, true), "{what}");
        assert_eq!(visits(), before, "{what}");
    }

    // The MP4 reader refuses the first five, and the stream refuses the readers after it. It takes
    // the encrypted clip, which Windows says it can't unlock.
    let refused = STG_E_ACCESSDENIED;
    let mut followed = Vec::new();
    for (what, bytes, cause) in [
        ("pictures at an address", elsewhere(&address), refused),
        ("pictures in another file, by URL", elsewhere(&url), refused),
        (
            "pictures in another file, by path",
            elsewhere(path),
            refused,
        ),
        (
            "a reference movie to an address",
            reference_movie(&address, false),
            refused,
        ),
        (
            "a reference movie to a file",
            reference_movie(&url, false),
            refused,
        ),
        (
            "a license at an address",
            licensed(&address, true),
            MF_E_DRM_UNSUPPORTED,
        ),
    ] {
        let file = Scratch::new(&bytes);
        let watch = Watch::new(&other.0);
        let before = visits();
        let (outcome, taken) = play_file(&file.open());
        // A visit could still be on its way when the engine gives up.
        std::thread::sleep(Duration::from_secs(1));
        let (visits, opened) = (visits() - before, watch.opened());
        println!("{what}: {outcome:?}, taken: {taken}, {visits} visits, opened: {opened}");
        if outcome == Outcome::ShowedAFrame || visits != 0 || opened {
            followed.push(what);
        }
        let expected = (Outcome::Failed(4, cause), cause == MF_E_DRM_UNSUPPORTED);
        assert_eq!((outcome, taken), expected, "{what}");
    }
    assert_eq!(followed, [""; 0], "Windows left the file");
}

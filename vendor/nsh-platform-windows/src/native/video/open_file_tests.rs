// Added for Kumochi: playing one open file (docs/development/shell-nsh.md).
use std::{
    fs::File,
    net::TcpListener,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use windows::Win32::{
    Media::MediaFoundation::{
        IMFMediaEngineNotify, IMFMediaEngineNotify_Impl, MF_MEDIA_ENGINE_EVENT_ERROR,
        MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY,
    },
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, STATFLAG_NONAME, STREAM_SEEK},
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
    };
    (scratch, stream.into())
}

fn read(stream: &IStream, want: u32) -> (HRESULT, Vec<u8>) {
    let (mut buf, mut got) = (vec![0u8; want as usize], 0);
    // SAFETY: a live stream and a buffer of `want` bytes.
    let result = unsafe { stream.Read(buf.as_mut_ptr().cast(), want, Some(&mut got)) };
    buf.truncate(got as usize);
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
    // SAFETY: calls on a live stream with pointers to locals.
    unsafe {
        stream.Stat(&mut stat, STATFLAG_NONAME).unwrap();
        assert_eq!((stat.cbSize, stat.pwcsName.is_null()), (12, true));
        assert_eq!(
            stream.Write([0u8; 1].as_ptr().cast(), 1, None),
            STG_E_ACCESSDENIED
        );
        assert_eq!(
            stream.SetSize(0).map_err(|error| error.code()),
            Err(STG_E_ACCESSDENIED)
        );
    }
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
    Failed,
    Nothing,
}

/// What an engine makes of what `load` gives it, within five seconds of being asked to play.
fn play(load: impl FnOnce(Mf, &IMFMediaEngine)) -> Outcome {
    // SAFETY: COM for this test's thread; balanced by the process's exit.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .unwrap();
    let (sent, events) = mpsc::channel();
    let mf = mf::get().expect("Media Foundation");
    let engine = engine(mf, None, &Report(sent).into()).expect("a media engine");
    load(mf, &engine);
    // SAFETY: calls on a live engine; it is not used after `Shutdown`.
    unsafe {
        engine.SetMuted(true).unwrap();
        engine.Play().ok();
    }
    let until = Instant::now() + Duration::from_secs(5);
    let outcome = loop {
        let left = until.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(event) if event == MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY.0 => {
                break Outcome::ShowedAFrame;
            }
            Ok(event) if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 => break Outcome::Failed,
            Ok(_) => {}
            Err(_) => break Outcome::Nothing,
        }
    };
    // SAFETY: as above.
    unsafe { engine.Shutdown().unwrap() };
    outcome
}

fn play_file(file: &VideoFile) -> Outcome {
    play(|mf, engine| load(mf, engine, file).unwrap())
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

/// Win32's `OVERLAPPED`: its first word is `PENDING` until the request ends.
#[repr(C)]
struct Request {
    status: AtomicUsize,
    rest: [usize; 3],
}

const PENDING: usize = 0x103;

/// Sees anyone open a file to read it, this process included.
struct Watch {
    opened: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    /// Asks for a batch oplock, which ends when someone else opens the file: they wait until this
    /// handle is closed.
    fn new(path: &Path) -> Self {
        windows::core::link!("kernel32.dll" "system" fn DeviceIoControl(
            file: *mut c_void, code: u32, input: *const c_void, input_len: u32,
            output: *mut c_void, output_len: u32, returned: *mut u32, request: *mut c_void
        ) -> i32);
        const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
        const FSCTL_REQUEST_BATCH_OPLOCK: u32 = 0x9_0008;
        const ERROR_IO_PENDING: i32 = 997;
        let until = Instant::now() + Duration::from_secs(10);
        let (file, request) = loop {
            let file = File::options()
                .read(true)
                .custom_flags(FILE_FLAG_OVERLAPPED)
                .open(path)
                .unwrap();
            // Windows writes to it when the request ends, so it is never freed.
            let request: &'static Request = Box::leak(Box::new(Request {
                status: AtomicUsize::new(0),
                rest: [0; 3],
            }));
            // SAFETY: a live overlapped handle, and a request that lives for the whole process.
            let ended = unsafe {
                DeviceIoControl(
                    file.as_raw_handle(),
                    FSCTL_REQUEST_BATCH_OPLOCK,
                    std::ptr::null(),
                    0,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::from_ref(request).cast_mut().cast(),
                )
            };
            let error = std::io::Error::last_os_error();
            if ended == 0 && error.raw_os_error() == Some(ERROR_IO_PENDING) {
                break (file, request);
            }
            // A virus scanner may still have the new file open.
            assert!(Instant::now() < until, "no oplock: {error}");
            std::thread::sleep(Duration::from_millis(50));
        };
        let (opened, done) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (seen, ended) = (opened.clone(), done.clone());
        let thread = std::thread::spawn(move || {
            while !ended.load(Ordering::SeqCst) {
                if request.status.load(Ordering::SeqCst) != PENDING {
                    seen.store(true, Ordering::SeqCst);
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            drop(file);
        });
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

/// A QuickTime reference movie: no tracks, only the address of another movie.
fn reference_movie(location: &str) -> Vec<u8> {
    let len = u32::try_from(location.len() + 1).unwrap().to_be_bytes();
    let reference = boxed(
        b"rdrf",
        &[&[0; 4], b"url ", &len, location.as_bytes(), &[0]],
    );
    let movie = boxed(
        b"moov",
        &[&boxed(b"rmra", &[&boxed(b"rmda", &[&reference])])],
    );
    replace(CLIP.to_vec(), &[], b"moov", &movie)
}

/// The clip marked as encrypted, with a PlayReady header that asks for its license at `location`.
fn licensed(location: &str) -> Vec<u8> {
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
    let encrypted = boxed(b"encv", &[entry, &protection]);
    let parents = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd"];
    let clip = replace(clip, &parents, b"avc1", &encrypted);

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
    let outcome = play_file(&file);
    assert_eq!(outcome, Outcome::ShowedAFrame);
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
        play(|_, engine| {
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

    // The rewritten boxes still make an MP4 Windows plays, when they say the pictures are inside.
    let inside = Scratch::new(&located(CLIP.to_vec(), 1, &address));
    let outcome = play_file(&inside.open());
    println!("control, rewritten but whole: {outcome:?}");
    assert_eq!(outcome, Outcome::ShowedAFrame);

    let mut followed = Vec::new();
    for (what, bytes) in [
        ("pictures at an address", elsewhere(&address)),
        ("pictures in another file, by URL", elsewhere(&url)),
        ("pictures in another file, by path", elsewhere(path)),
        ("a reference movie to an address", reference_movie(&address)),
        ("a reference movie to a file", reference_movie(&url)),
        ("a license at an address", licensed(&address)),
    ] {
        let file = Scratch::new(&bytes);
        let watch = Watch::new(&other.0);
        let before = visits();
        let outcome = play_file(&file.open());
        // A visit could still be on its way when the engine gives up.
        std::thread::sleep(Duration::from_secs(1));
        let (visits, opened) = (visits() - before, watch.opened());
        println!("{what}: {outcome:?}, {visits} visits, opened: {opened}");
        if outcome == Outcome::ShowedAFrame || visits != 0 || opened {
            followed.push(what);
        }
    }
    assert_eq!(followed, [""; 0], "Windows left the file");
}

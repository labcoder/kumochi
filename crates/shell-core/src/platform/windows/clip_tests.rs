use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use super::{LOCAL, VERBATIM, hold_folders, in_place, open, stands_for};
use crate::attach::Unread;
use crate::platform::windows::picked::tests::Synced;
use crate::scratch;

/// `dir` as [`crate::clip`] writes a path: canonical, so it is verbatim and has its long names.
fn root(dir: &Path) -> PathBuf {
    dir.canonicalize().expect("a folder")
}

/// `path` without its verbatim start, which a junction's target can't have.
fn plain(path: &Path) -> &str {
    let plain = path.to_str().and_then(|path| path.strip_prefix(VERBATIM));
    plain.expect("a verbatim path")
}

fn mp4_provider() -> windows::core::HSTRING {
    use windows::Win32::System::Registry::{
        HKEY_CLASSES_ROOT, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows::Win32::UI::Shell::{
        ASSOCF_NONE, ASSOCSTR_SHELLEXTENSION, AssocQueryStringW, IThumbnailProvider,
    };
    use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

    let iid = HSTRING::from(format!("{{{:?}}}", IThumbnailProvider::IID));
    let mut class = [0_u16; 64];
    let mut units = u32::try_from(class.len()).unwrap();
    // SAFETY: the inputs are terminated and `units` counts writable UTF-16 units.
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_SHELLEXTENSION,
            w!(".mp4"),
            &iid,
            Some(PWSTR(class.as_mut_ptr())),
            &raw mut units,
        )
    }
    .ok()
    .expect("an associated MP4 thumbnail provider");
    let clsid = String::from_utf16(&class[..usize::try_from(units).unwrap() - 1]).unwrap();
    let key = HSTRING::from(format!(r"CLSID\{clsid}\InprocServer32"));
    let mut value = [0_u16; 1024];
    let mut bytes = u32::try_from(size_of_val(&value)).unwrap();
    // SAFETY: the subkey is terminated; the writable buffer holds `bytes` bytes.
    unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            &key,
            PCWSTR::null(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&raw mut bytes),
        )
    }
    .ok()
    .expect("a registered thumbnail DLL");
    let name = String::from_utf16(&value[..usize::try_from(bytes).unwrap() / 2 - 1]).unwrap();
    HSTRING::from(Path::new(name.trim_matches('"')).file_name().unwrap())
}

#[test]
#[ignore = "Windows MP4 thumbnail provider and ffmpeg: cargo test -p kumochi-shell-core hd_mp4_preview -- --ignored"]
fn hd_mp4_preview_scales_the_color_bars_without_loading_the_provider() {
    use std::time::{Duration, Instant};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    let dir = scratch::dir("hd-clip");
    let path = root(&dir).join("bars.mp4");
    let mut command = std::process::Command::new("ffmpeg");
    command
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "smptebars=size=1920x1080:rate=5:duration=2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(plain(&path));
    let child = super::super::process::spawn_locked(&mut command).expect("ffmpeg on PATH");
    let status = kumochi_process::ended_within(child, Duration::from_secs(30)).unwrap();
    assert_eq!(status, Some(0));
    let clip = crate::clip::ClipPath::in_message(plain(&path)).unwrap();
    let _com = super::Apartment::join().unwrap();
    let provider = mp4_provider();
    // SAFETY: a terminated module name; the borrowed handle is only tested for presence.
    let loaded = || unsafe { GetModuleHandleW(&provider) }.is_ok();
    assert!(!loaded(), "run this test alone with the provider unloaded");
    let preview = clip.prepare_preview().expect("a checked local MP4");
    let start = Instant::now();
    let result = preview(Duration::from_secs(1));
    let elapsed = start.elapsed();
    assert!(!loaded(), "the MP4 thumbnail handler loaded in the caller");
    let ([w, h], pixels) = result.expect("a picture");
    assert!(elapsed < Duration::from_secs(1), "{w}x{h} took {elapsed:?}");
    assert!((1..=512).contains(&w) && (1..=512).contains(&h), "{w}x{h}");
    let colors = pixels.as_chunks::<4>().0;
    assert!(
        colors
            .iter()
            .any(|&[r, g, b, _]| r > 140 && g < 60 && b < 60)
    );
    assert!(
        colors
            .iter()
            .any(|&[r, g, b, _]| b > 140 && r < 60 && g < 60)
    );
}

fn refused(path: &Path, why: Unread, what: &str) {
    assert_eq!(open(path).map(drop), Err(why), "{what}");
}

#[test]
fn a_local_file_opens_for_one_reader_and_no_writer() {
    let dir = scratch::dir("clip-plain");
    let path = root(&dir).join("My clip.mp4");
    std::fs::write(&path, b"abc").expect("written");
    let (_, mut file, _held) = open(&path).expect("opened");
    let mut read = Vec::new();
    file.read_to_end(&mut read).expect("read");
    assert_eq!(read, b"abc");
    assert!(File::options().write(true).open(&path).is_err());
    drop(file);
    let other = path.with_file_name("MY CLIP.MP4");
    open(&other).expect("in any case, as Windows reads names");
}

#[test]
fn what_is_no_file_says_why() {
    let dir = scratch::dir("clip-none");
    let root = root(&dir);
    refused(&root.join("none.mp4"), Unread::Missing, "no file");
    refused(&root.join("no/a.mp4"), Unread::Missing, "no folder");
    std::fs::create_dir(root.join("folder.mp4")).expect("made");
    refused(&root.join("folder.mp4"), Unread::NotAFile, "a folder");
    refused(&root.join("NUL.mp4"), Unread::Missing, "a device's name");
    let written = root.join("written.mp4");
    let writer = File::create(&written).expect("created");
    refused(&written, Unread::InUse, "a file someone is writing");
    drop(writer);
}

#[test]
fn a_junction_on_the_way_is_refused_before_the_file() {
    let dir = scratch::dir("clip-junction");
    let root = root(&dir);
    let (real, link) = (root.join("real"), root.join("link"));
    std::fs::create_dir_all(real.join("inner")).expect("made");
    std::fs::create_dir(&link).expect("made");
    std::fs::write(real.join("inner").join("a.mp4"), b"abc").expect("written");
    kumochi_storage::set_junction(&link, Path::new(plain(&real))).expect("a junction");
    let through = link.join("inner").join("a.mp4");
    assert!(through.exists(), "the junction leads to the file");
    open(&real.join("inner").join("a.mp4")).expect("by its own path");
    // A check that went through the junction would say `Missing` of the second.
    for name in ["a.mp4", "none.mp4"] {
        let path = link.join("inner").join(name);
        refused(&path, Unread::NotAFile, "through a junction");
    }
    // What the open itself finds when a folder became a junction after the check.
    let found = in_place(&through, plain(&through)).map(drop);
    assert_eq!(found, Err(Unread::NotAFile), "swapped for a junction");
    std::fs::remove_dir(&link).expect("the junction goes, not what it names");
}

/// Mutations: share deleting too; let the folders go before the file opens.
#[test]
fn a_checked_folder_cannot_be_swapped_for_a_junction() {
    let dir = scratch::dir("clip-swap");
    let root = root(&dir);
    let (folder, moved, other) = (root.join("a"), root.join("moved"), root.join("other"));
    let path = folder.join("b").join("a.mp4");
    for place in [&folder, &other] {
        std::fs::create_dir_all(place.join("b")).expect("made");
        std::fs::write(place.join("b").join("a.mp4"), b"abc").expect("written");
    }
    let opened = {
        let _folders = hold_folders(&path).expect("held");
        // The file isn't open yet, so only the folders' own handles can refuse these.
        for held in [&folder, &folder.join("b")] {
            assert!(std::fs::rename(held, &moved).is_err(), "it stays in place");
        }
        in_place(&path, plain(&path))
    };
    assert_eq!(opened.map(drop), Ok(()));
    std::fs::rename(&folder, &moved).expect("no longer held");
    std::fs::create_dir(&folder).expect("made");
    kumochi_storage::set_junction(&folder, Path::new(plain(&other))).expect("a junction");
    assert!(path.exists(), "the junction leads to a file");
    refused(&path, Unread::NotAFile, "swapped before the check");
    std::fs::remove_dir(&folder).expect("the junction goes, not what it names");
}

/// `OneDrive` marks its folders and files as reparse points too, and those aren't links.
#[test]
fn a_synced_file_opens_when_its_content_is_here() {
    let synced = Synced::new(scratch::dir("clip-synced"));
    let content = vec![7_u8; 64 * 1024];
    synced.folder("Videos");
    let here = root(&synced.here(r"Videos\here.mp4", &content));
    let away = root(&synced.away("away.mp4", 64 * 1024));
    let mut read = Vec::new();
    open(&here)
        .expect("a file on the device opens")
        .1
        .read_to_end(&mut read)
        .expect("read");
    assert!(read == content);
    refused(&away, Unread::NotHere, "an online-only file");
}

#[test]
fn only_a_letter_of_a_volume_here_is_local() {
    let system = std::env::var("SystemDrive").expect("the system's drive");
    let device = stands_for(&system).expect("a device");
    assert!(device.starts_with(LOCAL), "{device}");
    // What a mapped drive, a `subst` one and a disc stand for.
    for other in [
        r"\Device\LanmanRedirector\;Z:0000000000012345\server\share",
        r"\Device\Mup\server\share",
        r"\??\C:\Videos",
        r"\??\UNC\server\share",
        r"\Device\CdRom0",
    ] {
        assert!(!other.starts_with(LOCAL), "{other}");
    }
    let free = (b'D'..=b'Z')
        .map(|letter| format!("{}:", char::from(letter)))
        .find(|drive| stands_for(drive).is_err())
        .expect("a letter nothing uses");
    let path = PathBuf::from(format!(r"\\?\{free}\a.mp4"));
    refused(&path, Unread::Missing, "a drive that isn't there");
}

/// A letter that `subst` made stands for a path, which could be a share's.
#[test]
fn a_letter_that_stands_for_a_folder_is_refused() {
    use windows::Win32::Storage::FileSystem::{
        DDD_EXACT_MATCH_ON_REMOVE, DDD_NO_BROADCAST_SYSTEM, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
    };
    use windows::core::HSTRING;

    let dir = scratch::dir("clip-subst");
    std::fs::write(dir.join("a.mp4"), b"abc").expect("written");
    let target = HSTRING::from(dir.path());
    let letter = (b'D'..=b'Z')
        .rev()
        .map(|letter| format!("{}:", char::from(letter)))
        .find(|drive| stands_for(drive).is_err())
        .expect("a letter nothing uses");
    let name = HSTRING::from(letter.as_str());
    // SAFETY: both strings are terminated and outlive the call.
    unsafe { DefineDosDeviceW(DDD_NO_BROADCAST_SYSTEM, &name, &target) }.expect("a drive");
    let path = PathBuf::from(format!(r"\\?\{letter}\a.mp4"));
    let there = path.exists();
    let opened = open(&path).map(drop);
    let remove = DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE | DDD_NO_BROADCAST_SYSTEM;
    // SAFETY: as above.
    unsafe { DefineDosDeviceW(remove, &name, &target) }.expect("removed");
    assert!(there, "the drive reaches the file");
    assert_eq!(opened, Err(Unread::NotHere));
}

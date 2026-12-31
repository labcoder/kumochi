use super::{ClipPath, find};
use crate::platform::clip::Root;

/// The path and name found in `line`, on Windows and off it.
fn found(line: &str) -> [Option<(String, String)>; 2] {
    [Root::Drive, Root::Slash].map(|system| {
        find(line, system).map(|clip| {
            let path = clip.path.to_str().expect("text").to_owned();
            (path, clip.name)
        })
    })
}

fn windows(line: &str, path: &str, name: &str) {
    let want = Some((path.to_owned(), name.to_owned()));
    assert_eq!(found(line), [want, None], "{line}");
}

fn mac(line: &str, path: &str, name: &str) {
    let want = Some((path.to_owned(), name.to_owned()));
    assert_eq!(found(line), [None, want], "{line}");
}

#[test]
fn a_full_path_to_an_mp4_is_found_quoted_or_bare() {
    for line in [
        r#""C:\My Videos\bug.mp4""#,
        r"C:\My Videos\bug.mp4",
        r"C:/My Videos/bug.mp4",
        r#"It breaks here: "C:\My Videos\bug.mp4", see?"#,
        r"It breaks in C:\My Videos\bug.mp4.",
        r"(C:\My Videos\bug.mp4)",
        r"`C:\My Videos\bug.mp4`",
        r"C:\My Videos\bug.mp4 and D:\other.mp4",
        r"C:\notes.txt D:\ no.mp4? C:\My Videos\bug.mp4",
    ] {
        windows(line, r"\\?\C:\My Videos\bug.mp4", "bug.mp4");
    }
    windows(r"c:\A.MP4", r"\\?\c:\A.MP4", "A.MP4");
    windows(r"C:\a.mp4.old\b.mp4", r"\\?\C:\a.mp4.old\b.mp4", "b.mp4");
    windows(r"C:\NUL.mp4", r"\\?\C:\NUL.mp4", "NUL.mp4");
    for line in [
        "/Users/me/My Movies/bug.mp4",
        "\"/Users/me/My Movies/bug.mp4\"",
        "“/Users/me/My Movies/bug.mp4”",
        "look at /Users/me/My Movies/bug.mp4!",
    ] {
        mac(line, "/Users/me/My Movies/bug.mp4", "bug.mp4");
    }
    mac("/видео/é.mp4", "/видео/é.mp4", "é.mp4");
}

#[test]
fn nothing_else_is_a_clip() {
    for line in [
        "",
        ".mp4",
        "bug.mp4",
        r"Videos\bug.mp4",
        r"C:bug.mp4",
        r"\Videos\bug.mp4",
        r"\\server\share\bug.mp4",
        "//server/share/bug.mp4",
        r"C:\\server\bug.mp4",
        r"\\?\C:\bug.mp4",
        r"\\.\C:\bug.mp4",
        r"\\?\UNC\server\share\bug.mp4",
        "https://example.com/bug.mp4",
        "file:///C:/bug.mp4",
        "file:///Users/me/bug.mp4",
        r"C:\a\..\bug.mp4",
        r"C:\.\bug.mp4",
        r"C:\a\\bug.mp4",
        r"C:\.mp4",
        r"C:\bug.mp4:hidden",
        r"C:\bug.mp4.exe",
        r"C:\bug.mp4x",
        r"C:\bug.mov",
        r#""C:\bug.mp4"#,
        "C:\\a\u{0}b.mp4",
        r"C:\what?.mp4",
        "/a/../bug.mp4",
        "/a//bug.mp4",
        "/.mp4",
        "~/bug.mp4",
        "and/or bug.mp4",
    ] {
        assert_eq!(found(line), [None, None], "{line:?}");
    }
}

#[test]
fn a_path_ends_with_its_line_and_at_4096_bytes() {
    let split = if cfg!(windows) {
        "C:\\a\nb.mp4"
    } else {
        "/a\nb.mp4"
    };
    assert_eq!(ClipPath::in_message(split), None);
    let second = if cfg!(windows) {
        "one\r\nC:\\b.mp4\r\n"
    } else {
        "one\r\n/b.mp4\r\n"
    };
    let clip = ClipPath::in_message(second).expect("the second line's");
    assert_eq!(clip.name(), "b.mp4");

    let long = |len: usize| format!("/{}.mp4", "a".repeat(len - 5));
    assert!(found(&long(4096))[1].is_some());
    assert_eq!(found(&long(4097)), [None, None]);
}

#[test]
fn debug_leaves_the_path_out() {
    let clip = find("/home/plum-marker/plum-marker.mp4", Root::Slash).expect("a clip");
    let shown = format!("{:?} {:#?}", Some(&clip), clip);
    assert!(!shown.contains("plum-marker"), "{shown}");
    assert!(!shown.contains("112, 108, 117, 109"), "{shown}");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn the_same_card_checks_the_current_file_and_its_mp4_header_each_time() {
    let dir = crate::scratch::dir("video-handoff");
    let path = dir.canonicalize().unwrap().join("report.mp4");
    let clip = ClipPath {
        path: path.clone(),
        name: "report.mp4".into(),
    };
    for (content, accepted) in [
        (&b"\0\0\0\x08ftyp"[..], true),
        (b"\0\0\0\x09ftyp", false),
        (b"#EXTM3U\n", false),
        (b"", false),
    ] {
        std::fs::write(&path, content).unwrap();
        assert_eq!(clip.open().is_ok(), accepted);
    }
    std::fs::remove_file(path).unwrap();
    assert_eq!(clip.open().map(drop), Err(crate::attach::Unread::Missing));
}

use std::fs;
use std::io::{Cursor, Write as _};
use std::time::Duration;

use super::*;
use crate::scratch;

const LEASE: &[u8] = include_bytes!("../../fixtures/documents/lease.docx");
const INVOICE: &[u8] = include_bytes!("../../fixtures/documents/invoice.xlsx");

fn fixture() -> (scratch::Scratch, PathBuf) {
    #[cfg(windows)]
    let guard = scratch::Scratch::under(&std::env::current_dir().unwrap(), "file-reader");
    #[cfg(unix)]
    let guard = scratch::dir("docs");
    let root = guard.canonicalize().unwrap().join("allowed");
    fs::create_dir(&root).unwrap();
    (guard, root)
}

fn folder(root: &Path) -> Folder {
    Folder::open(root, &[root.with_file_name("private")]).expect("ordinary folder")
}

fn read(folder: &mut Folder, path: &str) -> Result<Document, Skip> {
    folder
        .read(Path::new(path), &AtomicBool::new(false))
        .map_err(|e| e.reason)
}

#[test]
fn rejects_absolute_relative_device_stream_and_short_names() {
    let (_guard, root) = fixture();
    fs::write(root.join("ordinary.txt"), "allowed").unwrap();
    fs::write(root.with_file_name("outside"), "private").unwrap();
    let mut dir = folder(&root);
    for path in [
        "",
        ".",
        "..",
        "../outside",
        "sub/../../outside",
        r"..\outside",
        "/outside",
        r"C:\x",
        "C:outside",
        r"\\server\share",
        r"\\?\C:\outside",
        r"\\.\pipe\name",
        "ordinary.txt:secret",
        "ordinary.txt::$DATA",
        "ordinary.txt.",
        "ordinary.txt ",
        "ORDINA~1.TXT",
        "NUL",
        "con .txt",
        "PRN",
        "AUX",
        "COM¹.txt",
        "Lpt9",
        "CONOUT$",
        "a\0b",
    ] {
        assert_eq!(
            read(&mut dir, path).err(),
            Some(Skip::InvalidName),
            "{path}"
        );
    }
    assert_eq!(read(&mut dir, "ordinary.txt").unwrap().text, "allowed");
}

#[test]
fn denies_private_roots_nested_files_and_renamed_identities_in_both_paths() {
    let (_guard, root) = fixture();
    let blocked = ["personal", "data/main.bin", "diagnostics", "dumps"].map(|p| root.join(p));
    let names = [
        "personal/file",
        "data/main.bin",
        "diagnostics/log.txt",
        "dumps/report",
        ".credentials.json",
        ".claude.json",
        ".claude/projects/store",
        ".codex/auth.json",
        ".ssh/id_rsa",
        ".aws/credentials",
        ".config/gh/hosts.yml",
        "Login Data",
        "AppData/Local/tokens",
        "Library/Keychains/login.keychain-db",
        "logins.json",
        "Browser/Cookies",
        "Saved Logins",
        "tokens.json",
        "passwords.csv",
        "settings.json",
    ];
    for path in names {
        let p = root.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "canary").unwrap();
    }
    assert_eq!(
        Folder::open(&blocked[0], &blocked).err(),
        Some(Skip::Private)
    );
    assert_eq!(
        Folder::open(&root.join(".claude"), &blocked).err(),
        Some(Skip::Private)
    );
    let mut dir = Folder::open(&root, &blocked).unwrap();
    for name in names {
        assert_eq!(read(&mut dir, name).err(), Some(Skip::Private), "{name}");
    }
    fs::rename(&blocked[0], root.join("renamed")).unwrap();
    assert_eq!(read(&mut dir, "renamed/file").err(), Some(Skip::Private));
    let result = dir.find(&Query::default(), &AtomicBool::new(false), |_| {
        panic!("private hit")
    });
    assert!(
        result.skipped[&Skip::Private] >= 16,
        "count private subtrees once"
    );
    assert!(!result.not_found(), "refusal isn't absence");
}

#[test]
fn refuses_links_even_when_a_checked_directory_is_replaced_before_open() {
    let (guard, root) = fixture();
    let outside = guard.join("outside");
    let link = root.join("child");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("marker"), "canary").unwrap();
    fs::create_dir(&link).unwrap();
    let mut dir = folder(&root);
    let before = disk::lookup(&dir.root, "child", &AtomicBool::new(false)).unwrap();
    fs::rename(&link, root.join("moved")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(windows)]
    {
        fs::create_dir(&link).unwrap();
        kumochi_storage::set_junction(&link, &outside).unwrap();
    }
    assert!(
        disk::open(&dir.root, "child", before).is_err(),
        "stale entry"
    );
    assert_eq!(read(&mut dir, "child/marker").err(), Some(Skip::Link));
    assert_eq!(
        Folder::open(&link, &[root.with_file_name("private")]).err(),
        Some(Skip::Link)
    );
    fs::hard_link(outside.join("marker"), root.join("alias")).unwrap();
    assert_eq!(read(&mut dir, "alias").err(), Some(Skip::Link));
    let names = dir.find(&Query::default(), &AtomicBool::new(false), |_| {
        panic!("reported a link as a document")
    });
    assert_eq!(names.skipped[&Skip::Link], 2);
    let q = Query {
        inside: Some("canary"),
        ..Query::default()
    };
    let result = dir.find(&q, &AtomicBool::new(false), |_| panic!("escaped"));
    assert_eq!(result.skipped[&Skip::Link], 2);
    assert!(!result.not_found(), "skips must be reported");
}

#[test]
fn normalized_names_match_without_bypassing_exclusions() {
    let (_guard, root) = fixture();
    fs::write(root.join("Cafe\u{301}.txt"), "public").unwrap();
    fs::write(root.join("Cafe\u{301}.csv"), "private").unwrap();
    fs::write(root.join(".note.icloud"), "placeholder").unwrap();
    let mut dir = Folder::open(&root, &[root.join("CAFÉ.csv")]).unwrap();
    let q = Query {
        name: "café",
        ..Query::default()
    };
    let report = dir.find(&q, &AtomicBool::new(false), |hit| {
        assert_eq!(hit.path.extension().unwrap(), "txt");
    });
    assert_eq!(report.hits, 1);
    assert_eq!(report.skipped[&Skip::Private], 1);
    assert_eq!(report.skipped[&Skip::Offline], 1);
}

#[cfg(unix)]
#[test]
fn holds_the_root_and_refuses_leaf_links_and_special_files() {
    use std::os::unix::fs::symlink;
    let (_guard, root) = fixture();
    fs::write(root.join("file"), "original").unwrap();
    symlink(root.join("file"), root.join("inward")).unwrap();
    symlink("/dev/null", root.join("device")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(root.join("s")).unwrap();
    let mut dir = folder(&root);
    #[cfg(target_os = "linux")]
    {
        rustix::fs::mkfifoat(&dir.root, "fifo", rustix::fs::Mode::RWXU).unwrap();
        assert_eq!(read(&mut dir, "fifo").err(), Some(Skip::Special));
    }
    assert_eq!(read(&mut dir, "s").err(), Some(Skip::Special));
    assert_eq!(read(&mut dir, "inward").err(), Some(Skip::Link));
    assert_eq!(read(&mut dir, "device").err(), Some(Skip::Link));
    fs::rename(&root, root.with_file_name("original")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file"), "replacement").unwrap();
    assert_eq!(read(&mut dir, "file").unwrap().text, "original");
}

#[test]
fn pages_use_the_same_snapshot_and_never_split_a_character() {
    let (_guard, root) = fixture();
    let first = "a".repeat(16 * 1024 - 1);
    let content = format!("{first}猫 end");
    fs::write(root.join("notes"), &content).unwrap();
    let doc = read(&mut folder(&root), "notes").unwrap();
    fs::write(root.join("notes"), "later").unwrap();
    let page = doc.page(0).unwrap();
    assert_eq!(page.path, Path::new("notes"));
    assert_eq!(page.total, content.len());
    assert_eq!(page.text, first);
    let next = doc.page(page.next.unwrap()).unwrap();
    assert_eq!(next.offset, first.len());
    assert_eq!(next.text, "猫 end");
    assert_eq!(next.next, None);
    assert!(doc.page(first.len() + 1).is_none(), "middle of character");
}

#[test]
fn ranks_word_starts_and_filters_before_decoding() {
    let (_guard, root) = fixture();
    let stop = AtomicBool::new(false);
    fs::write(root.join("Release.txt"), [0xff]).unwrap();
    fs::write(root.join("Lease draft.txt"), [0xff]).unwrap();
    File::options()
        .write(true)
        .open(root.join("Lease draft.txt"))
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(10))
        .unwrap();
    let page = "<p>Fee <b>42</b> &amp; C++</p><script>hidden</script><style>also hidden</style>";
    fs::write(root.join("Lease signed.htm"), page).unwrap();
    let mut dir = folder(&root);
    let mut scores = Vec::new();
    let names = Query {
        name: "lease",
        ..Query::default()
    };
    let all = dir.find(&names, &stop, |hit| scores.push((hit.score, hit.path)));
    scores.sort();
    assert_eq!(all.hits, 3);
    assert_eq!(scores[0].1, Path::new("Release.txt"));
    let mut q = Query {
        name: "lease",
        inside: Some("c++"),
        since: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(20)),
        ..Query::default()
    };
    let found = dir.find(&q, &stop, |hit| {
        assert_eq!(hit.path, Path::new("Lease signed.htm"));
        assert_eq!(hit.matched, Some(9..12));
        assert_eq!(hit.source_bytes, page.len());
    });
    assert_eq!(found.hits, 1);
    assert_eq!(found.skipped[&Skip::Encoding], 1);
    q.name = "signed";
    q.inside = Some("hidden");
    assert!(
        dir.find(&q, &stop, |_| panic!("script or style"))
            .not_found(),
        "page text only"
    );
}

#[test]
fn reports_every_skipped_reason_and_stops_between_results() {
    let (_guard, root) = fixture();
    let stop = AtomicBool::new(false);
    let needle = format!("{}QuOkKa", "a".repeat(CHUNK - 2));
    for name in ["one", "two"] {
        fs::write(root.join(name), &needle).unwrap();
    }
    fs::write(root.join("old.doc"), "quokka").unwrap();
    fs::write(root.join("binary"), [0]).unwrap();
    fs::write(root.join("bad.docx"), "broken").unwrap();
    let mut dir = folder(&root);
    let mut q = Query {
        inside: Some("missing"),
        ..Query::default()
    };
    let partial = dir.find(&q, &stop, |_| panic!("no match expected"));
    assert_eq!(
        partial.skipped,
        BTreeMap::from([
            (Skip::Encoding, 1),
            (Skip::Unsupported, 1),
            (Skip::Broken, 1)
        ])
    );
    assert!(!partial.not_found(), "not all files were searchable");
    q.inside = Some("quokka");
    let report = dir.find(&q, &stop, |hit| {
        assert_eq!(hit.matched, Some(CHUNK - 2..CHUNK + 4));
        stop.store(true, Ordering::Relaxed);
    });
    assert_eq!(report.hits, 1);
    assert_eq!(report.skipped[&Skip::Cancelled], 1);
    let unread = dir.read(Path::new("one"), &stop).err().unwrap();
    assert_eq!(unread.reason, Skip::Cancelled);
    assert_eq!(unread.path, Path::new("one"));
}

#[test]
fn writer_paragraphs_entities_and_calc_amounts_dates_and_coordinates() {
    let (_guard, root) = fixture();
    fs::write(root.join("invoice.xlsx"), INVOICE).unwrap();
    fs::write(root.join("lease.docx"), LEASE).unwrap();
    let mut dir = folder(&root);
    assert_eq!(
        read(&mut dir, "lease.docx").unwrap().text,
        "Riverside Lease\nTotal rent: 4519.37 euros, due 2026-12-26.\nTea & scones."
    );
    assert_eq!(
        read(&mut dir, "invoice.xlsx").unwrap().text,
        "[invoice]\nR1C1\tItem\nR1C2\tAmount\nR1C3\tUnits\nR1C4\tDate\nR2C1\tCherry\nR2C2\t312.47\nR2C3\t27\nR2C4\t2025-05-19\nR3C1\tOrange\nR3C2\t-45.3\nR3C3\t120\nR3C4\t2026-10-30\n"
    );
    let q = Query {
        inside: Some("2025-05-19"),
        ..Query::default()
    };
    let result = dir.find(&q, &AtomicBool::new(false), |hit| {
        assert_eq!(hit.path, Path::new("invoice.xlsx"));
    });
    assert_eq!(result.hits, 1);
    assert!(result.skipped.is_empty(), "both Office files searched");
}

fn package(name: &str, xml: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(name, zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(xml.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn malformed_hostile_or_ambiguous_content_is_not_an_answer() {
    let stop = AtomicBool::new(false);
    for (xml, reason) in [
        ("<w:document>", Skip::Broken),
        ("<!DOCTYPE x [<!ENTITY a 'text'>]><x>&a;</x>", Skip::Broken),
        (
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:del/></w:body></w:document>"#,
            Skip::Revision,
        ),
        (&"x".repeat(2 * 1024 * 1024 + 1), Skip::TooLarge),
    ] {
        let bytes = package("word/document.xml", xml);
        assert_eq!(office::word(&bytes, &stop).err(), Some(reason));
    }
    for (xml, reason) in [
        ("<c><v>9007199254740993</v></c>", Skip::Number),
        ("<c><f>1+1</f><v>2</v></c>", Skip::Formula),
        (&format!("<t>{}</t>", "X".repeat(32_768)), Skip::TooLarge),
    ] {
        let bytes = package("xl/worksheets/sheet1.xml", xml);
        assert_eq!(office::excel(&bytes, &stop).err(), Some(reason));
    }
    let (_guard, root) = fixture();
    let mut dir = folder(&root);
    fs::write(root.join("empty"), []).unwrap();
    assert_eq!(read(&mut dir, "empty").unwrap().text, "");
    fs::write(root.join("limit"), vec![b'a'; MAX_BYTES]).unwrap();
    assert_eq!(read(&mut dir, "limit").unwrap().source_bytes, MAX_BYTES);
    File::options()
        .append(true)
        .open(root.join("limit"))
        .unwrap()
        .write_all(b"x")
        .unwrap();
    assert_eq!(read(&mut dir, "limit").err(), Some(Skip::TooLarge));
}

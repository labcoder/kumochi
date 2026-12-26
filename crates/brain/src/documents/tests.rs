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
        #[cfg(windows)]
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
        result.excluded[&Skip::Private] >= 16,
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
    assert_eq!(names.excluded[&Skip::Link], 2);
    let q = Query {
        inside: Some("canary"),
        ..Query::default()
    };
    let result = dir.find(&q, &AtomicBool::new(false), |_| panic!("escaped"));
    assert_eq!(result.excluded[&Skip::Link], 2);
    assert!(!result.not_found(), "skips must be reported");
}

#[test]
fn normalized_names_match_without_bypassing_exclusions() {
    let (_guard, root) = fixture();
    fs::write(root.join("Cafe\u{301}.txt"), "public").unwrap();
    fs::write(root.join("Cafe\u{301}.csv"), "private").unwrap();
    fs::write(root.join(".note.icloud"), "placeholder").unwrap();
    fs::write(root.join("note.icloud"), "placeholder").unwrap();
    let mut dir = Folder::open(&root, &[root.join("CAFÉ.csv")]).unwrap();
    let q = Query {
        name: "café",
        ..Query::default()
    };
    let report = dir.find(&q, &AtomicBool::new(false), |hit| {
        assert_eq!(hit.path.extension().unwrap(), "txt");
    });
    assert_eq!(report.hits, 1);
    assert_eq!(report.excluded[&Skip::Private], 2);
    assert_eq!(report.excluded[&Skip::Offline], 1);
}

#[cfg(windows)]
#[test]
fn a_held_folder_can_be_renamed_and_keeps_its_identity() {
    let (_guard, root) = fixture();
    fs::write(root.join("file"), "before").unwrap();
    let mut dir = folder(&root);
    fs::rename(&root, root.with_file_name("original")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file"), "after").unwrap();
    assert_eq!(read(&mut dir, "file").unwrap().text, "before");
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
        BTreeMap::from([(Skip::Encoding, 1), (Skip::Broken, 1)])
    );
    assert_eq!(partial.excluded, BTreeMap::from([(Skip::Unsupported, 1)]));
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

fn writer(body: &str) -> Vec<u8> {
    word_parts(body, &[])
}

fn word_parts(body: &str, extras: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    let ns = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    zip.start_file("word/document.xml", options).unwrap();
    write!(zip, r#"<w:document xmlns:w="{ns}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><w:body>{body}</w:body></w:document>"#).unwrap();
    for &(name, xml) in extras {
        zip.start_file(format!("word/{name}.xml"), options).unwrap();
        zip.write_all(
            xml.replacen("xmlns:w=\"w\"", &format!("xmlns:w=\"{ns}\""), 1)
                .as_bytes(),
        )
        .unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn every_dot_name_is_private_but_known_nonmatches_leave_no_gap() {
    let (_guard, root) = fixture();
    let files = [
        ".pgpass",
        ".vault-token",
        ".bash_history",
        ".zsh_history",
        ".arbitrary",
    ];
    let mut dir = folder(&root);
    for name in files {
        fs::write(root.join(name), "private").unwrap();
        assert_eq!(read(&mut dir, name).err(), Some(Skip::Private));
    }
    let stop = AtomicBool::new(false);
    let query = Query {
        name: "lease",
        ..Query::default()
    };
    let report = dir.find(&query, &stop, |_| panic!("private"));
    assert!(report.not_found());
    assert_eq!(report.excluded[&Skip::Private], 5);
    fs::create_dir(root.join(".1password")).unwrap();
    fs::write(root.join(".1password/lease"), "private").unwrap();
    assert_eq!(
        read(&mut dir, ".1password/lease").err(),
        Some(Skip::Private)
    );
    assert!(!dir.find(&query, &stop, |_| panic!("private")).not_found());
    assert!(Folder::open(&root.join(".1password"), &[root.join("private")]).is_err());
}

#[test]
fn protected_office_containers_are_distinct_from_broken_files() {
    let (_guard, root) = fixture();
    let mut compound = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    compound.create_stream("EncryptionInfo").unwrap();
    compound.create_stream("EncryptedPackage").unwrap();
    let bytes = compound.into_inner().into_inner();
    let mut dir = folder(&root);
    for name in ["fees.xlsx", "lease.docx"] {
        fs::write(root.join(name), &bytes).unwrap();
        assert_eq!(read(&mut dir, name).err(), Some(Skip::Password));
        fs::write(root.join(name), &bytes[..16]).unwrap();
        assert_eq!(read(&mut dir, name).err(), Some(Skip::Broken));
    }
}

#[test]
fn word_marks_direct_and_inherited_list_numbers_but_not_disabled_numbering() {
    let styles = r#"<w:styles xmlns:w="w"><w:style w:type="paragraph" w:styleId="Base"><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Clause"><w:basedOn w:val="Base"/></w:style></w:styles>"#;
    for (properties, numbered) in [
        (r#"<w:numPr><w:numId w:val="1"/></w:numPr>"#, true),
        (r#"<w:pStyle w:val="Clause"/>"#, true),
        (
            r#"<w:pStyle w:val="Clause"/><w:numPr><w:numId w:val="0"/></w:numPr>"#,
            false,
        ),
        ("", false),
    ] {
        let body = format!("<w:p><w:pPr>{properties}</w:pPr><w:r><w:t>Deposit</w:t></w:r></w:p>");
        let bytes = word_parts(&body, &[("styles", styles)]);
        let mut unread = Vec::new();
        let text = office::word(&bytes, &AtomicBool::new(false), &mut unread).unwrap();
        assert_eq!(text, "Deposit");
        assert_eq!(unread.iter().any(|o| o.part == Part::Numbering), numbered);
    }
}

#[test]
fn related_word_text_is_labeled_once_and_bad_or_empty_parts_stay_local() {
    let bytes = word_parts(
        "<w:p><w:t>Body</w:t><w:footnoteReference w:id=\"1\"/></w:p>",
        &[
            (
                "header1",
                r#"<w:hdr xmlns:w="w"><w:p><w:t>Rent</w:t><w:noBreakHyphen/><w:t>free</w:t></w:p></w:hdr>"#,
            ),
            ("header2", r#"<w:hdr xmlns:w="w"><w:p/></w:hdr>"#),
            (
                "footer1",
                r#"<w:ftr xmlns:w="w"><w:p><w:t>Page</w:t></w:p></w:ftr>"#,
            ),
            (
                "footnotes",
                r#"<w:footnotes xmlns:w="w"><w:footnote w:id="1"><w:p><w:t>Lime</w:t></w:p></w:footnote></w:footnotes>"#,
            ),
            (
                "endnotes",
                r#"<w:endnotes xmlns:w="w"><w:endnote w:id="2"><w:p><w:t>Apple</w:t></w:p></w:endnote></w:endnotes>"#,
            ),
            (
                "comments",
                r#"<w:comments xmlns:w="w"><w:comment w:id="3"><w:p><w:t>Thanks</w:t></w:p></w:comment></w:comments>"#,
            ),
            ("footer2", "<bad>"),
        ],
    );
    let mut unread = Vec::new();
    let text = office::word(&bytes, &AtomicBool::new(false), &mut unread).unwrap();
    for line in [
        "[header1]\nRent‑free",
        "[footer1]\nPage",
        "[footnotes]\nLime",
        "[endnotes]\nApple",
        "[comments]\nThanks",
    ] {
        assert_eq!(text.matches(line).count(), 1);
    }
    assert!(text.starts_with("Body\n"));
    assert!(!text.contains("[header2]"));
    assert_eq!(
        unread,
        vec![Omission {
            part: Part::Footer,
            reason: Skip::Broken
        }]
    );
}

#[test]
fn word_preserves_special_characters_and_one_saved_field_or_textbox_result() {
    let (_guard, root) = fixture();
    let xml = r#"<w:p><w:t>Weeks 10</w:t><w:noBreakHyphen/><w:t>12</w:t><w:ptab/><w:t>soft</w:t><w:softHyphen/><w:t>ly</w:t></w:p>
        <mc:AlternateContent><mc:Choice Requires="wps"><w:p><w:t>Fee 40</w:t></w:p></mc:Choice><mc:Fallback><w:p><w:t>Fee 40</w:t></w:p></mc:Fallback></mc:AlternateContent>
        <w:p><w:fldSimple w:instr="PAGE"><w:t>3</w:t></w:fldSimple><w:instrText>HYPERLINK</w:instrText><w:t> link</w:t></w:p>"#;
    fs::write(root.join("weeks.docx"), writer(xml)).unwrap();
    let doc = read(&mut folder(&root), "weeks.docx").unwrap();
    assert_eq!(doc.text, "Weeks 10‑12\tsoft\u{ad}ly\nFee 40\n3 link");
}

#[test]
fn word_lists_omitted_parts_and_does_not_mix_deleted_text_into_the_result() {
    let (_guard, root) = fixture();
    let body = r#"<w:p><w:del><w:t>old</w:t></w:del><w:ins><w:t>new</w:t></w:ins><w:sym w:font="Wingdings" w:char="F0FC"/><w:footnoteReference w:id="1"/><w:commentReference w:id="1"/><w:headerReference/></w:p>"#;
    fs::write(root.join("revised.docx"), writer(body)).unwrap();
    let doc = read(&mut folder(&root), "revised.docx").unwrap();
    assert_eq!(doc.text, "new\u{fffc}");
    assert_eq!(doc.unread.len(), 5);
    for part in [
        Part::Footnote,
        Part::Comment,
        Part::Header,
        Part::Symbol,
        Part::Revision,
    ] {
        assert!(doc.unread.iter().any(|miss| miss.part == part));
    }
    assert_eq!(doc.unread[0].reason, Skip::Revision);
}

#[test]
fn excel_preserves_neighbors_and_marks_cached_results_missing_values_and_lossy_digits() {
    let (_guard, root) = fixture();
    let mut source = zip::ZipArchive::new(Cursor::new(INVOICE)).unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for i in 0..source.len() {
        let part = source.by_index(i).unwrap();
        if part.name().unwrap() != "xl/worksheets/sheet1.xml" {
            zip.raw_copy_file(part).unwrap();
        }
    }
    zip.start_file("xl/printerSettings/printerSettings1.bin", options)
        .unwrap();
    zip.write_all(&[0xff, 0]).unwrap();
    zip.start_file("xl/worksheets/sheet1.xml", options).unwrap();
    zip.write_all(
        br#"<worksheet><sheetData><row r="1">
        <c r="A1"><f>NEVER_RUN()</f><v>45.299999999999997</v></c>
        <c r="B1" t="n"><v>9007199254740993</v></c>
        <c r="C1"><f>1+1</f></c>
        <c r="D1" s="1"><v>45796.5</v></c>
        <c r="E1" s="1"><v>60</v></c>
        <c r="F1" t="n"><v>oops</v></c>
        <c r="G1"><v>1E-3</v></c>
        <c r="H1" t="e"><f>1/0</f><v>#DIV/0!</v></c>
        </row></sheetData></worksheet>"#,
    )
    .unwrap();
    fs::write(root.join("fees.xlsx"), zip.finish().unwrap().into_inner()).unwrap();
    let mut dir = folder(&root);
    let doc = read(&mut dir, "fees.xlsx").unwrap();
    assert_eq!(
        doc.text,
        "[invoice]\nR1C1=\t45.3\nR1C4\t2025-05-19T12:00:00\nR1C7\t0.001\nR1C8=\t#DIV/0!\n"
    );
    let page = doc.page(0).unwrap();
    assert_eq!(page.unread.len(), 4);
    for (i, (address, reason)) in [
        ("R1C2", Skip::Number),
        ("R1C3", Skip::Formula),
        ("R1C5", Skip::Date),
        ("F1", Skip::Number),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            page.unread[i],
            Omission {
                part: Part::Cell {
                    sheet: "invoice".into(),
                    address: address.into()
                },
                reason,
            }
        );
    }
    for inside in ["45.3", "missing"] {
        let q = Query {
            inside: Some(inside),
            ..Query::default()
        };
        let summary = dir.find(&q, &AtomicBool::new(false), |hit| assert_eq!(hit.unread, 4));
        assert_eq!(summary.hits, u64::from(inside == "45.3"));
        assert_eq!(summary.skipped[&Skip::Partial], 1);
        assert!(!summary.not_found());
    }
}

#[test]
fn ordinary_words_in_names_are_not_sign_in_stores() {
    let (_guard, root) = fixture();
    let photos = root.join("Vault/Library/CloudStorage/OneDrive/Sessions");
    fs::create_dir_all(&photos).unwrap();
    for name in [
        "Secret Santa 2026.txt",
        "Token ring.txt",
        "Token.txt",
        "Settings.txt",
        #[cfg(unix)]
        r#"What? "tea" * <red> | ~.txt"#,
    ] {
        fs::write(photos.join(name), "public").unwrap();
        assert_eq!(read(&mut folder(&photos), name).unwrap().text, "public");
    }
    let library = root.join("Vault/Library");
    fs::create_dir(library.join("Keychains")).unwrap();
    fs::write(library.join("Keychains/login"), "private").unwrap();
    assert_eq!(
        read(&mut folder(&library), "Keychains/login").err(),
        Some(Skip::Private)
    );
    assert_eq!(
        Folder::open(&library.join("Keychains"), &[root.join("private")]).err(),
        Some(Skip::Private)
    );
}

#[test]
fn rejects_a_photo_after_the_first_block_without_relying_on_its_name() {
    use std::io::Seek as _;
    let (_guard, root) = fixture();
    let path = root.join("renamed.txt");
    fs::write(&path, [0xff, 0xd8, 0xff, 0xe0, 0, 16]).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(4 << 20)
        .unwrap();
    let mut file = File::open(&path).unwrap();
    assert_eq!(
        text::read(&file, &path, &AtomicBool::new(false)).err(),
        Some(Skip::Unsupported)
    );
    assert_eq!(
        file.stream_position().unwrap(),
        u64::try_from(CHUNK).unwrap()
    );
}
#[test]
fn wraps_a_literal_phrase_across_whitespace_and_returns_original_offsets() {
    let (_guard, root) = fixture();
    let text = format!("A.+ security{}\n\tdeposit", " ".repeat(CHUNK));
    fs::write(root.join("lease"), &text).unwrap();
    let q = Query {
        inside: Some(".+ security deposit"),
        ..Query::default()
    };
    let result = folder(&root).find(&q, &AtomicBool::new(false), |hit| {
        assert_eq!(hit.matched, Some(1..text.len()));
    });
    assert_eq!(result.hits, 1);
}

#[test]
fn a_visible_nonmatching_filename_is_not_an_unsearched_subtree() {
    let (_guard, root) = fixture();
    fs::write(root.join(".DS_Store"), "ignored").unwrap();
    let mut dir = folder(&root);
    let q = Query {
        name: "lease",
        ..Query::default()
    };
    let stop = AtomicBool::new(false);
    let complete = dir.find(&q, &stop, |_| panic!("private"));
    assert!(complete.not_found());
    assert_eq!(complete.excluded[&Skip::Private], 1);
    assert!(complete.skipped.is_empty());
    fs::create_dir(root.join(".ssh")).unwrap();
    assert!(!dir.find(&q, &stop, |_| panic!("private")).not_found());
}

#[test]
fn reads_both_utf16_markers_without_guessing_a_legacy_codepage() {
    let (_guard, root) = fixture();
    let mut dir = folder(&root);
    for bytes in [u16::to_le_bytes, u16::to_be_bytes] {
        let data: Vec<_> = "\u{feff}猫🦀\t42".encode_utf16().flat_map(bytes).collect();
        fs::write(root.join("table.csv"), data).unwrap();
        assert_eq!(read(&mut dir, "table.csv").unwrap().text, "猫🦀\t42");
    }
    for data in [
        b"caf\xe9".as_slice(),
        &[0xff, 0xfe, 0x80],
        &[0xfe, 0xff, 0xd8, 0x00],
    ] {
        fs::write(root.join("old.csv"), data).unwrap();
        assert_eq!(read(&mut dir, "old.csv").err(), Some(Skip::Encoding));
    }
}

#[test]
fn malformed_hostile_or_ambiguous_content_is_not_an_answer() {
    let stop = AtomicBool::new(false);
    for (xml, reason) in [
        ("<w:document>", Skip::Broken),
        ("<!DOCTYPE x [<!ENTITY a 'text'>]><x>&a;</x>", Skip::Broken),
        (&"x".repeat(2 * 1024 * 1024 + 1), Skip::TooLarge),
    ] {
        let bytes = package("word/document.xml", xml);
        assert_eq!(
            office::word(&bytes, &stop, &mut Vec::new()).err(),
            Some(reason)
        );
    }
    for (xml, reason) in [
        ("<c><v>9007199254740993</v></c>", Skip::Broken),
        ("<c><f>1+1</f><v>2</v></c>", Skip::Broken),
        (&format!("<t>{}</t>", "X".repeat(32_768)), Skip::TooLarge),
    ] {
        let bytes = package("xl/worksheets/sheet1.xml", xml);
        assert_eq!(
            office::excel(&bytes, &stop, &mut Vec::new()).err(),
            Some(reason)
        );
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

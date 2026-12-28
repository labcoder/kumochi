//! The check against a server of the test's own on `127.0.0.1:0`. Nothing leaves the machine.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use kumochi_protocol::constants::ProductIdentity;
use kumochi_protocol::update::{self, File, MAX_BYTES, Refusal, Signature};
use ring::signature::Ed25519KeyPair;
use sha2::{Digest as _, Sha256};
use tokio::sync::watch;
use url::Url;

use super::{CheckError, FOLDER, Source, system};
use crate::platform::UPDATE_FILE;
use crate::test_support::Scratch;
pub(crate) use crate::voice::download::tests::{Reply, Server};
use crate::voice::download::{DownloadError, FetchPhase, Progress};

/// The secret key of RFC 8032's first Ed25519 test vector, printed there. Its public half is the
/// first stand-in key that Dev and Gate builds trust.
const SEED: &[u8] = b"9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
/// Long enough for a loopback answer, short enough to watch a deadline pass.
const WITHIN: Duration = Duration::from_secs(5);

/// A signed answer for this build's edition and system, as the file a server sends. Its file
/// is at an address no source lists, so nothing is fetched.
pub(crate) fn answer(serial: u64, version: &str) -> String {
    let file = File {
        url: "https://example.test/file".to_owned(),
        size: 1,
        sha256: "ab".repeat(32),
    };
    offer(serial, version, &file)
}

/// The SHA-256 of `body` in lowercase hex.
fn sha256(body: &[u8]) -> String {
    Sha256::digest(body)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            write!(hex, "{byte:02x}").expect("writing to a string");
            hex
        })
}

/// What an answer says of the file `body` at `url`.
pub(crate) fn named(url: &Url, body: &[u8]) -> File {
    File {
        url: url.to_string(),
        size: u64::try_from(body.len()).expect("a length"),
        sha256: sha256(body),
    }
}

/// A signed answer that offers `file` to this build's edition and system.
pub(crate) fn offer(serial: u64, version: &str, file: &File) -> String {
    let body = format!(
        r#"{{"product":"{}","serial":{serial},"version":"{version}","notes":"https://example.test/notes","files":{{"{}":{{"url":"{}","size":{},"sha256":"{}"}}}},"claude_models":[]}}"#,
        ProductIdentity::ACTIVE.display_name,
        system(),
        file.url,
        file.size,
        file.sha256,
    );
    let seed = update::unhex::<32>(SEED).expect("seed");
    let key = Ed25519KeyPair::from_seed_unchecked(&seed).expect("key");
    let signature: Signature = key
        .sign(&update::signed(body.as_bytes()))
        .as_ref()
        .try_into()
        .expect("signature");
    String::from_utf8(update::seal(&signature, body.as_bytes())).expect("text")
}

/// `file` as a whole, successful reply.
pub(crate) fn served(file: &str) -> Reply {
    Reply::raw(&format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{file}",
        file.len()
    ))
}

/// The source a copy would have if `server` were where it asks.
pub(crate) fn source(server: &Server) -> Source {
    Source {
        answer: server.base.join("update").expect("address"),
        page: "https://example.test/get",
        hosts: &["127.0.0.1"],
        root: server.root.clone(),
        space: Some(u64::MAX),
    }
}

/// The request names the address and nothing about the copy: no version, system, language,
/// cookie, query, referrer or cache header. A header added to it fails here.
#[tokio::test]
async fn the_request_is_the_same_from_every_copy_and_its_answer_is_read() {
    let mut server = Server::start(vec![served(&answer(3, "9.0.0"))]);
    let read = source(&server).check(0, WITHIN).await.expect("an answer");
    assert_eq!(
        (read.serial, read.version.to_string()),
        (3, "9.0.0".to_owned())
    );
    let request = server.requests.recv().await.expect("one request");
    let mut lines: Vec<String> = request.trim_end().lines().map(str::to_lowercase).collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "accept-encoding: identity".to_owned(),
            "accept: */*".to_owned(),
            "get /update http/1.1".to_owned(),
            format!("host: {}", server.base.authority()),
            "user-agent: kumochi".to_owned(),
        ]
    );
}

/// Every way a check ends without an answer, each with its own cause: a closed port, a refusal,
/// a reply cut short, a reply that stalls past the deadline, a file over the limit, a file no
/// key signed, and an answer older than one the profile accepted. The file over the limit never
/// ends, so only a check that stops reading at the limit says so before its time runs out.
#[tokio::test]
async fn a_check_without_an_answer_says_why_and_always_ends() {
    let closed = {
        let server = Server::start(vec![]);
        source(&server)
    };
    assert_eq!(closed.check(0, WITHIN).await, Err(CheckError::Transport));

    let good = answer(3, "9.0.0");
    let unsigned = good.replacen("\"serial\":3", "\"serial\":4", 1);
    let endless = Reply {
        wire: format!(
            "HTTP/1.1 200 OK\r\nContent-Length: 9000000\r\n\r\n{good}{}",
            " ".repeat(MAX_BYTES)
        )
        .into_bytes(),
        hold: true,
    };
    let cut = "HTTP/1.1 200 OK\r\nContent-Length: 900\r\nConnection: close\r\n\r\nabc";
    let cases = [
        (
            Reply::raw("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"),
            0,
            CheckError::Refused,
        ),
        (Reply::raw(cut), 0, CheckError::Transport),
        (endless, 0, Refusal::TooLarge.into()),
        (served(&unsigned), 0, Refusal::Signature.into()),
        (served(&good), 4, Refusal::Replayed.into()),
    ];
    for (reply, accepted, error) in cases {
        let server = Server::start(vec![reply]);
        let result = source(&server).check(accepted, WITHIN).await;
        assert_eq!(result.map(|answer| answer.serial), Err(error));
    }

    let stalled = Reply {
        wire: cut.as_bytes().to_vec(),
        hold: true,
    };
    let server = Server::start(vec![stalled]);
    let short = Duration::from_millis(300);
    assert_eq!(
        source(&server).check(0, short).await,
        Err(CheckError::Timeout)
    );
}

/// The answer's address may forward, but only to a listed host on the same port, over HTTPS and
/// without credentials. Each refused address breaks one of those rules and keeps the others.
#[tokio::test]
async fn a_redirect_is_followed_only_to_a_listed_host() {
    let good = answer(3, "9.0.0");
    let server = Server::start(vec![Reply::redirect("/moved"), served(&good)]);
    let read = source(&server).check(0, WITHIN).await.expect("followed");
    assert_eq!(read.serial, 3);

    let elsewhere = Server::start(vec![served(&good)]);
    let other = elsewhere.base.port().expect("port").to_string();
    let refused = [
        "https://localhost:OWN/update",
        "http://127.0.0.1:OWN/update",
        "https://user@127.0.0.1:OWN/update",
        "https://:word@127.0.0.1:OWN/update",
        "https://127.0.0.1:OTHER/update",
    ];
    for location in refused {
        let server = Server::start_with(|base| {
            let own = base.port().expect("port").to_string();
            let location = location.replace("OWN", &own).replace("OTHER", &other);
            vec![Reply::redirect(&location)]
        });
        let source = source(&server);
        assert_eq!(
            source.check(0, WITHIN).await,
            Err(CheckError::Refused),
            "{location}"
        );
        // The rule itself, which the client's own refusal of plain http can't stand in for.
        let own = server.base.port().expect("port").to_string();
        let address = location.replace("OWN", &own).replace("OTHER", &other);
        assert!(
            !source.accepts(&address.parse().expect("an address")),
            "{location}"
        );
        assert!(source.accepts(&server.base.join("moved").expect("an address")));
    }
    assert_eq!(elsewhere.accepted.load(Ordering::SeqCst), 0);

    let unlisted = Source {
        hosts: &["updates.example.test"],
        ..source(&elsewhere)
    };
    assert_eq!(unlisted.check(0, WITHIN).await, Err(CheckError::Refused));
    assert_eq!(elsewhere.accepted.load(Ordering::SeqCst), 0);
}

/// Fetches `file` into `scratch` as a brain would, taking at most `most` bytes.
async fn fetch(
    source: &Source,
    scratch: &Scratch,
    file: &File,
    most: u64,
) -> Result<(), DownloadError> {
    let (progress, _) = watch::channel(Progress {
        phase: FetchPhase::Verifying,
        done: 0,
        total: 0,
    });
    source
        .download(scratch.dir().join(FOLDER), file, most, &progress)
        .await
}

/// Where the fetched file `body` is in `scratch`, and where its unfinished part is.
pub(crate) fn held(scratch: &Scratch, body: &[u8]) -> (PathBuf, PathBuf) {
    let dir = scratch.dir().join(FOLDER).join(sha256(body));
    (
        dir.join(UPDATE_FILE),
        dir.join(format!("{UPDATE_FILE}.part")),
    )
}

/// A download cut short keeps what arrived, and the next try asks only for the rest, with a
/// request that names nothing about the copy. A whole file is kept without asking again.
/// Without the shared downloader's resume the second request would ask for all of it.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn a_cut_download_goes_on_from_what_arrived_and_a_whole_file_asks_nothing() {
    let mut server = Server::start(vec![
        Reply::raw("HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabc"),
        Reply::raw(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\nConnection: close\r\n\r\ndef",
        ),
    ]);
    let scratch = Scratch::trusted("update-resumed");
    let source = source(&server);
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    let (whole, part) = held(&scratch, b"abcdef");

    let cut = fetch(&source, &scratch, &file, 6).await;
    assert_eq!(cut, Err(DownloadError::Transport));
    assert_eq!(std::fs::read(&part).expect("what arrived"), b"abc");
    assert_eq!(fetch(&source, &scratch, &file, 6).await, Ok(()));
    assert_eq!(std::fs::read(&whole).expect("the file"), b"abcdef");
    assert!(!part.exists());

    let first = server.requests.recv().await.expect("a request");
    assert!(!first.to_lowercase().contains("range:"), "{first}");
    let second = server.requests.recv().await.expect("a request");
    let mut lines: Vec<String> = second.trim_end().lines().map(str::to_lowercase).collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "accept-encoding: identity".to_owned(),
            "accept: */*".to_owned(),
            "get /file http/1.1".to_owned(),
            format!("host: {}", server.base.authority()),
            "range: bytes=3-".to_owned(),
            "user-agent: kumochi".to_owned(),
        ]
    );

    assert_eq!(fetch(&source, &scratch, &file, 6).await, Ok(()));
    assert_eq!(server.accepted.load(Ordering::SeqCst), 2, "asked again");
}

/// A file cut short doesn't spoil the next one offered: each file has a folder named by its
/// own SHA-256, so the newer one starts from nothing, and the older one's folder is removed.
/// Under one shared name the newer file would go on from the older one's bytes, fail its check
/// and be called wrong.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn a_file_cut_short_does_not_spoil_the_next_one_offered() {
    let mut server = Server::start(vec![
        Reply::raw("HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nxyz"),
        served("abcdef"),
    ]);
    let scratch = Scratch::trusted("update-next");
    let source = source(&server);
    let address = server.base.join("file").expect("address");
    let older = fetch(&source, &scratch, &named(&address, b"xyzuvw"), 6).await;
    assert_eq!(older, Err(DownloadError::Transport));
    let left = held(&scratch, b"xyzuvw").1;
    assert_eq!(std::fs::read(&left).expect("what arrived"), b"xyz");

    let newer = fetch(&source, &scratch, &named(&address, b"abcdef"), 6).await;
    assert_eq!(newer, Ok(()));
    let whole = held(&scratch, b"abcdef").0;
    assert_eq!(std::fs::read(whole).expect("the file"), b"abcdef");
    assert!(!left.exists(), "the older file's part stays");
    let asked: Vec<String> = std::iter::from_fn(|| server.requests.try_recv().ok()).collect();
    assert_eq!(asked.len(), 2);
    assert!(!asked[1].to_lowercase().contains("range:"), "{}", asked[1]);
}

/// The clean-up before a fetch goes through no link. With `updates` a link to a folder outside,
/// nothing there is listed, so nothing there is counted or removed, and the fetch is refused
/// before a request. Listing first and leaving the refusal to each removal would already have
/// read a folder that isn't the profile's.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn a_linked_folder_is_not_listed_or_cleared() {
    let server = Server::start(vec![served("abcdef")]);
    let scratch = Scratch::trusted("update-linked");
    let other = scratch.dir().join("outside").join(sha256(b"other"));
    drop(crate::platform::create_model_dir(&other).expect("a private folder outside"));
    std::fs::write(other.join(UPDATE_FILE), b"other").expect("another file's download");
    let folder = scratch.dir().join(FOLDER);
    let outside = other.parent().expect("its folder");
    crate::platform::test_symlink_dir(outside, &folder).expect("a link of the test's own");

    assert_eq!(super::clear_others(&folder, &sha256(b"abcdef")), 0);
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    let result = fetch(&source(&server), &scratch, &file, 6).await;
    assert_eq!(result, Err(DownloadError::ModelPath));
    assert_eq!(server.accepted.load(Ordering::SeqCst), 0);
    assert_eq!(
        std::fs::read(other.join(UPDATE_FILE)).expect("kept"),
        b"other"
    );
}

/// The clean-up removes other files' folders and nothing else. What is kept beside them in
/// `updates`, as the signed offer an install reads at the next start, and a folder whose name
/// isn't a SHA-256, is still there after a fetch that asked for the file and after one that
/// found it whole.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn only_other_files_folders_are_cleared() {
    let server = Server::start(vec![served("abcdef")]);
    let scratch = Scratch::trusted("update-offer-kept");
    let folder = scratch.dir().join(FOLDER);
    let other = folder.join(sha256(b"other"));
    drop(crate::platform::create_model_dir(&other).expect("another file's folder"));
    let offer = folder.join("offer");
    std::fs::write(&offer, b"signed").expect("the offer");
    let apart = folder.join("apart");
    drop(crate::platform::create_model_dir(&apart).expect("a folder that is no download's"));
    let source = source(&server);
    let file = named(&server.base.join("file").expect("address"), b"abcdef");

    for asked in [1, 1] {
        assert_eq!(fetch(&source, &scratch, &file, 6).await, Ok(()));
        assert_eq!(server.accepted.load(Ordering::SeqCst), asked);
        assert_eq!(std::fs::read(&offer).expect("kept"), b"signed");
        assert!(apart.exists(), "a folder that is no download's went");
        assert!(!other.exists(), "another file's folder stays");
    }
}

/// Every way a download ends without a file, and nothing of it is kept where what came isn't
/// what the answer named: other bytes, another length. A file over the limit, a disk without
/// room for it twice over, an address off the list and a hash that isn't one aren't asked for
/// at all, and a redirect off the list isn't followed.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn a_file_that_is_not_what_the_answer_named_is_not_kept_or_not_asked_for() {
    let elsewhere = Server::start(vec![served("abcdef")]);
    let other = elsewhere.base.port().expect("port");
    let moved = format!("https://127.0.0.1:{other}/file");
    let cases = [
        (served("abcdeX"), DownloadError::Hash),
        (served("abcdefg"), DownloadError::Size),
        (Reply::redirect(&moved), DownloadError::Refused),
    ];
    for (reply, error) in cases {
        let server = Server::start(vec![reply]);
        let scratch = Scratch::trusted("update-refused");
        let file = named(&server.base.join("file").expect("address"), b"abcdef");
        let result = fetch(&source(&server), &scratch, &file, 6).await;
        assert_eq!(result, Err(error));
        let (whole, part) = held(&scratch, b"abcdef");
        let part = std::fs::read(part).unwrap_or_default();
        assert!(!whole.exists() && part.is_empty(), "kept after {error:?}");
        assert_eq!(server.accepted.load(Ordering::SeqCst), 1);
    }
    assert_eq!(elsewhere.accepted.load(Ordering::SeqCst), 0, "followed");

    let server = Server::start(vec![served("abcdef")]);
    let scratch = Scratch::trusted("update-unasked");
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    let source = source(&server);
    // Six bytes, twice that to install them, and a tenth of it all to spare.
    let full = Source {
        space: Some(19),
        ..source.clone()
    };
    let unlisted = File {
        url: file.url.replace("127.0.0.1", "localhost"),
        ..file.clone()
    };
    // A hash that isn't 64 hex digits would name a folder of the answer's choosing.
    let steering = File {
        sha256: format!("{}x", "../".repeat(21)),
        ..file.clone()
    };
    let unasked = [
        (
            fetch(&source, &scratch, &file, 5).await,
            DownloadError::Size,
        ),
        (
            fetch(&source, &scratch, &steering, 6).await,
            DownloadError::Hash,
        ),
        (
            fetch(&full, &scratch, &file, 6).await,
            DownloadError::NoSpace { needed: 20 },
        ),
        (
            fetch(&source, &scratch, &unlisted, 6).await,
            DownloadError::Refused,
        ),
    ];
    for (result, error) in unasked {
        assert_eq!(result, Err(error));
    }
    assert_eq!(server.accepted.load(Ordering::SeqCst), 0, "asked");
    let room = Source {
        space: Some(20),
        ..source
    };
    assert_eq!(fetch(&room, &scratch, &file, 6).await, Ok(()));
}

//! The check against a server of the test's own on `127.0.0.1:0`. Nothing leaves the machine.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use kumochi_protocol::constants::ProductIdentity;
use kumochi_protocol::update::{self, Ed25519Signature, File, MAX_BYTES, Refusal, SlhDsaSignature};
use ring::signature::Ed25519KeyPair;
use sha2::{Digest as _, Sha256};
use slh_dsa::signature::Signer as _;
use slh_dsa::{Sha2_128f, SigningKey};
use tokio::sync::watch;
use url::Url;

use kumochi_protocol::constants::UPDATE_INSTALL_TRIES as MAX_TRIES;
use kumochi_protocol::update::Install;

use super::{CheckError, FOLDER, OFFER, Source, install, system};
use crate::config::UpdateState;
use crate::platform::UPDATE_FILE;
use crate::test_support::Scratch;
pub(crate) use crate::voice::download::tests::{Reply, Server};
use crate::voice::download::{DownloadError, FetchPhase, Progress};

/// The secret halves of the first stand-in key that Dev and Gate builds trust, each printed by
/// its publisher: the secret key of RFC 8032's first Ed25519 test vector, and the first key of
/// NIST's SLH-DSA-SHA2-128f signature generation tests.
const ED25519_SEED: &[u8] = b"9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const SLH_DSA_SECRET: &[u8] = b"bf03fc60a08610f78a54f5ca9e05823df3c498d3e5191a45df574a14e72b562461e2cfb46230e632892fe6c715a4d041d71a383d9f0a1ed7fcbd28bd0934f4b0";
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
    signed(&body)
}

pub(crate) fn reviews(serial: u64, ids: &[&str]) -> String {
    reviews_for(serial, env!("CARGO_PKG_VERSION"), ids)
}

pub(crate) fn reviews_for(serial: u64, version: &str, ids: &[&str]) -> String {
    let body = serde_json::json!({
        "product": ProductIdentity::ACTIVE.display_name,
        "serial": serial, "version": version, "notes": "https://example.test/notes",
        "files": {}, "claude_models": ids,
    });
    signed(&body.to_string())
}

/// Both signatures of the first stand-in key over `body`.
fn sign(body: &str) -> (Ed25519Signature, SlhDsaSignature) {
    let message = update::signed(body.as_bytes());
    let seed = update::unhex::<32>(ED25519_SEED).expect("seed");
    let ed25519 = Ed25519KeyPair::from_seed_unchecked(&seed).expect("key");
    let secret = update::unhex::<64>(SLH_DSA_SECRET).expect("secret");
    let slh_dsa = SigningKey::<Sha2_128f>::try_from(secret.as_slice()).expect("key");
    (
        ed25519
            .sign(&message)
            .as_ref()
            .try_into()
            .expect("64 bytes"),
        slh_dsa
            .sign(&message)
            .to_bytes()
            .as_slice()
            .try_into()
            .expect("17,088 bytes"),
    )
}

fn sealed(ed25519: &Ed25519Signature, slh_dsa: &SlhDsaSignature, body: &str) -> String {
    String::from_utf8(update::seal(ed25519, slh_dsa, body.as_bytes())).expect("text")
}

fn signed(body: &str) -> String {
    let (ed25519, slh_dsa) = sign(body);
    sealed(&ed25519, &slh_dsa, body)
}

/// The check is FIPS 205's, whatever library made the signature: it takes one NIST published,
/// the second case of its SLH-DSA-SHA2-128f signature generation tests (ACVP
/// `SLH-DSA-sigGen-FIPS205`, group 1: deterministic, no context), kept as that case's public
/// key, message and signature, a line each. That key is the spare stand-in key's second half.
#[test]
fn the_slh_dsa_check_takes_a_signature_nist_published() {
    let mut lines = include_str!("../../fixtures/update/slh-dsa-sha2-128f-siggen-2.txt").lines();
    let mut line = || lines.next().expect("a line").as_bytes();
    let key = update::unhex::<32>(line()).expect("public key");
    let message = update::unhex::<5220>(line()).expect("message");
    let mut signature: SlhDsaSignature = update::unhex(line()).expect("signature");
    assert_eq!(key, ProductIdentity::GATE.update_keys[1].slh_dsa);
    assert!(super::slh_dsa(&key, &message, &signature));
    signature[9000] ^= 1;
    assert!(
        !super::slh_dsa(&key, &message, &signature),
        "one bit changed"
    );
}

#[test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage on Windows or Mac: `cargo test -p kumochi-brain --lib update::tests`"
)]
fn reviewed_models_reopen_only_the_newest_whole_signed_answer_above_the_floor() {
    let scratch = Scratch::trusted("reviewed-models-cache");
    let profile = scratch.dir();
    let folder = profile.join(super::REVIEWS_FOLDER);
    for serial in 1..=3 {
        let bytes = reviews(serial, &[&format!("model-{serial}")]);
        super::keep_reviews(profile, serial, bytes.as_bytes()).unwrap();
    }
    super::clear_others(&profile.join(FOLDER), "");
    let mut state = UpdateState::default();
    assert_eq!(super::reviews(profile, &mut state).unwrap(), ["model-3"]);
    assert_eq!(state.serial, 3, "publication before the settings write");
    let latest = super::REVIEWS
        .iter()
        .map(|name| folder.join(name))
        .find(|path| std::fs::read_to_string(path).unwrap() == reviews(3, &["model-3"]))
        .expect("the signed bytes, not an editable list");
    let tampered = reviews(4, &["model-4"]).replace("model-4", "model-5");
    replace(&latest, tampered.as_bytes());
    assert_eq!(super::reviews(profile, &mut state), None);
    assert_eq!(state.serial, 3, "neither tampered nor replayed");
    replace(&latest, reviews(3, &["model-3"]).as_bytes());
    state.serial = 4;
    assert!(
        super::reviews(profile, &mut state).is_none(),
        "older reader advanced the serial"
    );
}

#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage on Windows or Mac: `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn reviewed_models_saved_before_settings_also_fence_an_older_install_offer() {
    let scratch = Scratch::trusted("reviewed-models-install");
    let server = Server::start(vec![served("abcdef")]);
    let file = named(&server.base.join("file").unwrap(), b"abcdef");
    fetch(&source(&server), &scratch, &file, 6).await.unwrap();
    let folder = scratch.dir().join(FOLDER);
    assert!(super::kept(&folder, 0).is_some());
    super::keep_reviews(scratch.dir(), 2, reviews(2, &["claude-next"]).as_bytes()).unwrap();
    assert_eq!(scratch.config().update_state().serial, 0);
    assert_eq!(installed(&scratch, Install::Start), None);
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
        place: || true,
    }
}

/// The request names the address and nothing about the copy: no version, system, language,
/// cookie, query, referrer or cache header. A header added to it fails here.
#[tokio::test]
async fn the_request_is_the_same_from_every_copy_and_its_answer_is_read() {
    let mut server = Server::start(vec![served(&answer(3, "9.0.0"))]);
    let (read, signed) = source(&server).check(0, WITHIN).await.expect("an answer");
    assert_eq!(
        (read.serial, read.version.to_string()),
        (3, "9.0.0".to_owned())
    );
    assert_eq!(signed, answer(3, "9.0.0").into_bytes(), "as it was signed");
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
/// key signed, a file with only one of a key's two signatures over it, and an answer older than
/// one the profile accepted. The file over the limit never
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
    // The key's signatures over this body and over another, a real one of each kind beside a
    // wrong one of the other.
    let (_, body) = good.split_once('\n').expect("a signature line");
    let (ed25519, slh_dsa) = sign(body);
    let (other_ed25519, other_slh_dsa) = sign("another body");
    assert_eq!(sealed(&ed25519, &slh_dsa, body), good);
    let ed25519_alone = sealed(&ed25519, &other_slh_dsa, body);
    let slh_dsa_alone = sealed(&other_ed25519, &slh_dsa, body);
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
        (served(&ed25519_alone), 0, Refusal::Signature.into()),
        (served(&slh_dsa_alone), 0, Refusal::Signature.into()),
        (served(&good), 4, Refusal::Replayed.into()),
    ];
    for (reply, accepted, error) in cases {
        let server = Server::start(vec![reply]);
        let result = source(&server).check(accepted, WITHIN).await;
        assert_eq!(result.map(|(answer, _)| answer.serial), Err(error));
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
    let (read, _) = source(&server).check(0, WITHIN).await.expect("followed");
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

/// Fetches `file` into `scratch` as a brain would for an answer with serial 1 that offers it as
/// 9.0.0, taking at most `most` bytes.
async fn fetch(
    source: &Source,
    scratch: &Scratch,
    file: &File,
    most: u64,
) -> Result<(), DownloadError> {
    fetch_into(source, scratch.dir(), file, most).await
}

/// [`fetch`] into the profile whose data folder is `data`.
async fn fetch_into(
    source: &Source,
    data: &std::path::Path,
    file: &File,
    most: u64,
) -> Result<(), DownloadError> {
    let (progress, _) = watch::channel(Progress {
        phase: FetchPhase::Verifying,
        done: 0,
        total: 0,
    });
    let (folder, signed) = (data.join(FOLDER), offer(1, "9.0.0", file));
    source
        .download(folder, file, signed.as_bytes(), most, &progress)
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

/// The clean-up removes other files' folders and nothing else. What else is kept beside them
/// in `updates`, a file or a folder whose name isn't a SHA-256, is still there after a fetch
/// that asked for the file and after one that found it whole.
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
    let beside = folder.join("beside");
    std::fs::write(&beside, b"kept").expect("a file that is no download's");
    let apart = folder.join("apart");
    drop(crate::platform::create_model_dir(&apart).expect("a folder that is no download's"));
    let source = source(&server);
    let file = named(&server.base.join("file").expect("address"), b"abcdef");

    for asked in [1, 1] {
        assert_eq!(fetch(&source, &scratch, &file, 6).await, Ok(()));
        assert_eq!(server.accepted.load(Ordering::SeqCst), asked);
        assert_eq!(std::fs::read(&beside).expect("kept"), b"kept");
        assert!(apart.exists(), "a folder that is no download's went");
        assert!(!other.exists(), "another file's folder stays");
    }
}

/// A file that was fetched whole goes with its folder when the next one is fetched: one release
/// after another must not each leave its installer behind.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn a_whole_older_file_goes_when_the_next_one_is_fetched() {
    let server = Server::start(vec![served("abcdef"), served("uvwxyz")]);
    let scratch = Scratch::trusted("update-older-whole");
    let source = source(&server);
    let address = server.base.join("file").expect("address");
    let older = held(&scratch, b"abcdef").0;
    assert_eq!(
        fetch(&source, &scratch, &named(&address, b"abcdef"), 6).await,
        Ok(())
    );
    assert!(older.exists(), "fetched whole");
    assert_eq!(
        fetch(&source, &scratch, &named(&address, b"uvwxyz"), 6).await,
        Ok(())
    );
    let folder = older.parent().expect("its folder");
    assert!(!folder.exists(), "the older file stays");
    assert!(held(&scratch, b"uvwxyz").0.exists());
}

/// Puts `bytes` where the kept file `path` is, as another program of this account could: the
/// kept one is sealed, so it goes first, and what replaces it is sealed as it was.
pub(crate) fn replace(path: &std::path::Path, bytes: &[u8]) {
    let kept = std::fs::metadata(path).expect("the file").permissions();
    std::fs::remove_file(path).expect("removed");
    std::fs::write(path, bytes).expect("other bytes");
    std::fs::set_permissions(path, kept).expect("as it was");
}

/// What an install finds in `scratch`, asked as `asked`: where the installer it would run is and
/// what the handle it is given reads, or none when it runs nothing. Each call reads the
/// settings afresh, as each start does.
fn installed(scratch: &Scratch, asked: Install) -> Option<(PathBuf, Vec<u8>)> {
    use std::io::{Read as _, Seek as _};

    let lock = scratch
        .dir()
        .join(kumochi_protocol::constants::SESSION_LOCK);
    let profile = crate::profile_lock(&lock).expect("the profile");
    let mut ran = None;
    let started = install(
        &scratch.config(),
        &profile,
        asked,
        |path, mut held, _lock| {
            let mut bytes = Vec::new();
            held.rewind()?;
            held.read_to_end(&mut bytes)?;
            ran = Some((path.to_owned(), bytes));
            Ok(())
        },
    );
    assert_eq!(started, ran.is_some());
    ran
}

/// Keeps `change` in the settings of `scratch`.
fn keep(scratch: &Scratch, change: impl FnOnce(&crate::config::Config) -> crate::config::Pending) {
    change(&scratch.config()).write().expect("written");
}

/// The moment of use. The installer runs for the file the signed offer names, from the handle
/// that was hashed, and is started twice for one file and no more. It doesn't run with the
/// switch off unless the person pressed Restart to update, for an offer older than an answer
/// the profile accepted since, for an offer that isn't signed, for a version that isn't higher
/// than this copy's, or for a file that isn't what the offer names any more. Without the
/// offer's check anything a profile holds would be run; without the count a failing installer
/// would run at every start.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn the_installer_runs_only_for_the_file_the_signed_offer_names() {
    let server = Server::start(vec![served("abcdef")]);
    let scratch = Scratch::trusted("update-install");
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    assert_eq!(fetch(&source(&server), &scratch, &file, 6).await, Ok(()));
    let (whole, kept_offer) = (
        held(&scratch, b"abcdef").0,
        scratch.dir().join(FOLDER).join(OFFER),
    );
    let runs = Some((whole.clone(), b"abcdef".to_vec()));
    let state = |serial, tried: Option<u8>| UpdateState {
        serial,
        tried: tried.map(|tries| (file.sha256.clone(), tries)),
        ..UpdateState::default()
    };
    let switch = |on| {
        keep(&scratch, |config| {
            let op = kumochi_protocol::message::SettingsOp::SetAutoUpdate(on);
            config.stage(op).expect("staged")
        });
    };
    let left = |serial, tried| {
        keep(&scratch, |config| {
            config.stage_update(&state(serial, tried)).expect("staged")
        });
    };

    switch(false);
    assert_eq!(
        installed(&scratch, Install::Start),
        None,
        "the switch is off"
    );
    assert_eq!(installed(&scratch, Install::Pressed), runs);
    switch(true);
    assert_eq!(installed(&scratch, Install::Start), runs);
    assert_eq!(scratch.config().update_state(), state(0, Some(MAX_TRIES)));
    assert_eq!(installed(&scratch, Install::Pressed), None, "a third time");
    left(1, Some(MAX_TRIES - 1));
    assert_eq!(
        installed(&scratch, Install::Start),
        runs,
        "the offer's serial"
    );
    left(2, None);
    assert_eq!(installed(&scratch, Install::Start), None, "an older offer");

    left(0, None);
    let signed = std::fs::read(&kept_offer).expect("the offer");
    replace(&kept_offer, &signed.to_ascii_uppercase());
    assert_eq!(installed(&scratch, Install::Start), None, "not signed");
    let sealed = std::fs::metadata(&kept_offer)
        .expect("the offer")
        .permissions();
    std::fs::remove_file(&kept_offer).expect("removed");
    assert_eq!(installed(&scratch, Install::Start), None, "no offer");
    std::fs::write(&kept_offer, &signed).expect("put back");
    std::fs::set_permissions(&kept_offer, sealed).expect("as it was");
    replace(&whole, b"abcdeX");
    assert_eq!(installed(&scratch, Install::Start), None, "other bytes");
    assert_eq!(
        scratch.config().update_state(),
        state(0, None),
        "not counted"
    );
}

/// A copy of exactly the version its offer names is what that file installs. It runs no
/// installer and uses up the file's tries, with the switch on or off and whether or not a try
/// was counted before, so an older copy that a person puts back doesn't install the same file
/// again, at a start or pressed. Without it that copy's first start would bring back the
/// version the person just left. A copy above the offered version skipped that file and
/// leaves its tries as they are: counted there, an older copy would be kept from a file
/// nothing ever installed.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn a_file_that_was_installed_is_not_installed_again_by_an_older_copy() {
    let server = Server::start(vec![served("abcdef")]);
    let scratch = Scratch::trusted("update-installed");
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    assert_eq!(fetch(&source(&server), &scratch, &file, 6).await, Ok(()));
    let kept_offer = scratch.dir().join(FOLDER).join(OFFER);
    let older = std::fs::read(&kept_offer).expect("the offer an older copy took");
    let tries = || scratch.config().update_state().tried;
    let used_up = Some((file.sha256.clone(), MAX_TRIES));
    for on in [false, true] {
        keep(&scratch, |config| {
            let op = kumochi_protocol::message::SettingsOp::SetAutoUpdate(on);
            config.stage(op).expect("staged")
        });
        keep(&scratch, |config| {
            let none = UpdateState::default();
            config.stage_update(&none).expect("staged")
        });
        let own = super::running().to_string();
        let mut counted = None;
        for pressed in [false, true] {
            if pressed {
                assert!(installed(&scratch, Install::Pressed).is_some(), "installed");
                counted = Some((file.sha256.clone(), 1));
            }
            // The offer as a copy above its version reads it, then as the installed copy does.
            for (version, left) in [("0.0.1", &counted), (own.as_str(), &used_up)] {
                replace(&kept_offer, offer(1, version, &file).as_bytes());
                assert_eq!(installed(&scratch, Install::Start), None, "{version}");
                assert_eq!(tries(), *left, "{version}, switch {on}, pressed {pressed}");
            }
            replace(&kept_offer, &older);
            if !pressed {
                keep(&scratch, |config| {
                    let none = UpdateState::default();
                    config.stage_update(&none).expect("staged")
                });
            }
        }
        for asked in [Install::Start, Install::Pressed] {
            assert_eq!(installed(&scratch, asked), None, "an older copy, {asked:?}");
        }
        assert_eq!(tries(), used_up);
    }
}

/// Delete everything comes first. While an erase is owed, whichever it does with the speech
/// models, or its markers can't be read as one erase, neither a start nor Restart to update
/// runs the installer, and no try is counted. Without the look at the marker in `install` a
/// newer version's Setup would run before the erase the person asked for.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn nothing_is_installed_while_an_erase_is_owed() {
    use crate::erase::Models;

    let server = Server::start(vec![served("abcdef"), served("abcdef")]);
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    for (first, then) in [
        (Models::Keep, Models::Remove),
        (Models::Remove, Models::Keep),
    ] {
        let scratch = Scratch::trusted("update-erase-owed");
        assert_eq!(fetch(&source(&server), &scratch, &file, 6).await, Ok(()));
        for (models, why) in [(first, "an erase is owed"), (then, "two erases at once")] {
            let lock = scratch
                .dir()
                .join(kumochi_protocol::constants::SESSION_LOCK);
            let profile = crate::profile_lock(&lock).expect("the profile");
            crate::erase::mark_profile(&profile, models).expect("marked");
            drop(profile);
            for asked in [Install::Start, Install::Pressed] {
                assert_eq!(installed(&scratch, asked), None, "{why}, {first:?} first");
            }
        }
        let counted = scratch.config().update_state().tried;
        assert_eq!(counted, None, "a try was counted");
    }
}

/// A pressed install that fails opens Kumochi again as it was, and that start installs nothing
/// by itself: the file's other try is a later start's, when a full disk may have room again.
/// Without the mark one press would spend both tries in a row. A press that installed, and one
/// with the switch off, when no start installs by itself, mark nothing.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn the_start_after_a_press_that_did_not_install_installs_nothing() {
    let server = Server::start(vec![served("abcdef")]);
    let scratch = Scratch::trusted("update-pressed");
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    assert_eq!(fetch(&source(&server), &scratch, &file, 6).await, Ok(()));
    let failed = || {
        let lock = scratch
            .dir()
            .join(kumochi_protocol::constants::SESSION_LOCK);
        let profile = crate::profile_lock(&lock).expect("the profile");
        let refused =
            |_: &std::path::Path, _: &std::fs::File, _| Err(std::io::ErrorKind::Other.into());
        install(&scratch.config(), &profile, Install::Pressed, refused)
    };
    let tries = || {
        scratch
            .config()
            .update_state()
            .tried
            .map(|(_, tries)| tries)
    };
    let fresh = |on| {
        keep(&scratch, |config| {
            let op = kumochi_protocol::message::SettingsOp::SetAutoUpdate(on);
            config.stage(op).expect("staged")
        });
        keep(&scratch, |config| {
            let none = UpdateState::default();
            config.stage_update(&none).expect("staged")
        });
    };

    assert!(!failed(), "the installer didn't run");
    assert_eq!(
        installed(&scratch, Install::Start),
        None,
        "the start that opens Kumochi again"
    );
    assert_eq!(tries(), Some(1), "the other try is kept");
    assert!(installed(&scratch, Install::Start).is_some(), "a later one");
    fresh(true);
    assert!(installed(&scratch, Install::Pressed).is_some());
    assert!(
        installed(&scratch, Install::Start).is_some(),
        "it installed"
    );
    fresh(false);
    assert!(!failed(), "with the switch off");
    fresh(true);
    assert!(installed(&scratch, Install::Start).is_some(), "switched on");
}

/// On the Mac the one-shot's profile lock is custody's, lent. Under it an install counts its
/// try in that profile and waits for an erase owed there, as under the lock file elsewhere:
/// a loan that named another folder would count nothing and install over an owed erase.
#[tokio::test]
#[cfg(target_os = "macos")]
async fn an_install_under_custodys_lock_counts_its_try_and_waits_for_an_erase() {
    use std::os::unix::fs::DirBuilderExt as _;

    use crate::startup::custody::SessionCustody;

    let server = Server::start(vec![served("abcdef")]);
    let scratch = Scratch::trusted("update-custody");
    let mut private = std::fs::DirBuilder::new();
    private.mode(0o700).create(scratch.dir()).expect("private");
    let custody = SessionCustody::bootstrap_at(scratch.dir()).expect("custody");
    let profile = custody.lend_fixture().expect("its loan");
    let data = profile.data_dir();
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    assert_eq!(fetch_into(&source(&server), data, &file, 6).await, Ok(()));
    let config = || {
        crate::config::Config::load(
            Some(data.to_owned()),
            kumochi_protocol::message::ThreadId(1),
        )
    };
    let ran = |asked| install(&config(), &profile, asked, |_, _, _| Ok(()));
    assert!(ran(Install::Start));
    let once = Some((file.sha256.clone(), 1));
    assert_eq!(config().update_state().tried, once);
    crate::erase::mark_profile(&profile, crate::erase::Models::Keep).expect("marked");
    assert!(!ran(Install::Pressed), "an erase is owed");
    assert_eq!(config().update_state().tried, once, "a try was counted");
}

/// One owner until Setup ends. The installer is given the lock to inherit, and while anything
/// holds it a start counts no try and runs nothing, pressed or not. Once it is let go the next
/// start installs. Without the lock a second start would run a second Setup beside the first
/// and spend the file's last try.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn a_start_while_the_installer_lives_counts_nothing_and_runs_nothing() {
    let server = Server::start(vec![served("abcdef")]);
    let scratch = Scratch::trusted("update-one-owner");
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    assert_eq!(fetch(&source(&server), &scratch, &file, 6).await, Ok(()));
    let lock = scratch
        .dir()
        .join(kumochi_protocol::constants::SESSION_LOCK);
    let profile = crate::profile_lock(&lock).expect("the profile");
    let mut setup = None;
    let started = install(&scratch.config(), &profile, Install::Start, |_, _, lock| {
        setup = Some(lock);
        Ok(())
    });
    assert!(started && setup.is_some(), "the first start installs");
    drop(profile);

    let once = scratch.config().update_state();
    assert_eq!(once.tried, Some((file.sha256.clone(), 1)));
    for asked in [Install::Start, Install::Pressed] {
        assert_eq!(installed(&scratch, asked), None, "while Setup lives");
    }
    assert_eq!(scratch.config().update_state(), once, "a try was counted");
    drop(setup);
    assert!(installed(&scratch, Install::Start).is_some(), "Setup ended");
}

/// The signed offer and the installer's folder go through the storage a download uses. An
/// offer that is another name of a file outside is replaced, never written into; the offer is
/// put in place whole, with nothing left beside it; and a file whose folder is a link to one
/// outside is neither called ready nor run. With a plain write the file outside would get the
/// offer's bytes, and with a look at the file alone the link's folder would pass.
#[tokio::test]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    ignore = "needs protected model storage, which only Windows and the Mac have; there: \
              `cargo test -p kumochi-brain --lib update::tests`"
)]
async fn the_offer_and_the_installers_folder_go_through_no_link() {
    let server = Server::start(vec![served("abcdef")]);
    let scratch = Scratch::trusted("update-offer-linked");
    let source = source(&server);
    let file = named(&server.base.join("file").expect("address"), b"abcdef");
    assert_eq!(fetch(&source, &scratch, &file, 6).await, Ok(()));
    let folder = scratch.dir().join(FOLDER);
    let (kept_offer, outside) = (folder.join(OFFER), scratch.dir().join("outside"));
    let signed = std::fs::read(&kept_offer).expect("the offer");

    std::fs::write(&outside, b"not Kumochi's").expect("a file outside");
    std::fs::remove_file(&kept_offer).expect("removed");
    std::fs::hard_link(&outside, &kept_offer).expect("another name for it");
    let again = fetch(&source, &scratch, &file, 6).await;
    let refused = Err(DownloadError::ModelPath);
    assert!(again.is_ok() || again == refused, "{again:?}");
    let other = std::fs::read(&outside).expect("the file outside");
    assert_eq!(other, b"not Kumochi's", "written through the offer's name");
    std::fs::remove_file(&kept_offer).expect("removed");
    assert_eq!(fetch(&source, &scratch, &file, 6).await, Ok(()));
    assert_eq!(std::fs::read(&kept_offer).expect("the offer"), signed);
    assert!(
        !folder.join(format!("{OFFER}.part")).exists(),
        "a part stays"
    );
    assert!(super::kept(&folder, 0).is_some(), "whole and offered");

    let (own, moved) = (folder.join(&file.sha256), scratch.dir().join("moved"));
    std::fs::rename(&own, &moved).expect("moved outside");
    crate::platform::test_symlink_dir(&moved, &own).expect("a link of the test's own");
    assert!(super::kept(&folder, 0).is_none(), "ready behind a link");
    assert_eq!(
        installed(&scratch, Install::Start),
        None,
        "run behind a link"
    );
    assert_eq!(scratch.config().update_state().tried, None, "counted");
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

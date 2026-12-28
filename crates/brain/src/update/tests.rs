//! The check against a server of the test's own on `127.0.0.1:0`. Nothing leaves the machine.

use std::sync::atomic::Ordering;
use std::time::Duration;

use kumochi_protocol::constants::ProductIdentity;
use kumochi_protocol::update::{self, MAX_BYTES, Refusal, Signature};
use ring::signature::Ed25519KeyPair;

use super::{CheckError, Source, system};
pub(crate) use crate::voice::download::tests::{Reply, Server};

/// The secret key of RFC 8032's first Ed25519 test vector, printed there. Its public half is the
/// first stand-in key that Dev and Gate builds trust.
const SEED: &[u8] = b"9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
/// Long enough for a loopback answer, short enough to watch a deadline pass.
const WITHIN: Duration = Duration::from_secs(5);

/// A signed answer for this build's edition and system, as the file a server sends.
pub(crate) fn answer(serial: u64, version: &str) -> String {
    let body = format!(
        r#"{{"product":"{}","serial":{serial},"version":"{version}","notes":"https://example.test/notes","files":{{"{}":{{"url":"https://example.test/file","size":1,"sha256":"{}"}}}},"claude_models":[]}}"#,
        ProductIdentity::ACTIVE.display_name,
        system(),
        "ab".repeat(32),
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

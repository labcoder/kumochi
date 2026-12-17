use std::net::SocketAddr;

use kumochi_protocol::preview::MAX_URL_BYTES;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// A loopback HTTP fixture: the only address these tests may reach.
struct Fixture {
    addr: SocketAddr,
}

impl Fixture {
    async fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("loopback port 0");
        let addr = listener.local_addr().expect("a bound address");
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0_u8; 2048];
                    let read = stream.read(&mut buf).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..read]);
                    let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    stream.write_all(route(&path, addr).as_bytes()).await.ok();
                    stream.shutdown().await.ok();
                });
            }
        });
        Self { addr }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.addr.port())
    }

    fn fetcher(&self) -> Fetcher {
        Fetcher::fixture(self.addr)
    }
}

fn response(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn html(body: &str) -> String {
    response("200 OK", "Content-Type: text/html; charset=utf-8\r\n", body)
}

const PAGE: &str = concat!(
    r#"<html><head><meta property="og:title" content="Kumochi &amp; friends">"#,
    r#"<meta property="og:description" content="A local-first presence."></head></html>"#
);

fn route(path: &str, addr: SocketAddr) -> String {
    match path {
        "/ok" => html(PAGE),
        "/redirect" => response("302 Found", "Location: /ok\r\n", ""),
        "/redirect-blocked" => response(
            "302 Found",
            "Location: http://169.254.169.254/latest/meta-data/\r\n",
            "",
        ),
        "/redirect-port" => response("302 Found", "Location: http://127.0.0.1:1/ok\r\n", ""),
        "/redirect-elsewhere" => {
            response("302 Found", &format!("Location: http://{addr}/ok\r\n"), "")
        }
        "/loop" => response("302 Found", "Location: /loop\r\n", ""),
        "/no-location" => response("302 Found", "", ""),
        "/big" => response(
            "200 OK",
            "Content-Type: text/html\r\n",
            &"a".repeat(MAX_BODY_BYTES + 1),
        ),
        "/big-close" => format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{}",
            "a".repeat(MAX_BODY_BYTES + 1)
        ),
        "/no-og" => html("<html><head><title>No graph</title></head></html>"),
        "/plain" => response("200 OK", "Content-Type: text/plain\r\n", PAGE),
        "/empty" => html(""),
        "/error" => response("500 Internal Server Error", "", "no"),
        _ => response("404 Not Found", "", ""),
    }
}

#[tokio::test]
async fn a_preview_reads_the_open_graph_text() {
    let fixture = Fixture::start().await;
    let text = fixture.fetcher().load(&fixture.url("/ok")).await;
    assert_eq!(
        text,
        Ok(PreviewText {
            title: Some("Kumochi & friends".into()),
            description: Some("A local-first presence.".into()),
        })
    );
}

#[tokio::test]
async fn a_redirect_is_followed() {
    let fixture = Fixture::start().await;
    let text = fixture.fetcher().load(&fixture.url("/redirect")).await;
    assert_eq!(
        text.map(|text| text.title),
        Ok(Some("Kumochi & friends".into()))
    );
    let text = fixture
        .fetcher()
        .load(&fixture.url("/redirect-elsewhere"))
        .await;
    assert_eq!(
        text.map(|text| text.title),
        Ok(Some("Kumochi & friends".into()))
    );
}

#[tokio::test]
async fn a_redirect_to_a_blocked_address_is_refused() {
    let fixture = Fixture::start().await;
    let fetcher = fixture.fetcher();
    for path in ["/redirect-blocked", "/redirect-port", "/loop"] {
        assert_eq!(
            fetcher.load(&fixture.url(path)).await,
            Err(PreviewFailure::Refused),
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_private_or_loopback_address_is_refused() {
    let fixture = Fixture::start().await;
    let fetcher = fixture.fetcher();
    for url in [
        "http://10.0.0.1/".to_owned(),
        "http://127.0.0.2:1/".to_owned(),
        "http://169.254.169.254/latest/meta-data/".to_owned(),
        "http://192.168.1.1/".to_owned(),
        format!("http://[::1]:{}/ok", fixture.addr.port()),
        format!("http://[fe80::1]:{}/ok", fixture.addr.port()),
    ] {
        assert_eq!(
            fetcher.load(&url).await,
            Err(PreviewFailure::Refused),
            "{url}"
        );
    }
}

#[tokio::test]
async fn a_fetcher_without_a_fixture_refuses_loopback() {
    assert_eq!(
        Fetcher::new().load("http://127.0.0.1:9/").await,
        Err(PreviewFailure::Refused)
    );
}

#[tokio::test]
async fn an_oversize_page_is_too_large() {
    let fixture = Fixture::start().await;
    let fetcher = fixture.fetcher();
    for path in ["/big", "/big-close"] {
        assert_eq!(
            fetcher.load(&fixture.url(path)).await,
            Err(PreviewFailure::TooLarge),
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_page_without_open_graph_text_is_empty() {
    let fixture = Fixture::start().await;
    let fetcher = fixture.fetcher();
    for path in ["/no-og", "/plain", "/empty"] {
        assert_eq!(
            fetcher.load(&fixture.url(path)).await,
            Err(PreviewFailure::Empty),
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_failed_response_and_a_malformed_redirect_fail() {
    let fixture = Fixture::start().await;
    let fetcher = fixture.fetcher();
    for path in ["/error", "/no-location", "/missing"] {
        assert_eq!(
            fetcher.load(&fixture.url(path)).await,
            Err(PreviewFailure::Failed),
            "{path}"
        );
    }
}

#[tokio::test]
async fn only_plain_web_links_without_credentials_are_previewed() {
    let fetcher = Fetcher::new();
    for url in [
        "file:///etc/passwd",
        "mailto:someone@example.com",
        "ftp://example.com/",
        "javascript:alert(1)",
        "https://user:password@example.com/",
        "",
        "#anchor",
    ] {
        assert_eq!(
            fetcher.load(url).await,
            Err(PreviewFailure::Refused),
            "{url}"
        );
    }
    let long = format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES));
    assert_eq!(fetcher.load(&long).await, Err(PreviewFailure::Refused));
}

#[test]
fn special_addresses_are_refused() {
    let refused = [
        "127.0.0.1",
        "127.255.255.254",
        "10.1.2.3",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.1.1",
        "169.254.169.254",
        "0.0.0.0",
        "0.1.2.3",
        "100.64.0.1",
        "192.0.2.1",
        "198.18.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "fe80::1",
        "fc00::1",
        "fd12:3456::1",
        "fec0::1",
        "ff02::1",
        "2001:db8::1",
        "2002:0a00:0001::",
        "2001:0:1::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "64:ff9b::a00:1",
    ];
    let allowed = [
        "8.8.8.8",
        "1.1.1.1",
        "93.184.216.34",
        "11.0.0.1",
        "172.32.0.1",
        "192.169.0.1",
        "100.128.0.1",
        "2606:4700:4700::1111",
        "2001:4860:4860::8888",
        "64:ff9b::808:808",
    ];
    for ip in refused {
        assert!(special(ip.parse().unwrap()), "{ip}");
    }
    for ip in allowed {
        assert!(!special(ip.parse().unwrap()), "{ip}");
    }
}

#[test]
fn local_names_are_refused_whatever_dns_says() {
    for name in ["localhost", "LOCALHOST", "a.localhost", "x.y.LocalHost"] {
        assert!(local_name(name), "{name}");
    }
    for name in ["example.com", "localhost.example.com", "notlocalhost"] {
        assert!(!local_name(name), "{name}");
    }
}

#[test]
fn open_graph_reads_the_first_title_and_description() {
    let text = open_graph(concat!(
        "<META NAME='og:title' CONTENT='First &amp; best'>",
        r#"<meta property="og:title" content="Second">"#,
        "<meta property=og:description content=Plain>",
        r#"<meta property="og:image" content="https://example.com/i.png">"#,
    ));
    assert_eq!(
        text,
        PreviewText {
            title: Some("First & best".into()),
            description: Some("Plain".into()),
        }
    );
    assert!(open_graph("<p>Nothing here</p>").is_empty());
    assert!(open_graph("<meta property=\"og:title\">").is_empty());
}

#[test]
fn open_graph_text_is_cleaned_and_bounded() {
    assert_eq!(clean("  a\n\t b  ", 20), "a b");
    assert_eq!(clean("a\u{0}b\u{7}c", 20), "a b c");
    assert_eq!(clean("&#65;&#x42;&quot;&apos;&nbsp;c", 20), "AB\"' c");
    assert_eq!(clean("&unknown; &amp", 20), "&unknown; &amp");
    assert_eq!(clean(&"é".repeat(10), 3), "ééé");
    let long = format!(
        "{}<meta property=\"og:title\" content=\"{}\">",
        "<meta property=\"og:description\" content=\"kept\">",
        "t".repeat(MAX_TITLE_CHARS + 10)
    );
    let text = open_graph(&long);
    assert_eq!(text.title.as_ref().map(String::len), Some(MAX_TITLE_CHARS));
    assert_eq!(text.description, Some("kept".into()));
}

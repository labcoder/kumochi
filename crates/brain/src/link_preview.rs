//! Link previews: one bounded GET for a link the user asked to preview, reading only the page's
//! Open Graph title and description. Every address, before connecting and again on every
//! redirect, must be public: private, loopback, link-local and the rest of the special ranges
//! are refused, after DNS resolution too.
//!
//! The URL and the page's text are the user's content: no log line or error carries either.

#[cfg(test)]
mod tests;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use kumochi_protocol::preview::{
    MAX_DESCRIPTION_CHARS, MAX_TITLE_CHARS, PreviewFailure, PreviewText,
};
use reqwest::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_TYPE, LOCATION, USER_AGENT};
use reqwest::redirect::Policy;
use url::{Host, Url};

/// The most redirects one preview follows.
const MAX_REDIRECTS: usize = 5;
/// The most bytes one preview reads.
const MAX_BODY_BYTES: usize = 256 * 1024;
/// How long one preview may take, connection included.
const TOTAL: Duration = Duration::from_secs(10);
/// How long one connection may take.
const CONNECT: Duration = Duration::from_secs(5);

/// Loads one link's preview.
pub(crate) struct Fetcher {
    /// Tests reach only their own loopback fixture, at exactly this address.
    #[cfg(test)]
    fixture: Option<SocketAddr>,
}

impl Fetcher {
    pub(crate) const fn new() -> Self {
        Self {
            #[cfg(test)]
            fixture: None,
        }
    }

    /// A fetcher whose only reachable address, besides the public internet, is `fixture`:
    /// tests bind a listener on `127.0.0.1:0` and talk to it.
    #[cfg(test)]
    fn fixture(fixture: SocketAddr) -> Self {
        Self {
            fixture: Some(fixture),
        }
    }

    /// Loads the Open Graph title and description of `url`.
    ///
    /// # Errors
    /// Refuses a URL that isn't http(s) without credentials, an address that isn't public, or a
    /// redirect to either; fails on transport errors and timeouts; refuses a page over the body
    /// bound; and reports no preview when the page gives neither field.
    pub(crate) async fn load(&self, url: &str) -> Result<PreviewText, PreviewFailure> {
        match tokio::time::timeout(TOTAL, self.follow(url)).await {
            Ok(result) => result,
            Err(_) => Err(PreviewFailure::Failed),
        }
    }

    async fn follow(&self, url: &str) -> Result<PreviewText, PreviewFailure> {
        let mut url = parse(url)?;
        for _ in 0..=MAX_REDIRECTS {
            let client = self.client(&url).await?;
            let response = client
                .get(url.clone())
                .header(ACCEPT, "text/html,application/xhtml+xml")
                // No decompression is built in, so the page is read as sent.
                .header(ACCEPT_ENCODING, "identity")
                .header(USER_AGENT, kumochi_protocol::constants::HTTP_USER_AGENT)
                .send()
                .await
                .map_err(|_| PreviewFailure::Failed)?;
            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or(PreviewFailure::Failed)?;
                url = checked(url.join(location).map_err(|_| PreviewFailure::Refused)?)?;
                continue;
            }
            if !response.status().is_success() {
                return Err(PreviewFailure::Failed);
            }
            return read(response).await;
        }
        Err(PreviewFailure::Refused)
    }

    /// The client for one hop: no proxy, no automatic redirect, and a domain pinned to the one
    /// checked address, so a second resolution can't change where it connects.
    async fn client(&self, url: &Url) -> Result<reqwest::Client, PreviewFailure> {
        let host = url.host_str().ok_or(PreviewFailure::Refused)?;
        let port = url.port_or_known_default().ok_or(PreviewFailure::Refused)?;
        let pin = self
            .pin(url.host().ok_or(PreviewFailure::Refused)?, host, port)
            .await?;
        #[cfg(test)]
        let builder = reqwest::Client::builder();
        #[cfg(not(test))]
        let builder =
            crate::platform::native_http_builder(crate::platform::TrustDiagnostics::Quiet)
                .map_err(|_| PreviewFailure::Failed)?;
        let builder = builder
            .no_proxy()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(CONNECT)
            .timeout(TOTAL);
        let builder = match pin {
            Some(addr) => builder.resolve(host, addr),
            None => builder,
        };
        builder.build().map_err(|_| PreviewFailure::Failed)
    }

    /// Checks the address `host:port` would reach, and returns the one a domain is pinned to.
    async fn pin(
        &self,
        host: Host<&str>,
        name: &str,
        port: u16,
    ) -> Result<Option<SocketAddr>, PreviewFailure> {
        match host {
            Host::Ipv4(ip) => self.check(SocketAddr::new(ip.into(), port)).map(|()| None),
            Host::Ipv6(ip) => self.check(SocketAddr::new(ip.into(), port)).map(|()| None),
            Host::Domain(_) => {
                if local_name(name) {
                    return Err(PreviewFailure::Refused);
                }
                let addresses = tokio::net::lookup_host((name, port))
                    .await
                    .map_err(|_| PreviewFailure::Failed)?
                    .collect::<Vec<_>>();
                let first = *addresses.first().ok_or(PreviewFailure::Failed)?;
                // One refused address refuses the name: a server must not pick the private one.
                for address in addresses {
                    self.check(address)?;
                }
                Ok(Some(first))
            }
        }
    }

    #[cfg_attr(
        not(test),
        expect(
            clippy::unused_self,
            reason = "a fetcher's only state is the loopback fixture tests may reach"
        )
    )]
    fn check(&self, address: SocketAddr) -> Result<(), PreviewFailure> {
        #[cfg(test)]
        if self.fixture == Some(address) {
            return Ok(());
        }
        if special(address.ip()) {
            Err(PreviewFailure::Refused)
        } else {
            Ok(())
        }
    }
}

/// A URL a preview may request: http(s), a host, no credentials, and within the URL bound.
fn parse(text: &str) -> Result<Url, PreviewFailure> {
    checked(Url::parse(text).map_err(|_| PreviewFailure::Refused)?)
}

fn checked(mut url: Url) -> Result<Url, PreviewFailure> {
    if url.as_str().len() > kumochi_protocol::preview::MAX_URL_BYTES
        || !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(PreviewFailure::Refused);
    }
    // The fragment is never sent, and a preview has no use for it.
    url.set_fragment(None);
    Ok(url)
}

/// Names that mean this machine whatever DNS says.
fn local_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("localhost") || name.to_ascii_lowercase().ends_with(".localhost")
}

/// Whether `ip` is one a preview must never reach: not a globally routable public address.
fn special(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => special_v4(ip),
        IpAddr::V6(ip) => special_v6(ip),
    }
}

fn special_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        // "This network", shared address space (carrier NAT), IETF protocol assignments,
        // benchmarking, and the reserved 240/4.
        || a == 0
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240
}

fn special_v6(ip: Ipv6Addr) -> bool {
    if let Some(embedded) = ip.to_ipv4_mapped() {
        return special_v4(embedded);
    }
    let segments = ip.segments();
    let [a, b, ..] = segments;
    // NAT64's well-known prefix reaches the IPv4 it embeds.
    if a == 0x0064 && b == 0xff9b && segments[2..6] == [0, 0, 0, 0] {
        let embedded = Ipv4Addr::from((u32::from(segments[6]) << 16) | u32::from(segments[7]));
        return special_v4(embedded);
    }
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        // Unique local, link-local and the deprecated site-local.
        || (a & 0xfe00) == 0xfc00
        || (a & 0xffc0) == 0xfe80
        || (a & 0xffc0) == 0xfec0
        // Documentation, Teredo, and 6to4, which embed an IPv4 address or tunnel one.
        || (a == 0x2001 && b == 0x0db8)
        || (a == 0x2001 && b == 0)
        || a == 0x2002
}

/// Reads a bounded HTML response's Open Graph text.
async fn read(response: reqwest::Response) -> Result<PreviewText, PreviewFailure> {
    let html = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or_default().trim())
        .is_some_and(|kind| {
            kind.eq_ignore_ascii_case("text/html")
                || kind.eq_ignore_ascii_case("application/xhtml+xml")
        });
    if !html {
        return Err(PreviewFailure::Empty);
    }
    if response
        .content_length()
        .is_some_and(|len| len > u64::try_from(MAX_BODY_BYTES).expect("the body bound fits u64"))
    {
        return Err(PreviewFailure::TooLarge);
    }
    let mut response = response;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| PreviewFailure::Failed)? {
        if body.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(PreviewFailure::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    let text = open_graph(&String::from_utf8_lossy(&body));
    if text.is_empty() {
        Err(PreviewFailure::Empty)
    } else {
        Ok(text)
    }
}

/// The first `og:title` and `og:description` in `html`, cleaned and bounded.
fn open_graph(html: &str) -> PreviewText {
    let mut text = PreviewText::default();
    let mut at = 0;
    while let Some(start) = find_meta(html, at) {
        let rest = &html[start..];
        let Some(end) = rest.find('>') else { break };
        at = start + end + 1;
        let mut property = None;
        let mut content = None;
        for (name, value) in attributes(&rest[..end]) {
            if name.eq_ignore_ascii_case("property") || name.eq_ignore_ascii_case("name") {
                property.get_or_insert(value);
            } else if name.eq_ignore_ascii_case("content") {
                content.get_or_insert(value);
            }
        }
        let (Some(property), Some(content)) = (property, content) else {
            continue;
        };
        let (field, limit) = if property.eq_ignore_ascii_case("og:title") {
            (&mut text.title, MAX_TITLE_CHARS)
        } else if property.eq_ignore_ascii_case("og:description") {
            (&mut text.description, MAX_DESCRIPTION_CHARS)
        } else {
            continue;
        };
        field.get_or_insert_with(|| clean(content, limit));
    }
    text
}

/// Where a `<meta` tag starts at or after `at`, ASCII case-insensitively.
fn find_meta(html: &str, at: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = at;
    while i + 5 <= bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1..i + 5].eq_ignore_ascii_case(b"meta")
            && bytes
                .get(i + 5)
                .is_none_or(|next| next.is_ascii_whitespace() || *next == b'/' || *next == b'>')
        {
            return Some(i + 5);
        }
        i += 1;
    }
    None
}

/// One tag's attributes, names and values as written, bounded by the tag.
fn attributes(tag: &str) -> Vec<(&str, &str)> {
    let bytes = tag.as_bytes();
    let mut attributes = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'=' | b'/' | b'>')
        {
            i += 1;
        }
        let name = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = "";
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = &tag[start..i];
                i += usize::from(i < bytes.len());
            } else {
                let start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = &tag[start..i];
            }
        }
        if !name.is_empty() {
            attributes.push((name, value));
        }
    }
    attributes
}

/// `value` with its entities decoded, whitespace and controls folded, and at most `limit`
/// characters.
fn clean(value: &str, limit: usize) -> String {
    let decoded = decode_entities(value);
    let mut out = String::with_capacity(decoded.len().min(limit * 4));
    let mut count = 0;
    let mut space = false;
    for c in decoded.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
            continue;
        }
        if space {
            if count >= limit {
                break;
            }
            out.push(' ');
            count += 1;
            space = false;
        }
        if count >= limit {
            break;
        }
        out.push(c);
        count += 1;
    }
    out
}

/// The named and numeric entities an attribute value may hold.
fn decode_entities(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        let end = tail[..tail.len().min(12)].find(';');
        if let Some((c, end)) = end.and_then(|end| entity_char(&tail[1..end]).map(|c| (c, end))) {
            out.push(c);
            rest = &tail[end + 1..];
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn entity_char(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let number = entity.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

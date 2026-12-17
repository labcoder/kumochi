//! Link previews: one bounded GET for a link the user asked to preview, reading only the page's
//! Open Graph title and description. Every address, before connecting and again on every
//! redirect, must be public: private, loopback, link-local and the rest of the special ranges
//! are refused, after DNS resolution too.
//!
//! The URL and the page's text are the user's content: no log line or error carries either.

#[cfg(test)]
mod tests;

#[cfg(test)]
use std::collections::HashMap;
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
    /// Tests shorten the deadline to watch it fire.
    #[cfg(test)]
    total: Option<Duration>,
    /// Tests resolve names to their own addresses instead of asking DNS.
    #[cfg(test)]
    names: Option<HashMap<String, Vec<SocketAddr>>>,
}

impl Fetcher {
    pub(crate) const fn new() -> Self {
        Self {
            #[cfg(test)]
            fixture: None,
            #[cfg(test)]
            total: None,
            #[cfg(test)]
            names: None,
        }
    }

    /// A fetcher whose only reachable address, besides the public internet, is `fixture`:
    /// tests bind a listener on `127.0.0.1:0` and talk to it.
    #[cfg(test)]
    fn fixture(fixture: SocketAddr) -> Self {
        Self {
            fixture: Some(fixture),
            total: None,
            names: None,
        }
    }

    /// The same fetcher with a shorter deadline than the real one.
    #[cfg(test)]
    fn deadline(mut self, total: Duration) -> Self {
        self.total = Some(total);
        self
    }

    /// The same fetcher, resolving `name` to `addresses` instead of asking DNS.
    #[cfg(test)]
    fn named(mut self, name: &str, addresses: Vec<SocketAddr>) -> Self {
        self.names
            .get_or_insert_with(HashMap::new)
            .insert(name.to_owned(), addresses);
        self
    }

    /// Loads the Open Graph title and description of `url`.
    ///
    /// # Errors
    /// Refuses a URL that isn't http(s) without credentials, an address that isn't public, or a
    /// redirect to either; fails on transport errors and timeouts; refuses a page over the body
    /// bound; and reports no preview when the page gives neither field.
    pub(crate) async fn load(&self, url: &str) -> Result<PreviewText, PreviewFailure> {
        // One absolute deadline for the whole preview, redirects included, set through the
        // platform's connect scope: the macOS TLS boundary reads it, and cancels with it.
        let by = tokio::time::Instant::now() + self.total();
        match crate::platform::connect_timeout_at(by, self.follow(url)).await {
            Ok(result) => result,
            Err(_) => Err(PreviewFailure::Failed),
        }
    }

    /// How long one preview may take.
    #[cfg_attr(
        not(test),
        expect(clippy::unused_self, reason = "tests shorten the deadline")
    )]
    fn total(&self) -> Duration {
        #[cfg(test)]
        if let Some(total) = self.total {
            return total;
        }
        TOTAL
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
                // Tests answer from their own table instead of DNS.
                #[cfg(test)]
                let addresses = match self.names.as_ref().and_then(|names| names.get(name)) {
                    Some(addresses) => addresses
                        .iter()
                        .map(|address| SocketAddr::new(address.ip(), port))
                        .collect(),
                    None => lookup(name, port).await?,
                };
                #[cfg(not(test))]
                let addresses = lookup(name, port).await?;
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

/// The addresses `name:port` resolves to.
async fn lookup(name: &str, port: u16) -> Result<Vec<SocketAddr>, PreviewFailure> {
    Ok(tokio::net::lookup_host((name, port))
        .await
        .map_err(|_| PreviewFailure::Failed)?
        .collect())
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
    let mut response = response;
    let mut body = Vec::new();
    // The metadata sits in the head, so a page over the bound is read up to it and parsed,
    // not refused: the bound caps what is kept, not what is shown.
    while body.len() < MAX_BODY_BYTES {
        let Some(chunk) = response.chunk().await.map_err(|_| PreviewFailure::Failed)? else {
            break;
        };
        let take = (MAX_BODY_BYTES - body.len()).min(chunk.len());
        body.extend_from_slice(&chunk[..take]);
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
    while let Some((tag, end)) = next_meta(html, at) {
        at = end;
        let mut property = None;
        let mut content = None;
        for (name, value) in attributes(tag) {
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
        if field.is_none() {
            let cleaned = clean(content, limit);
            if !cleaned.is_empty() {
                *field = Some(cleaned);
            }
        }
    }
    text
}

/// The attributes of the next `<meta` tag at or after `at`, and the offset after it. Comments
/// and the bodies of script and style are not metadata.
fn next_meta(html: &str, at: usize) -> Option<(&str, usize)> {
    let bytes = html.as_bytes();
    let mut i = at;
    loop {
        let lt = i + bytes[i..].iter().position(|b| *b == b'<')?;
        let name = lt + 1;
        if has(bytes, name, b"!--") {
            i = after(bytes, name + 3, b"-->")?;
        } else if has_ci(bytes, name, b"script") {
            i = after_ci(bytes, name, b"</script").unwrap_or(bytes.len());
        } else if has_ci(bytes, name, b"style") {
            i = after_ci(bytes, name, b"</style").unwrap_or(bytes.len());
        } else if has_ci(bytes, name, b"meta")
            && bytes
                .get(name + 4)
                .is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
        {
            let end = tag_end(bytes, name + 4);
            // No closing `>` before the end: the page or its bounded prefix was cut inside the
            // tag, so it is not metadata.
            if end == bytes.len() {
                return None;
            }
            return Some((&html[name + 4..end], end + 1));
        } else {
            i = lt + 1;
        }
    }
}

/// Whether `hay` holds `needle` at `at`.
fn has(hay: &[u8], at: usize, needle: &[u8]) -> bool {
    hay.get(at..at + needle.len()) == Some(needle)
}

/// Whether `hay` holds `needle`, ASCII case-insensitively, at `at`.
fn has_ci(hay: &[u8], at: usize, needle: &[u8]) -> bool {
    hay.get(at..at + needle.len())
        .is_some_and(|part| part.eq_ignore_ascii_case(needle))
}

/// The offset after the first `needle` at or after `at`.
fn after(hay: &[u8], at: usize, needle: &[u8]) -> Option<usize> {
    (at..=hay.len().saturating_sub(needle.len()))
        .find(|&i| has(hay, i, needle))
        .map(|i| i + needle.len())
}

/// The offset after the first `needle` at or after `at`, ASCII case-insensitively.
fn after_ci(hay: &[u8], at: usize, needle: &[u8]) -> Option<usize> {
    (at..=hay.len().saturating_sub(needle.len()))
        .find(|&i| has_ci(hay, i, needle))
        .map(|i| i + needle.len())
}

/// The `>` ending a tag from `from`, ignoring one inside a quoted value.
fn tag_end(bytes: &[u8], from: usize) -> usize {
    let mut quote = None;
    for (i, &b) in bytes.iter().enumerate().skip(from) {
        if quote == Some(b) {
            quote = None;
        } else if quote.is_none() && matches!(b, b'"' | b'\'') {
            quote = Some(b);
        } else if quote.is_none() && b == b'>' {
            return i;
        }
    }
    bytes.len()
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
        // A `>` inside a quoted value can end up here: it ends the tag, and looping on it
        // would never advance.
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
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
        if hidden(c) {
            continue;
        }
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

/// Whether `c` is a format character that could reorder or hide the text around it.
fn hidden(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}'
        | '\u{1D173}'..='\u{1D17A}' | '\u{E0001}' | '\u{E0020}'..='\u{E007F}')
}

/// The named and numeric entities an attribute value may hold, decoded in one pass.
fn decode_entities(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'&' {
            let c = value[i..]
                .chars()
                .next()
                .expect("a char starts at a boundary");
            out.push(c);
            i += c.len_utf8();
            continue;
        }
        // An entity is at most 11 ASCII bytes after the `&`. Searching them by bytes for the
        // `;` never splits a multibyte character, whatever follows the `&`.
        let end = bytes[i + 1..]
            .iter()
            .take(11)
            .position(|b| *b == b';')
            .map(|at| i + 1 + at);
        let decoded = end.and_then(|end| {
            let entity = std::str::from_utf8(&bytes[i + 1..end]).ok()?;
            entity_char(entity).map(|c| (c, end))
        });
        if let Some((c, end)) = decoded {
            out.push(c);
            i = end + 1;
        } else {
            out.push('&');
            i += 1;
        }
    }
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

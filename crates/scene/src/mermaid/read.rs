//! The bounded D1 flowchart reader: a byte cursor over one source and the lexical forms the
//! grammar asks it for, each read forward once or refused with one content-free error code.
//!
//! A reduced port of Pele's flowchart lexer (MIT; the notice is in THIRD-PARTY-NOTICES.md).

use crate::{
    ErrorCode, Text,
    limits::MAX_ID_CHARS,
    record::{Head, NodeShape},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stroke {
    Normal,
    Dotted,
    Thick,
}

/// One link as the source wrote it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub(crate) label: Option<Text>,
    pub(super) stroke: Stroke,
    pub(super) head: Head,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link")
            .field("label", &self.label)
            .field("stroke", &self.stroke)
            .field("head", &self.head)
            .finish()
    }
}

/// Words Pele always reads as keywords, so they can't name a node.
const KEYWORDS: [&str; 10] = [
    "end",
    "subgraph",
    "style",
    "classDef",
    "class",
    "click",
    "linkStyle",
    "flowchart",
    "graph",
    "interpolate",
];

/// A byte cursor over one Mermaid source.
pub(super) struct Reader<'a> {
    pub src: &'a str,
    pub pos: usize,
}

/// The chart in `src`, without the Markdown fence around it or the `---` header above it, whose
/// title and settings draw nothing here.
pub(super) fn chart(src: &str) -> Result<&str, ErrorCode> {
    let mut chart = src.trim();
    if let Some(mark @ ('`' | '~')) = chart.chars().next() {
        let opened = chart.trim_start_matches(mark);
        let fence = chart.len() - opened.len();
        let (language, body) = opened.split_once('\n').ok_or(ErrorCode::Malformed)?;
        if !["", "mermaid"].contains(&language.trim().to_ascii_lowercase().as_str()) {
            return Err(ErrorCode::Unsupported);
        }
        chart = body.trim_end_matches(mark);
        let closed = chart.is_empty() || chart.trim_end_matches([' ', '\t']).ends_with('\n');
        if fence < 3 || body.len() - chart.len() < fence || !closed {
            return Err(ErrorCode::Malformed);
        }
        chart = chart.trim_start();
    }
    let Some(("---", header)) = chart
        .split_once('\n')
        .map(|(line, rest)| (line.trim_end(), rest))
    else {
        return Ok(chart);
    };
    let mut end = 0;
    for line in header.split_inclusive('\n') {
        end += line.len();
        if line.trim_end() == "---" {
            return Ok(&header[end..]);
        }
    }
    Err(ErrorCode::Malformed)
}

impl<'a> Reader<'a> {
    pub(super) fn peek(&self) -> Option<u8> {
        self.peek_at(0)
    }
    pub(super) fn peek_at(&self, offset: usize) -> Option<u8> {
        self.src.as_bytes().get(self.pos + offset).copied()
    }
    pub(super) fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }
    pub(super) fn spaces(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r')) {
            self.pos += 1;
        }
    }
    pub(super) fn at_end_of_statement(&self) -> bool {
        matches!(self.peek(), None | Some(b'\n' | b';'))
    }
    /// Skips a `%%` comment line, or a `%%{…}%%` directive, which only configures a chart.
    pub(super) fn skip_comment(&mut self) -> Result<(), ErrorCode> {
        let rest = self.rest();
        self.pos += if rest.starts_with("%%{") {
            rest.find("}%%").ok_or(ErrorCode::Malformed)? + 3
        } else {
            rest.find('\n').unwrap_or(rest.len())
        };
        Ok(())
    }
    /// Skips a styling or `click` statement unread, up to the `;` or line break that ends it
    /// outside quotes. One that holds a link would hide an arrow, so it is refused.
    pub(super) fn skip_styling(&mut self) -> Result<(), ErrorCode> {
        let mut quoted = false;
        loop {
            let next = self.peek_at(1);
            match self.peek() {
                None | Some(b'\n') if quoted => return Err(ErrorCode::Malformed),
                None | Some(b'\n') => return Ok(()),
                Some(b'"') => quoted = !quoted,
                _ if quoted => {}
                Some(b';') => return Ok(()),
                Some(b'-') if matches!(next, Some(b'-' | b'.')) => {
                    return Err(ErrorCode::Unsupported);
                }
                Some(b @ (b'=' | b'~')) if next == Some(b) => return Err(ErrorCode::Unsupported),
                Some(_) => {}
            }
            self.pos += 1;
        }
    }
    /// Whether `word` starts here and doesn't continue as a longer word, as Pele's keywords.
    pub(super) fn keyword(&self, word: &str) -> bool {
        self.rest().starts_with(word) && !self.peek_at(word.len()).is_some_and(is_word)
    }
    /// A node's id up to its shape or link, refusing characters Pele would read into it and
    /// the words it reserves.
    pub(super) fn node_id(&mut self) -> Result<&'a str, ErrorCode> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            let link = b == b'-' && matches!(self.peek_at(1), Some(b'-' | b'.'));
            if link || !(is_word(b) || b == b'.' || b == b'-') {
                break;
            }
            self.pos += 1;
        }
        let id = &self.src[start..self.pos];
        // Pele keeps reading these into the id, which then falls outside `WireId`'s alphabet;
        // `@` also starts shape metadata. Only `:::`, a class, can follow an id here.
        if !self.rest().starts_with(":::")
            && self
                .peek()
                .is_some_and(|b| b >= 0x80 || b"!#$%&'*+`?\\/:,@".contains(&b))
        {
            return Err(ErrorCode::Unsupported);
        }
        if id.is_empty() || KEYWORDS.contains(&id) {
            return Err(ErrorCode::Malformed);
        }
        source_id(id)
    }

    /// A node's shape and label. A shape scene v1 has no outline for is a plain box.
    pub(super) fn shape(&mut self) -> Result<Option<(NodeShape, Text)>, ErrorCode> {
        // An opening mark comes before any shorter one it starts with.
        const SHAPES: [(&str, NodeShape, &[&str]); 13] = [
            ("[(", NodeShape::Cylinder, &[")]"]),
            ("[[", NodeShape::Box, &["]]"]),
            ("[/", NodeShape::Box, &["/]", "\\]"]),
            ("[\\", NodeShape::Box, &["/]", "\\]"]),
            ("[", NodeShape::Box, &["]"]),
            ("(((", NodeShape::Box, &[")))"]),
            ("((", NodeShape::Circle, &["))"]),
            ("([", NodeShape::Pill, &["])"]),
            ("(-", NodeShape::Box, &["-)"]),
            ("(", NodeShape::Round, &[")"]),
            ("{{", NodeShape::Box, &["}}"]),
            ("{", NodeShape::Diamond, &["}"]),
            (">", NodeShape::Box, &["]"]),
        ];
        let rest = self.rest();
        let Some((open, shape, closes)) = SHAPES.iter().find(|(open, ..)| rest.starts_with(open))
        else {
            return Ok(None);
        };
        self.pos += open.len();
        Ok(Some((*shape, self.label(closes)?)))
    }

    /// A shape, pipe or title label ending at one of `closes`: one quoted string, or plain text.
    pub(super) fn label(&mut self, closes: &[&str]) -> Result<Text, ErrorCode> {
        let content = if self.peek() == Some(b'"') {
            let content = self.quoted()?;
            self.spaces();
            content
        } else {
            self.plain(closes)?
        };
        let close = closes
            .iter()
            .find(|close| self.rest().starts_with(**close))
            .ok_or(ErrorCode::Malformed)?;
        self.pos += close.len();
        text(content.trim())
    }

    /// Nonempty text without quotes, pipes or line breaks, up to a closing mark outside its own
    /// brackets. Those must pair up: a stray one leaves the label's end in doubt.
    fn plain(&mut self, closes: &[&str]) -> Result<&'a str, ErrorCode> {
        let rest = self.rest();
        let mut inner = Vec::new();
        for (at, b) in rest.bytes().enumerate() {
            let closing = |close: &&str| rest.as_bytes()[at..].starts_with(close.as_bytes());
            if inner.is_empty() && closes.iter().any(closing) {
                if at == 0 {
                    break;
                }
                self.pos += at;
                return Ok(&rest[..at]);
            }
            match b {
                b'(' => inner.push(b')'),
                b'[' => inner.push(b']'),
                b'{' => inner.push(b'}'),
                b')' | b']' | b'}' => {
                    if inner.pop() != Some(b) {
                        break;
                    }
                }
                b'|' | b'"' | b'\n' => break,
                _ => {}
            }
        }
        Err(ErrorCode::Malformed)
    }

    /// A nonempty double-quoted string on one line; a backtick inside the quote is Markdown.
    pub(super) fn quoted(&mut self) -> Result<&'a str, ErrorCode> {
        if self.peek_at(1) == Some(b'`') {
            return Err(ErrorCode::Unsupported);
        }
        let rest = &self.rest()[1..];
        let length = rest.find(['"', '\n']).ok_or(ErrorCode::Malformed)?;
        if length == 0 || rest.as_bytes()[length] != b'"' {
            return Err(ErrorCode::Malformed);
        }
        self.pos += length + 2;
        Ok(&rest[..length])
    }

    /// One link, read forward once: a whole arrow with an optional `|label|`, or an arrow
    /// opening, its text and the closing arrow it ends at.
    pub(super) fn link(&mut self) -> Result<Link, ErrorCode> {
        match self.peek() {
            Some(b'~') if self.rest().starts_with("~~~") => return Err(ErrorCode::Unsupported),
            // Pele's cross and circle heads.
            Some(b'x' | b'o') if matches!(self.peek_at(1), Some(b'-' | b'=' | b'.')) => {
                return Err(ErrorCode::Unsupported);
            }
            Some(b'<' | b'-' | b'=' | b'.') => {}
            // `id@` before an arrow is Pele's edge id.
            Some(b) if is_word(b) => {
                let run = self
                    .rest()
                    .bytes()
                    .take_while(|&b| is_word(b) || b == b'.' || b == b'-')
                    .count();
                return Err(if self.peek_at(run) == Some(b'@') {
                    ErrorCode::Unsupported
                } else {
                    ErrorCode::Malformed
                });
            }
            _ => return Err(ErrorCode::Malformed),
        }
        let opening = if self.peek() == Some(b'<') {
            self.pos += 1;
            Head::Start
        } else {
            Head::None
        };
        let start = self.pos;
        while matches!(self.peek(), Some(b'-' | b'=' | b'.')) {
            self.pos += 1;
        }
        let body = &self.src[start..self.pos];
        let end = self.arrow_end()?;
        // A longer arrow only asks for more room, which the layout decides here.
        let all = |mark| body.len() >= 2 && body.bytes().all(|b| b == mark);
        let dots = body
            .strip_suffix('-')
            .map(|dots| dots.strip_prefix('-').unwrap_or(dots));
        let whole = end == Head::End || body.len() > 2;
        let (stroke, whole) = if all(b'-') {
            (Stroke::Normal, whole)
        } else if all(b'=') {
            (Stroke::Thick, whole)
        } else if dots.is_some_and(|dots| !dots.is_empty() && dots.bytes().all(|b| b == b'.')) {
            (Stroke::Dotted, true)
        } else if body == "-." && end == Head::None {
            (Stroke::Dotted, false)
        } else {
            return Err(ErrorCode::Malformed);
        };
        if !whole {
            return self.text_link(stroke, opening);
        }
        let head = heads(opening, end)?;
        self.spaces();
        let mut label = None;
        if self.peek() == Some(b'|') {
            self.pos += 1;
            label = Some(self.label(&["|"])?).filter(|label| !label.as_str().is_empty());
        }
        Ok(Link {
            label,
            stroke,
            head,
        })
    }

    /// `End` when an arrow ends in `>`; Pele's cross and circle ends are refused.
    fn arrow_end(&mut self) -> Result<Head, ErrorCode> {
        match self.peek() {
            Some(b'>') => {
                self.pos += 1;
                Ok(Head::End)
            }
            Some(b'x' | b'o') => Err(ErrorCode::Unsupported),
            _ => Ok(Head::None),
        }
    }

    /// `A -- text --> B` and its dotted and thick forms: the text runs to the first closing
    /// mark for its stroke, which must then be a whole arrow.
    fn text_link(&mut self, stroke: Stroke, opening: Head) -> Result<Link, ErrorCode> {
        self.spaces();
        let content = if self.peek() == Some(b'"') {
            let content = self.quoted()?;
            self.spaces();
            content
        } else {
            let bytes = self.rest().as_bytes();
            let mut length = 0;
            while let Some(&b) = bytes.get(length) {
                let closes = match stroke {
                    Stroke::Normal => b == b'-' && bytes.get(length + 1) == Some(&b'-'),
                    Stroke::Thick => b == b'=',
                    Stroke::Dotted => {
                        b == b'.' || (b == b'-' && bytes.get(length + 1) == Some(&b'.'))
                    }
                };
                if closes || b == b'"' || b == b'\n' {
                    break;
                }
                length += 1;
            }
            let content = &self.rest()[..length];
            match content.bytes().last() {
                // Pele reads a touching `<`, `x` or `o` as part of the closing arrow.
                None | Some(b'<') => return Err(ErrorCode::Malformed),
                Some(b'x' | b'o') => return Err(ErrorCode::Unsupported),
                Some(_) => {}
            }
            self.pos += length;
            content
        };
        let mark = match stroke {
            Stroke::Normal => b'-',
            Stroke::Dotted => {
                if self.peek() == Some(b'-') {
                    self.pos += 1;
                }
                b'.'
            }
            Stroke::Thick => b'=',
        };
        let start = self.pos;
        while self.peek() == Some(mark) {
            self.pos += 1;
        }
        let run = self.pos - start;
        if stroke == Stroke::Dotted {
            if self.peek() != Some(b'-') {
                return Err(ErrorCode::Malformed);
            }
            self.pos += 1;
        }
        let end = self.arrow_end()?;
        let shortest = match (stroke, end) {
            (Stroke::Dotted, _) => 1,
            (_, Head::End) => 2,
            _ => 3,
        };
        if run < shortest {
            return Err(ErrorCode::Malformed);
        }
        Ok(Link {
            label: Some(text(content.trim())?).filter(|label| !label.as_str().is_empty()),
            stroke,
            head: heads(opening, end)?,
        })
    }
}

pub(super) fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// A link's heads from its `<` opening and `>` end; one that opens with `<` must end with `>`.
fn heads(opening: Head, end: Head) -> Result<Head, ErrorCode> {
    match (opening, end) {
        (Head::Start, Head::End) => Ok(Head::Both),
        (Head::Start, _) => Err(ErrorCode::Malformed),
        _ => Ok(end),
    }
}

/// An id the source names, kept verbatim when it is in `WireId`'s alphabet.
pub(super) fn source_id(id: &str) -> Result<&str, ErrorCode> {
    if id.is_empty() {
        return Err(ErrorCode::Malformed);
    }
    if !id.bytes().all(|b| is_word(b) || b == b'.' || b == b'-') {
        return Err(ErrorCode::Unsupported);
    }
    if id.len() > MAX_ID_CHARS {
        return Err(ErrorCode::TooLong);
    }
    Ok(id)
}

/// Display text, with each `<br>` a line break and each entity code its character. Other markup is
/// refused rather than drawn literally, before a decoded `<` could look like any.
pub(super) fn text(content: &str) -> Result<Text, ErrorCode> {
    let mut lines = String::with_capacity(content.len());
    let mut rest = content;
    while let Some((line, after)) = split_break(rest) {
        lines.push_str(line.trim());
        lines.push('\n');
        rest = after;
    }
    lines.push_str(rest.trim());
    if markup(&lines) {
        return Err(ErrorCode::Unsupported);
    }
    Text::try_from(decode(&lines)?.trim().to_owned())
}

/// What stands before and after the first `<br>`, `<br/>` or `<br />`, in any case.
fn split_break(content: &str) -> Option<(&str, &str)> {
    content.match_indices('<').find_map(|(at, _)| {
        let tag = &content[at + 1..];
        let name = tag.get(..2)?;
        let end = tag[2..].trim_start();
        let after = end.strip_prefix('/').unwrap_or(end).strip_prefix('>')?;
        name.eq_ignore_ascii_case("br")
            .then_some((&content[..at], after))
    })
}

/// A tag such as `<b>` or `</b>`; a bare `<` as in `1 < 2` or `1<2` is text.
fn markup(content: &str) -> bool {
    let bytes = content.as_bytes();
    let Some(close) = content.rfind('>') else {
        return false;
    };
    bytes[..close].iter().enumerate().any(|(open, &b)| {
        if b != b'<' {
            return false;
        }
        let mut name = open + 1;
        if bytes.get(name) == Some(&b'/') {
            name += 1;
        }
        if !bytes.get(name).is_some_and(u8::is_ascii_alphabetic) {
            return false;
        }
        while bytes.get(name).is_some_and(u8::is_ascii_alphanumeric) {
            name += 1;
        }
        bytes
            .get(name)
            .is_some_and(|&b| b == b'>' || b == b'/' || b.is_ascii_whitespace())
    })
}

/// `content` with each entity code as its character, read once so the result is only ever text.
fn decode(content: &str) -> Result<String, ErrorCode> {
    let mut text = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(next) = rest.chars().next() {
        if let Some((character, after)) = split_entity(rest) {
            text.push(character.ok_or(ErrorCode::Unsupported)?);
            rest = after;
        } else {
            text.push(next);
            rest = &rest[next.len_utf8()..];
        }
    }
    Ok(text)
}

/// The character of an entity code at the start of `rest`, such as `&amp;`, `&#35;` or Mermaid's
/// own `#quot;`, and what follows it. `None` for the character of a code labels refuse.
pub(super) fn split_entity(rest: &str) -> Option<(Option<char>, &str)> {
    let code = rest
        .strip_prefix("&#")
        .or_else(|| rest.strip_prefix(['&', '#']))?;
    let after = code.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
    let after = after
        .strip_prefix(';')
        .filter(|_| after.len() < code.len())?;
    Some((character(&rest[..rest.len() - after.len()]), after))
}

/// The character an entity code names; `None` for one that is unknown, breaks or controls text, or
/// that XML can't hold.
fn character(code: &str) -> Option<char> {
    let named = match code.trim_start_matches(['&', '#']) {
        "amp;" => '&',
        "lt;" => '<',
        "gt;" => '>',
        "quot;" => '"',
        "apos;" => '\'',
        "nbsp;" => '\u{a0}',
        number => {
            let number = number.strip_suffix(';').filter(|_| code.contains('#'))?;
            let value = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            return char::from_u32(value.ok()?).filter(|c| {
                !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}' | '\u{fffe}' | '\u{ffff}')
            });
        }
    };
    (!code.starts_with("&#")).then_some(named)
}

#[cfg(test)]
mod tests {
    use super::{Reader, Stroke, source_id, text};
    use crate::{
        ErrorCode, Text,
        record::{Head, NodeShape},
    };

    fn at(src: &str) -> Reader<'_> {
        Reader { src, pos: 0 }
    }

    #[test]
    fn comments_and_statement_separators_preserve_the_surviving_flow() {
        let flow = super::super::parse::parse(
            "flowchart LR\n \t%% ignored --> phantom;\nA --> B; B --> styled\nstyled --> C",
            10,
            &|_| false,
            &super::super::Links::new(),
        )
        .expect("indented comments, semicolons, newlines and a style-prefixed ID");
        let nodes: Vec<_> = flow.nodes.iter().map(|node| node.id).collect();
        assert_eq!(nodes, ["A", "B", "styled", "C"]);
        let edges: Vec<_> = flow
            .edges
            .iter()
            .map(|edge| (nodes[edge.from], nodes[edge.to]))
            .collect();
        assert_eq!(edges, [("A", "B"), ("B", "styled"), ("styled", "C")]);
    }

    #[test]
    fn ids_keep_the_wire_alphabet_and_its_length_limit() {
        let longest = "a".repeat(40);
        let over = "a".repeat(41);
        for (id, read) in [
            (longest.as_str(), Ok(longest.as_str())),
            ("--1.1", Ok("--1.1")),
            (over.as_str(), Err(ErrorCode::TooLong)),
            ("a b", Err(ErrorCode::Unsupported)),
            ("", Err(ErrorCode::Malformed)),
        ] {
            assert_eq!(source_id(id), read, "id {id:?}");
        }
        let mut reader = at("A1.b-c-->B");
        assert_eq!(reader.node_id(), Ok("A1.b-c"), "an id stops at a link");
        assert_eq!(reader.pos, 6, "the cursor stops at the link");
        for (src, code) in [
            ("end", ErrorCode::Malformed),
            ("A::c", ErrorCode::Unsupported),
            ("A@{ shape: rect }", ErrorCode::Unsupported),
        ] {
            assert_eq!(at(src).node_id(), Err(code), "source {src:?}");
        }
    }

    #[test]
    fn a_trailing_hyphen_belongs_to_the_id_before_an_odd_shape() {
        let mut reader = at("odd->Vertex Text]");
        assert_eq!(reader.node_id(), Ok("odd-"));
        assert_eq!(reader.pos, 4);
        let (shape, label) = reader.shape().expect("a flag").expect("a shape");
        assert_eq!((shape, label.as_str()), (NodeShape::Box, "Vertex Text"));
        let mut bare = at("A-");
        assert_eq!(bare.node_id(), Ok("A-"));
        assert_eq!(bare.pos, 2);
        let mut before_link = at("A- --> B");
        assert_eq!(before_link.node_id(), Ok("A-"));
        assert_eq!(before_link.pos, 2);
    }

    #[test]
    fn text_keeps_its_length_limit_decodes_entities_once_and_refuses_markup() {
        let longest = "x".repeat(400);
        assert_eq!(
            text(&longest).as_ref().map(Text::as_str),
            Ok(longest.as_str()),
            "400 characters"
        );
        assert_eq!(
            text(&"x".repeat(401)).err(),
            Some(ErrorCode::TooLong),
            "401 characters"
        );
        for plain in ["1 < 2", "1<2", "a & b;", "#1"] {
            assert_eq!(
                text(plain).as_ref().map(Text::as_str),
                Ok(plain),
                "text {plain:?}"
            );
        }
        for (coded, plain) in [
            ("a &amp; b #amp; c", "a & b & c"),
            ("&lt;b&gt;x#lt;/b#gt;", "<b>x</b>"),
            ("a&lt;br&gt;b", "a<br>b"),
            ("&quot;a&#39;s&apos; #quot;", "\"a's' \""),
            ("&#233;&#xE9;#233;#x1F600;", "ééé😀"),
            ("a&nbsp;b", "a\u{a0}b"),
            ("&amp;lt; #amp;gt;", "&lt; &gt;"),
            ("&nbsp;", ""),
        ] {
            assert_eq!(
                text(coded).as_ref().map(Text::as_str),
                Ok(plain),
                "{coded:?}"
            );
        }
        for refused in [
            "<b>x</b>",
            "a<br/>b<i>c</i>",
            "a &copy; b",
            "&38;",
            "&#amp;",
            "&#x;",
            "&#0;",
            "#10;",
            "&#x7f;",
            "&#x2028;",
            "#65535;",
            "&#xD800;",
            "&#x110000;",
            "&#99999999999;",
        ] {
            assert_eq!(
                text(refused).err(),
                Some(ErrorCode::Unsupported),
                "text {refused:?}"
            );
        }
    }

    #[test]
    fn labels_and_shapes_end_at_their_closing_mark() {
        let mut reader = at("\"a b\" ]x");
        let label = reader.label(&["]"]).expect("a quoted label");
        assert_eq!(label.as_str(), "a b");
        assert_eq!(reader.pos, 7, "the cursor passes the closing mark");
        for (src, code) in [
            ("\"\"]", ErrorCode::Malformed),
            ("\"`md`\"]", ErrorCode::Unsupported),
            ("a\nb]", ErrorCode::Malformed),
            ("]", ErrorCode::Malformed),
            ("a (b]", ErrorCode::Malformed),
            ("a b)]", ErrorCode::Malformed),
            ("a (b|c)]", ErrorCode::Malformed),
        ] {
            assert_eq!(at(src).label(&["]"]).err(), Some(code), "label {src:?}");
        }
        let (shape, label) = at("[(db)]").shape().expect("D1").expect("a shape");
        assert_eq!((shape, label.as_str()), (NodeShape::Cylinder, "db"));
        for (src, inside) in [
            ("[Sun (hot)] --> B[x]", "Sun (hot)"),
            ("[a[0] {b}]", "a[0] {b}"),
            ("((f(x)))", "f(x)"),
            ("[/a/b (c)/]", "a/b (c)"),
        ] {
            let (_, label) = at(src).shape().expect("a label").expect("a shape");
            assert_eq!(label.as_str(), inside, "shape {src:?}");
        }
        assert!(matches!(at(" A").shape(), Ok(None)), "no shape");
    }

    #[test]
    fn links_preserve_their_stroke_heads_label_and_destination() {
        for (src, stroke, head, label) in [
            ("-->|go| B", Stroke::Normal, Head::End, Some("go")),
            ("-- go --> B", Stroke::Normal, Head::End, Some("go")),
            ("-.-> B", Stroke::Dotted, Head::End, None),
            ("<==> B", Stroke::Thick, Head::Both, None),
            ("----> B", Stroke::Normal, Head::End, None),
            ("---- B", Stroke::Normal, Head::None, None),
            ("<-..->|go| B", Stroke::Dotted, Head::Both, Some("go")),
            ("====> B", Stroke::Thick, Head::End, None),
            ("-- go ----> B", Stroke::Normal, Head::End, Some("go")),
            ("-. go ...- B", Stroke::Dotted, Head::None, Some("go")),
            ("== go ==== B", Stroke::Thick, Head::None, Some("go")),
        ] {
            let mut reader = at(src);
            let link = reader.link().expect("a D1 link");
            let shown = link.label.as_ref().map(Text::as_str);
            assert_eq!(
                (link.stroke, link.head, shown),
                (stroke, head, label),
                "link {src:?}"
            );
            reader.spaces();
            assert_eq!(reader.node_id(), Ok("B"), "destination in {src:?}");
        }
        for (src, code) in [
            ("--.-> B", ErrorCode::Malformed),
            ("-..> B", ErrorCode::Malformed),
            ("-- go -- B", ErrorCode::Malformed),
            ("----x B", ErrorCode::Unsupported),
            ("--x B", ErrorCode::Unsupported),
            ("~~~ B", ErrorCode::Unsupported),
            ("<--- B", ErrorCode::Malformed),
            ("-- B", ErrorCode::Malformed),
        ] {
            assert_eq!(at(src).link().err(), Some(code), "link {src:?}");
        }
    }
}

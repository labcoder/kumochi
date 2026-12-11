//! Finds the SVG blocks in an answer's Markdown: fenced code tagged `svg`, or tagged `xml` with an
//! `<svg` root. Only top-level fences count; one in a list or a quote stays code.

use std::ops::Range;

/// Where one SVG block sits in an answer, in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgBlock {
    /// From the opening fence's first byte to the closing fence's last, line break excluded.
    pub fence: Range<usize>,
    /// The lines between the fences, the last line break included.
    pub source: Range<usize>,
}

struct Line {
    start: usize,
    /// The end of the text, before `\n` or `\r\n`.
    end: usize,
    next: usize,
}

struct Fence {
    mark: u8,
    len: usize,
}

/// The SVG blocks in `markdown`, in order. A fence left open runs to the end, as in CommonMark,
/// so it and everything after it stay code.
pub fn find_blocks(markdown: &str) -> Vec<SvgBlock> {
    let mut blocks = Vec::new();
    let mut lines = lines(markdown);
    while let Some(open) = lines.next() {
        let Some((fence, info)) = opening(&markdown[open.start..open.end]) else {
            continue;
        };
        let Some(close) = lines.find(|line| closes(&markdown[line.start..line.end], &fence)) else {
            break;
        };
        let source = open.next..close.start;
        let language = info.split_ascii_whitespace().next().unwrap_or_default();
        if language.eq_ignore_ascii_case("svg")
            || (language.eq_ignore_ascii_case("xml") && starts_with_svg(&markdown[source.clone()]))
        {
            blocks.push(SvgBlock {
                fence: open.start..close.end,
                source,
            });
        }
    }
    blocks
}

fn lines(text: &str) -> impl Iterator<Item = Line> + '_ {
    let mut start = 0;
    text.split_inclusive('\n').map(move |raw| {
        let line_start = start;
        start += raw.len();
        let body = raw.strip_suffix('\n').unwrap_or(raw);
        let body = body.strip_suffix('\r').unwrap_or(body);
        Line {
            start: line_start,
            end: line_start + body.len(),
            next: start,
        }
    })
}

/// Up to three spaces, then a run of at least three backticks or tildes.
fn fence_run(line: &str) -> Option<(u8, usize, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    let mark = *rest.as_bytes().first()?;
    let len = rest.bytes().take_while(|&byte| byte == mark).count();
    (indent <= 3 && matches!(mark, b'`' | b'~') && len >= 3).then(|| (mark, len, &rest[len..]))
}

fn opening(line: &str) -> Option<(Fence, &str)> {
    let (mark, len, info) = fence_run(line)?;
    if mark == b'`' && info.contains('`') {
        return None;
    }
    Some((Fence { mark, len }, info.trim()))
}

fn closes(line: &str, fence: &Fence) -> bool {
    fence_run(line).is_some_and(|(mark, len, rest)| {
        mark == fence.mark && len >= fence.len && rest.trim().is_empty()
    })
}

/// An `<svg` root after an optional XML declaration and comments.
fn starts_with_svg(source: &str) -> bool {
    let mut rest = source.trim_start();
    if let Some(after) = rest.strip_prefix("<?xml") {
        let Some((_, after)) = after.split_once("?>") else {
            return false;
        };
        rest = after.trim_start();
    }
    while let Some(after) = rest.strip_prefix("<!--") {
        let Some((_, after)) = after.split_once("-->") else {
            return false;
        };
        rest = after.trim_start();
    }
    rest.strip_prefix("<svg")
        .is_some_and(|after| after.starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/'))
}

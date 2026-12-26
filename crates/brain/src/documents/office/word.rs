use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use roxmltree::Node;
use zip::ZipArchive;

use super::{MAX_PART, Skip, archive, inflate, parse, running};
use crate::documents::{MAX_BYTES, Omission, Part};

const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const COMPAT: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|n| n.has_tag_name((WORD, name)))
}

fn numbering(properties: Node<'_, '_>) -> Option<bool> {
    let list = child(properties, "numPr")?;
    Some(child(list, "numId").and_then(|id| id.attribute((WORD, "val"))) != Some("0"))
}

#[derive(Default)]
struct Styles {
    paragraphs: BTreeMap<String, (Option<bool>, Option<String>)>,
    default: Option<String>,
}

impl Styles {
    fn read(xml: &str) -> Result<Self, Skip> {
        let doc = parse(xml)?;
        let root = doc.root_element();
        if !root.has_tag_name((WORD, "styles")) {
            return Err(Skip::Broken);
        }
        let mut styles = Self::default();
        for style in root.children().filter(|n| n.has_tag_name((WORD, "style"))) {
            if style
                .attribute((WORD, "type"))
                .is_some_and(|t| t != "paragraph")
            {
                continue;
            }
            let Some(id) = style.attribute((WORD, "styleId")) else {
                continue;
            };
            let base = child(style, "basedOn").and_then(|n| n.attribute((WORD, "val")));
            let list = child(style, "pPr").and_then(numbering);
            if matches!(
                style.attribute((WORD, "default")),
                Some("1" | "true" | "on")
            ) {
                styles.default = Some(id.to_owned());
            }
            styles
                .paragraphs
                .insert(id.to_owned(), (list, base.map(str::to_owned)));
        }
        Ok(styles)
    }

    fn numbered(&self, paragraph: Node<'_, '_>) -> bool {
        let props = child(paragraph, "pPr");
        if let Some(list) = props.and_then(numbering) {
            return list;
        }
        let mut id = props
            .and_then(|p| child(p, "pStyle"))
            .and_then(|n| n.attribute((WORD, "val")))
            .or(self.default.as_deref());
        for _ in 0..32 {
            let Some((numbered, base)) = id.and_then(|id| self.paragraphs.get(id)) else {
                return false;
            };
            if let Some(list) = numbered {
                return *list;
            }
            id = base.as_deref();
        }
        true
    }
}

fn extra(label: &str) -> Option<(Part, &'static str)> {
    let stem = label.trim_end_matches(|c: char| c.is_ascii_digit());
    match stem {
        "header" => Some((Part::Header, "hdr")),
        "footer" => Some((Part::Footer, "ftr")),
        "footnotes" => Some((Part::Footnote, "footnotes")),
        "endnotes" => Some((Part::Endnote, "endnotes")),
        "comments" => Some((Part::Comment, "comments")),
        _ => None,
    }
}

struct Word<'a> {
    styles: Styles,
    parts: Vec<(String, Part, &'static str)>,
    unread: &'a mut Vec<Omission>,
}

impl Word<'_> {
    fn omit(&mut self, part: Part, reason: Skip) {
        let omission = Omission { part, reason };
        if !self.unread.contains(&omission) {
            self.unread.push(omission);
        }
    }

    fn reference(&mut self, part: Part) {
        if !self.parts.iter().any(|(_, kind, _)| kind == &part) {
            self.omit(part, Skip::Missing);
        }
    }

    fn text(&mut self, xml: &str, tag: &str, stop: &AtomicBool) -> Result<String, Skip> {
        let doc = parse(xml)?;
        let root = doc.root_element();
        if !root.has_tag_name((WORD, tag)) {
            return Err(Skip::Broken);
        }
        let content = if tag == "document" {
            child(root, "body").ok_or(Skip::Broken)?
        } else {
            root
        };
        let mut text = String::new();
        let mut skip_until = 0;
        for n in content.descendants().filter(Node::is_element) {
            running(stop)?;
            if n.range().start < skip_until {
                continue;
            }
            if n.has_tag_name((COMPAT, "Choice")) || n.has_tag_name((COMPAT, "Fallback")) {
                let parent = n.parent().ok_or(Skip::Broken)?;
                if parent.first_element_child() != Some(n) {
                    skip_until = n.range().end;
                }
                continue;
            }
            if n.tag_name().namespace() != Some(WORD) {
                continue;
            }
            match n.tag_name().name() {
                "ins" | "del" | "moveFrom" | "moveTo" | "delText" => {
                    self.omit(Part::Revision, Skip::Revision);
                    if matches!(n.tag_name().name(), "del" | "moveFrom" | "delText") {
                        skip_until = n.range().end;
                    }
                }
                "altChunk" => self.omit(Part::Embedded, Skip::Unsupported),
                "footnoteReference" => self.reference(Part::Footnote),
                "endnoteReference" => self.reference(Part::Endnote),
                "commentReference" => self.reference(Part::Comment),
                "headerReference" => self.reference(Part::Header),
                "footerReference" => self.reference(Part::Footer),
                "sym" => {
                    self.omit(Part::Symbol, Skip::Unsupported);
                    text.push('\u{fffc}');
                }
                "noBreakHyphen" => text.push('\u{2011}'),
                "softHyphen" => text.push('\u{ad}'),
                "t" => {
                    for child in n.children() {
                        if !child.is_text() {
                            return Err(Skip::Broken);
                        }
                        text.push_str(child.text().ok_or(Skip::Broken)?);
                    }
                }
                "tab" | "ptab" if !n.parent().is_some_and(|p| p.has_tag_name((WORD, "tabs"))) => {
                    text.push('\t');
                }
                "p" => {
                    if self.styles.numbered(n) {
                        self.omit(Part::Numbering, Skip::Unsupported);
                    }
                    if !text.is_empty() {
                        text.push('\n');
                    }
                }
                "br" | "cr" => text.push('\n'),
                _ => {}
            }
        }
        Ok(text)
    }
}

fn load(
    zip: &mut ZipArchive<Cursor<&[u8]>>,
    name: &str,
    remaining: &mut usize,
    stop: &AtomicBool,
) -> Result<String, Skip> {
    let part = zip.by_name(name).map_err(|_| Skip::Broken)?;
    let limit = MAX_PART.min(*remaining);
    let xml = inflate(part, limit, stop);
    *remaining -= xml.as_ref().map_or(limit, String::len);
    xml
}

pub(in crate::documents) fn word(
    bytes: &[u8],
    stop: &AtomicBool,
    unread: &mut Vec<Omission>,
) -> Result<String, Skip> {
    let mut zip = archive(bytes)?;
    let mut doc = Word {
        styles: Styles::default(),
        parts: Vec::new(),
        unread,
    };
    let mut has_styles = false;
    for name in zip.file_names() {
        let name = name.map_err(|_| Skip::Broken)?;
        if name == "word/styles.xml" {
            has_styles = true;
        } else if let Some(label) = name
            .strip_prefix("word/")
            .and_then(|s| s.strip_suffix(".xml"))
            && let Some((kind, tag)) = extra(label)
        {
            doc.parts.push((label.to_owned(), kind, tag));
        }
    }
    let mut remaining = MAX_BYTES;
    let body = load(&mut zip, "word/document.xml", &mut remaining, stop)?;
    if has_styles {
        match load(&mut zip, "word/styles.xml", &mut remaining, stop)
            .and_then(|xml| Styles::read(&xml))
        {
            Ok(styles) => doc.styles = styles,
            Err(Skip::Cancelled) => return Err(Skip::Cancelled),
            Err(reason) => doc.omit(Part::Numbering, reason),
        }
    }
    let mut text = doc.text(&body, "document", stop)?;
    for i in 0..doc.parts.len() {
        let (label, kind, tag) = doc.parts[i].clone();
        let name = format!("word/{label}.xml");
        let result = load(&mut zip, &name, &mut remaining, stop).and_then(|xml| {
            if xml.trim().is_empty() {
                Ok(String::new())
            } else {
                doc.text(&xml, tag, stop)
            }
        });
        match result {
            Ok(content) if !content.trim().is_empty() => {
                if !text.is_empty() {
                    text.push('\n');
                }
                write!(text, "[{label}]\n{}", content.trim_end()).expect("writing a String");
            }
            Ok(_) => {}
            Err(Skip::Cancelled) => return Err(Skip::Cancelled),
            Err(reason) => doc.omit(kind, reason),
        }
    }
    Ok(text)
}

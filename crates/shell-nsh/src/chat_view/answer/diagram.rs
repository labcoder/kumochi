//! Which code blocks of a settled answer are finished diagrams: an SVG or Mermaid fence the answer
//! closed. An answer that ended inside its fence can still hold a body that reads as a whole
//! diagram, and the document keeps no trace of the missing closer, so this is told from the source.

use std::collections::BTreeMap;

use nsh_base::text_view::{
    Block, CodeBlock, CustomNode, Document, Inline, MarkdownPlugin, ParseContext, mdast::Node,
};

/// The name of the node a finished diagram's code block sits in.
pub(super) const NODE: &str = "diagram";
/// A diagram's place among those of its text, from 0. A node without one never shows as a picture.
const PLACE: &str = "place";

/// What a finished diagram is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum Kind {
    Svg,
    Mermaid,
}

impl Kind {
    fn of(language: &str, source: &str) -> Option<Self> {
        let named = |name: &str| language.eq_ignore_ascii_case(name);
        if named("mermaid") {
            Some(Self::Mermaid)
        } else if named("svg") || (named("xml") && source.trim_start().starts_with("<svg")) {
            Some(Self::Svg)
        } else {
            None
        }
    }
}

/// Puts each finished diagram's code block in a node named [`NODE`], which shows, copies and reads
/// as the code block alone does.
pub(super) struct Finished;

/// Numbers the diagrams of `document` in the order they are written, and returns how many there are.
/// One in a footnote gets no number and stays code: the parser reads those last, in the order they
/// are referred to.
pub(super) fn number(document: &mut Document) -> usize {
    let mut count = 0;
    each(&mut document.blocks, &mut |node| {
        node.attributes.insert(PLACE.into(), count.to_string());
        count += 1;
    });
    count
}

/// The place, kind and source of a numbered diagram.
pub(super) fn drawable(node: &CustomNode) -> Option<(usize, Kind, &str)> {
    let place = node.attributes.get(PLACE)?.parse().ok()?;
    let [Block::CodeBlock(code)] = node.children.as_slice() else {
        return None;
    };
    let kind = Kind::of(code.language.as_deref()?, &code.code)?;
    Some((place, kind, &code.code))
}

/// What a reader hears of `document`, with the diagrams in `shown` by the name of their picture and
/// every other one as its code.
pub(super) fn spoken(document: &Document, shown: &BTreeMap<usize, String>) -> String {
    if shown.is_empty() {
        return document.plain_text();
    }
    let mut document = document.clone();
    each(&mut document.blocks, &mut |node| {
        let name = drawable(node).and_then(|(place, ..)| shown.get(&place));
        if let Some(text) = name.cloned() {
            node.content = vec![Inline::Text { text }];
        }
    });
    document.plain_text()
}

/// Visits the finished diagrams in `blocks`, in the order they are written.
fn each(blocks: &mut [Block], visit: &mut dyn FnMut(&mut CustomNode)) {
    for block in blocks {
        match block {
            Block::Custom(node) if node.name == NODE => visit(node),
            Block::Blockquote { children, .. } | Block::Details { children, .. } => {
                each(children, visit);
            }
            Block::List { items, .. } => {
                for item in items {
                    each(&mut item.children, visit);
                }
            }
            _ => {}
        }
    }
}

impl MarkdownPlugin for Finished {
    fn name(&self) -> &'static str {
        NODE
    }

    fn block(&self, node: &Node, cx: &mut ParseContext<'_>) -> Option<Block> {
        let Node::Code(code) = node else {
            return None;
        };
        Kind::of(code.lang.as_deref()?, &code.value)?;
        if !closed(cx.node_source(node)?, &code.value) {
            return None;
        }
        let mut block = CodeBlock::new(code.lang.clone(), code.value.clone());
        block.meta.clone_from(&code.meta);
        Some(Block::Custom(
            CustomNode::new(NODE).with_children(vec![Block::CodeBlock(block)]),
        ))
    }
}

/// Whether the fence spanning `source` has its closing line: the parser gives a closed fence one
/// line more than its opening line and its `body`, and that line ends in a fence run. Neither is
/// enough alone: a line of the body can look like a closer, which counts in both, and a cut fence
/// inside a quote can end on a blank quoted line, which counts only in `source`.
fn closed(source: &str, body: &str) -> bool {
    let source = source.trim_end();
    let lines = if body.is_empty() {
        0
    } else {
        body.matches('\n').count() + 1
    };
    source.matches('\n').count() == lines + 1
        && (source.ends_with("```") || source.ends_with("~~~"))
}

#[cfg(test)]
mod tests {
    use nsh_base::text_view::{Block, Document, Parser};

    use super::super::{options, read};
    use super::Kind;
    use super::NODE;

    const CHART: &str = "flowchart LR\nA[Start] --> B[Done]";

    /// The code of each top-level block: a finished diagram's as `Ok`, an ordinary block's as `Err`.
    fn blocks(markdown: &str) -> Vec<Result<String, String>> {
        read(markdown)
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::CodeBlock(code) => Some(Err(code.code.clone())),
                Block::Custom(node) if node.name == NODE => match node.children.as_slice() {
                    [Block::CodeBlock(code)] => Some(Ok(code.code.clone())),
                    other => panic!("one code block, not {}", other.len()),
                },
                _ => None,
            })
            .collect()
    }

    fn plain(markdown: &str) -> Document {
        Parser::new().options(options()).markdown(markdown)
    }

    #[test]
    fn a_fence_the_answer_never_closed_is_not_a_finished_diagram() {
        let whole = format!("```mermaid\n{CHART}\n```");
        assert_eq!(blocks(&whole), [Ok(CHART.to_owned())]);
        for end in ["", "\n", "\n\n\n", "\n``", "\n    ```", "\n%% ```"] {
            let cut = format!("```mermaid\n{CHART}{end}");
            assert_eq!(read(&cut), plain(&cut), "{end:?} closes nothing");
        }
        let short = format!("````mermaid\n{CHART}\n```");
        assert_eq!(read(&short), plain(&short), "the closer is too short");
        let outside = format!("> ```mermaid\n> {}\n```\n", CHART.replace('\n', "\n> "));
        assert_eq!(read(&outside), plain(&outside), "the quote ended first");
        let quoted = format!(">  ~~~mermaid\n>  {}\n>  ", CHART.replace('\n', "\n>  "));
        assert_eq!(
            read(&quoted),
            plain(&quoted),
            "a blank quoted line closes nothing"
        );
        let twin = format!("{quoted}~~~");
        assert_ne!(read(&twin), plain(&twin), "the same fence, closed");
    }

    #[test]
    fn a_closed_fence_is_finished_however_it_is_written() {
        for whole in [
            format!("```Mermaid\n{CHART}\n```\n\nAfter"),
            format!("~~~~mermaid title\n{CHART}\n~~~~~  \n"),
            format!("```mermaid\n{CHART}\n```").replace('\n', "\r\n"),
        ] {
            assert_eq!(blocks(&whole), [Ok(CHART.to_owned())], "{whole:?}");
        }
        let marked = format!("{CHART}\n%% ```\n");
        assert_eq!(blocks(&format!("```mermaid\n{marked}\n```")), [Ok(marked)]);
        let nested = format!(
            "> - ```mermaid\n>   {}\n>   ```",
            CHART.replace('\n', "\n>   ")
        );
        assert_ne!(read(&nested), plain(&nested), "a quoted list holds one");
    }

    #[test]
    fn only_svg_and_mermaid_are_diagrams() {
        const SVG: &str = "<svg viewBox=\"0 0 1 1\"/>";
        for (language, body, finished) in [
            ("svg", SVG, true),
            ("xml", SVG, true),
            ("xml", "<note/>", false),
            ("html", SVG, false),
            ("", SVG, false),
        ] {
            let whole = format!("```{language}\n{body}\n```");
            let body = body.to_owned();
            let expected = if finished { Ok(body) } else { Err(body) };
            assert_eq!(blocks(&whole), [expected], "{language} {finished}");
        }
    }

    #[test]
    fn diagrams_are_numbered_as_written() {
        let svg = |n: usize| format!("```svg\n<svg id=\"{n}\"/>\n```");
        let whole = format!(
            "[^late]: Noted\n\n    {}\n\n```mermaid\n{CHART}\n```\n\n- {}\n\n> {}\n\n\
             Said[^late]\n\n{}",
            svg(9).replace('\n', "\n    "),
            svg(0).replace('\n', "\n  "),
            svg(1).replace('\n', "\n> "),
            svg(2),
        );
        let mut document = read(&whole);
        let mut found = Vec::new();
        super::each(&mut document.blocks, &mut |node| {
            let (place, kind, source) = super::drawable(node).expect("a numbered diagram");
            found.push((place, kind, source.to_owned()));
        });
        let svg = |place, id| (place, Kind::Svg, format!("<svg id=\"{id}\"/>"));
        let chart = (0, Kind::Mermaid, CHART.to_owned());
        let expected = [chart, svg(1, 0), svg(2, 1), svg(3, 2)];
        assert_eq!(found, expected);
        let [footnote] = document.footnotes.as_slice() else {
            panic!("one footnote");
        };
        assert!(footnote.children.iter().all(|block| match block {
            Block::Custom(node) => super::drawable(node).is_none(),
            _ => true,
        }));
    }

    #[test]
    fn a_reader_hears_a_shown_picture_by_its_name_where_it_stands() {
        let svg = |n: usize| format!("```svg\n<svg id=\"{n}\"/>\n```");
        let document = read(&format!("One\n\n{}\n\nTwo\n\n{}", svg(0), svg(1)));
        let shown = [(0, "A wheel".to_owned())].into();
        assert_eq!(
            super::spoken(&document, &shown),
            "One\n\nA wheel\n\nTwo\n\n<svg id=\"1\"/>"
        );
        assert_eq!(super::spoken(&document, &[].into()), document.plain_text());
    }

    #[test]
    fn a_long_answer_keeps_its_closed_diagram_apart_from_its_cut_one() {
        let prose = "A paragraph of the answer.\n\n".repeat(4_000);
        let whole = format!("```mermaid\n{CHART}\n```\n\n{prose}```mermaid\n{CHART}\n");
        assert_eq!(
            blocks(&whole),
            [Ok(CHART.to_owned()), Err(CHART.to_owned())]
        );
    }
}

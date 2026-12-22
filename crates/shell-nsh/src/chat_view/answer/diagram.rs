//! Which code blocks of a settled answer are finished diagrams: an SVG or Mermaid fence the answer
//! closed. An answer that ended inside its fence can still hold a body that reads as a whole
//! diagram, and the document keeps no trace of the missing closer, so this is told from the source.

use nsh_base::text_view::{
    Block, CodeBlock, CustomNode, MarkdownPlugin, ParseContext, mdast::Node,
};

/// The name of the node a finished diagram's code block sits in.
pub(super) const NODE: &str = "diagram";

/// Puts each finished diagram's code block in a node named [`NODE`], which shows, copies and reads
/// as the code block alone does.
pub(super) struct Finished;

impl MarkdownPlugin for Finished {
    fn name(&self) -> &'static str {
        NODE
    }

    fn block(&self, node: &Node, cx: &mut ParseContext<'_>) -> Option<Block> {
        let Node::Code(code) = node else {
            return None;
        };
        let language = code.lang.as_deref()?;
        let named = |name: &str| language.eq_ignore_ascii_case(name);
        let diagram = named("svg")
            || named("mermaid")
            || (named("xml") && code.value.trim_start().starts_with("<svg"));
        if !diagram || !closed(cx.node_source(node)?, &code.value) {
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
    fn a_long_answer_keeps_its_closed_diagram_apart_from_its_cut_one() {
        let prose = "A paragraph of the answer.\n\n".repeat(4_000);
        let whole = format!("```mermaid\n{CHART}\n```\n\n{prose}```mermaid\n{CHART}\n");
        assert_eq!(
            blocks(&whole),
            [Ok(CHART.to_owned()), Err(CHART.to_owned())]
        );
    }
}

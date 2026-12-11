//! The reply of a generated parser's WebAssembly wrapper.

use serde::Serialize;
use serde_json::value::RawValue;

use crate::{
    highlight::{Highlight, HighlightGroup},
    input::Span,
    result::ParseSummary,
};

/// The reply of the WebAssembly `parse`, which returns it as JSON: the
/// summary of the parse, with its fields at the top level, the parse tree,
/// the highlights, and the ambiguities. `parse_tree` is the tree's JSON after
/// a success (`ParseTreeNode::to_json`), which `tree_json` wraps. It is
/// written into the reply as it is, as a value and not as a string.
/// `highlights` is there when the caller asks for it: the highlights of the
/// tree after a success, and of the scanner's tokens after a failure.
/// `ambiguities` are the spans of the ambiguities of the whole tree
/// (`ParseTreeNode::ambiguities`), which is empty after a failure.
#[derive(Serialize)]
#[serde(bound(serialize = "G: HighlightGroup"))]
pub struct WasmParseOutput<G> {
    #[serde(flatten)]
    pub summary: ParseSummary,
    pub parse_tree: Option<Box<RawValue>>,
    pub highlights: Option<Vec<Highlight<G>>>,
    pub ambiguities: Vec<Span>,
}

/// Wraps the JSON of a parse tree for `WasmParseOutput::parse_tree`.
pub fn tree_json(json: String) -> Box<RawValue> {
    RawValue::from_string(json).expect("the JSON of a parse tree is valid JSON")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{
        highlight::Highlight,
        input::Span,
        result::{ParseError, ParseSummary},
        wasm::{WasmParseOutput, tree_json},
    };

    // The browser reads the summary's fields at the top level, beside the
    // tree, the highlights, and the ambiguities. The tree is a value in the
    // reply, and not its JSON as a string.
    #[test]
    fn the_summary_fields_are_at_the_top_level() {
        let success = WasmParseOutput {
            summary: ParseSummary {
                error: None,
                parse_ms: Some(2),
                tree_construction_ms: Some(1),
            },
            parse_tree: Some(tree_json(r#"{"nodes":[],"edges":[]}"#.to_string())),
            highlights: Some(vec![Highlight::new(Span::new(0, 7), "keyword")]),
            ambiguities: vec![Span::new(0, 7)],
        };
        let reply: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&success).unwrap()).unwrap();
        assert_eq!(
            reply,
            json!({
                "error": null,
                "parse_ms": 2,
                "tree_construction_ms": 1,
                "parse_tree": { "nodes": [], "edges": [] },
                "highlights": [
                    { "span": { "left_extent": 0, "right_extent": 7 }, "group": "keyword" }
                ],
                "ambiguities": [{ "left_extent": 0, "right_extent": 7 }],
            })
        );

        let failure = WasmParseOutput::<&str> {
            summary: ParseSummary {
                error: Some(ParseError {
                    span: Span::new(3, 4),
                    message: "Expected \"=\"".to_string(),
                }),
                parse_ms: None,
                tree_construction_ms: None,
            },
            parse_tree: None,
            highlights: None,
            ambiguities: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&failure).unwrap(),
            json!({
                "error": {
                    "span": { "left_extent": 3, "right_extent": 4 },
                    "message": "Expected \"=\"",
                },
                "parse_ms": null,
                "tree_construction_ms": null,
                "parse_tree": null,
                "highlights": null,
                "ambiguities": [],
            })
        );
    }
}

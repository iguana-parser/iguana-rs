// The result types a generated parse method returns. Generated crates
// re-export them, so they are public API for anyone using a generated parser.

use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::time::Duration;

use crate::input::{Input, Span};

/// A parse failure, as a span and a message naming what was expected.
/// `Display` prints the message with the span offsets, so `{e}` works
/// without the source. `render` takes the input and produces the located,
/// caret-annotated form.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ParseError {
    /// The input range the failure covers. A failure at the end of the input
    /// has an empty span there, so the range always stays within the input.
    pub span: Span,
    pub message: String,
}

impl ParseError {
    /// Renders the error against `input`: the message with its line and
    /// column, then the offending line with a caret marking the span. An
    /// empty span still draws one caret.
    pub fn render(&self, input: &Input) -> String {
        let (line, column) = input.line_column(self.span.left_extent);
        let width = (self.span.right_extent - self.span.left_extent).max(1);
        format!(
            "Parse error at line {}, column {}: {}\n{}",
            line + 1,
            column + 1,
            self.message,
            input.line_and_caret(self.span.left_extent, width),
        )
    }
}

impl Display for ParseError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Parse error at {}..{}: {}",
            self.span.left_extent, self.span.right_extent, self.message
        )
    }
}

impl Error for ParseError {}

/// A successful parse: the tree, the phase durations, and an ambiguity hint.
pub struct ParseSuccess<T> {
    pub tree: T,
    pub parse_duration: Duration,
    pub tree_construction_duration: Duration,
    /// True if an ambiguity node was added during parsing. The node may sit
    /// in a dead branch that is not reachable from the root, so a true value
    /// is a hint rather than a verdict: the caller confirms it by walking the
    /// parse tree (`contains_ambiguity`). A false value means the parse is
    /// unambiguous.
    pub ambiguity_node_added: bool,
}

/// The outcome of a parse without its tree: the timings of a success, or the
/// error of a failure. `--write-result` writes it as JSON. The command-line
/// interface sets `tree_construction_ms` only when it builds the tree.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ParseSummary {
    pub error: Option<ParseError>,
    pub parse_ms: Option<u32>,
    pub tree_construction_ms: Option<u32>,
}

impl<T> From<&Result<ParseSuccess<T>, ParseError>> for ParseSummary {
    fn from(result: &Result<ParseSuccess<T>, ParseError>) -> Self {
        match result {
            Ok(success) => ParseSummary {
                error: None,
                parse_ms: Some(success.parse_duration.as_millis() as u32),
                tree_construction_ms: Some(success.tree_construction_duration.as_millis() as u32),
            },
            Err(error) => ParseSummary {
                error: Some(error.clone()),
                parse_ms: None,
                tree_construction_ms: None,
            },
        }
    }
}

impl<T> ParseSuccess<T> {
    /// The same result with the tree replaced by `f(tree)`.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> ParseSuccess<U> {
        ParseSuccess {
            tree: f(self.tree),
            parse_duration: self.parse_duration,
            tree_construction_duration: self.tree_construction_duration,
            ambiguity_node_added: self.ambiguity_node_added,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(span: Span, message: &str) -> ParseError {
        ParseError {
            span,
            message: message.to_string(),
        }
    }

    #[test]
    fn test_display_prints_the_message_with_the_span_offsets() {
        let e = error(Span::new(12, 15), "Expected Identifier");
        assert_eq!(e.to_string(), "Parse error at 12..15: Expected Identifier");
    }

    #[test]
    fn test_render_locates_a_span_inside_a_line() {
        let input = Input::from("let x = 42;");
        let e = error(Span::new(4, 5), "Expected Identifier");
        let expected = "\
Parse error at line 1, column 5: Expected Identifier
let x = 42;
    ^";
        assert_eq!(e.render(&input), expected);
    }

    #[test]
    fn test_render_marks_a_multi_character_span() {
        let input = Input::from("foo bar");
        let e = error(Span::new(4, 7), "Expected Number");
        let expected = "\
Parse error at line 1, column 5: Expected Number
foo bar
    ^^^";
        assert_eq!(e.render(&input), expected);
    }

    #[test]
    fn test_render_puts_a_caret_after_the_last_character_at_end_of_input() {
        let input = Input::from("grammar");
        let e = error(Span::new(7, 7), "Expected Identifier");
        let expected = "\
Parse error at line 1, column 8: Expected Identifier
grammar
       ^";
        assert_eq!(e.render(&input), expected);
    }

    #[test]
    fn test_render_handles_end_of_input_after_a_trailing_newline() {
        let input = Input::from("a\n");
        let e = error(Span::new(2, 2), "Expected Rule");
        let expected = "\
Parse error at line 1, column 3: Expected Rule
a
  ^";
        assert_eq!(e.render(&input), expected);
    }

    #[test]
    fn test_render_handles_empty_input() {
        let input = Input::from("");
        let e = error(Span::new(0, 0), "Expected Grammar");
        assert_eq!(
            e.render(&input),
            "Parse error at line 1, column 1: Expected Grammar\n"
        );
    }

    #[cfg(feature = "serde")]
    fn summary_of(result: Result<ParseSuccess<()>, ParseError>) -> String {
        serde_json::to_string(&ParseSummary::from(&result)).unwrap()
    }

    #[cfg(feature = "serde")]
    #[test]
    fn the_summary_of_a_success_has_its_timings_in_milliseconds() {
        let success = ParseSuccess {
            tree: (),
            parse_duration: Duration::from_micros(12_400),
            tree_construction_duration: Duration::from_millis(3),
            ambiguity_node_added: false,
        };
        assert_eq!(
            summary_of(Ok(success)),
            r#"{"error":null,"parse_ms":12,"tree_construction_ms":3}"#
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn the_summary_of_a_failure_has_its_span_and_message() {
        let json = summary_of(Err(error(Span::new(4, 7), "Expected Id")));
        assert_eq!(
            json,
            r#"{"error":{"span":{"left_extent":4,"right_extent":7},"message":"Expected Id"},"parse_ms":null,"tree_construction_ms":null}"#
        );
        let error = serde_json::from_str::<ParseSummary>(&json)
            .unwrap()
            .error
            .unwrap();
        assert_eq!(error.span, Span::new(4, 7));
        assert_eq!(error.message, "Expected Id");
    }
}

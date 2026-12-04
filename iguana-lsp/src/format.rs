//! The formatter (`iguana_compiler::format`) as an editor calls it.

use std::panic::catch_unwind;

pub use iguana_compiler::format::DEFAULT_LINE_WIDTH;
use iguana_compiler::format::{self, FormatError};
use lsp_types::{FormattingOptions, FormattingProperty};

/// Formats `source` for lines of `line_width` characters, for the Format
/// Document command of an editor.
///
/// - Returns `None` when `source` does not parse or is ambiguous.
/// - Returns `source` unchanged when a comment is in a position the formatter
///   does not support (`FormatError::UnsupportedComment`), because the
///   formatted text would not have the comment.
///
/// A panic in the parser gives `None`.
pub fn format_source(source: &str, line_width: usize) -> Option<String> {
    match catch_unwind(|| format::format_source(source, line_width)).ok()? {
        Ok(formatted) => Some(formatted),
        Err(FormatError::UnsupportedComment(_)) => Some(source.to_string()),
        Err(FormatError::Parse(_) | FormatError::Ambiguous) => None,
    }
}

/// The line width of a formatting request: its `lineWidth` option when the
/// option is a positive number, and `DEFAULT_LINE_WIDTH` otherwise. `lineWidth`
/// is an option of this server, which a client adds to the options of the
/// protocol.
pub fn line_width(options: &FormattingOptions) -> usize {
    match options.properties.get("lineWidth") {
        Some(FormattingProperty::Number(width)) if *width > 0 => *width as usize,
        _ => DEFAULT_LINE_WIDTH,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grammar_is_formatted_for_the_line_width() {
        let source = "grammar T\n\nS = \"aaaa\" \"bbbb\" \"cccc\"\n";
        assert_eq!(
            format_source(source, 100).unwrap(),
            "grammar T\n\nS\n  = \"aaaa\" \"bbbb\" \"cccc\"\n"
        );
        assert_eq!(
            format_source(source, 40).unwrap(),
            "grammar T\n\nS\n  = \"aaaa\"\n      \"bbbb\"\n      \"cccc\"\n"
        );
    }

    #[test]
    fn a_grammar_that_does_not_parse_has_no_formatted_text() {
        assert_eq!(format_source("grammar", DEFAULT_LINE_WIDTH), None);
    }

    #[test]
    fn an_unsupported_comment_leaves_the_source_unchanged() {
        let source = "grammar T\n\nS = (\"a\" // c\n | \"b\")\n";
        assert_eq!(format_source(source, DEFAULT_LINE_WIDTH).unwrap(), source);
    }

    #[test]
    fn the_line_width_is_the_option_of_the_request() {
        let options = |width| FormattingOptions {
            properties: [("lineWidth".to_string(), width)].into(),
            ..FormattingOptions::default()
        };
        assert_eq!(line_width(&options(FormattingProperty::Number(90))), 90);
        // An option that is not a positive number does not count.
        assert_eq!(
            line_width(&options(FormattingProperty::Number(0))),
            DEFAULT_LINE_WIDTH
        );
        assert_eq!(
            line_width(&options(FormattingProperty::String("90".to_string()))),
            DEFAULT_LINE_WIDTH
        );
        assert_eq!(
            line_width(&FormattingOptions::default()),
            DEFAULT_LINE_WIDTH
        );
    }
}

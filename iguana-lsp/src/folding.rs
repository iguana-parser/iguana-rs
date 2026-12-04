// Folding ranges for iggy grammars.
//
// Each syntax rule and lexical rule that spans more than one line produces a
// folding range. The range starts at the rule head line and ends at the last
// line of the rule body (or trailing comment). Annotations (@Regex, @NoLayout,
// etc.) stay visible above the fold.
//
// Two or more comments on consecutive lines, each alone on its line, produce a
// folding range of the comment kind, from the first comment to the last.

use iggy::parse_tree::{Grammar, Layout, Start, Token};
use iguana_compiler::comments::all_comments;
use iguana_compiler::grammar::def::GrammarDef;
use iguana_compiler::spans::GrammarSpans;
use iguana_runtime::input::{Input, Span};
use lsp_types::{FoldingRange, FoldingRangeKind};

pub fn folding_ranges(
    tree: &Start<&Grammar<'_>, &Layout<'_>>,
    grammar_def: &GrammarDef,
    spans: &GrammarSpans<'_>,
    input: &Input,
) -> Vec<FoldingRange> {
    let mut out = comment_ranges(&all_comments(tree), input);
    for rule in &grammar_def.syntax_rules {
        let region = spans.syntax_rule(rule);
        let rule_span = region.span;

        // Fold from the rule head, not the annotation. Rule spans include
        // leading annotations (@NoLayout, etc.), but those should stay
        // visible above the fold.
        let head_span = spans.nonterminal(&rule.head).span;
        let start_line = input.line_column(head_span.left_extent).0;
        let mut end_line = input.line_column(rule_span.right_extent).0;
        if let Some(trailing) = region.trailing_comment {
            end_line = input.line_column(trailing.right_extent).0;
        }

        if end_line > start_line {
            out.push(FoldingRange {
                start_line,
                start_character: None,
                end_line,
                end_character: None,
                kind: Some(FoldingRangeKind::Region),
                collapsed_text: None,
            });
        }
    }

    for rule in &grammar_def.lexical_rules {
        let region = spans.lexical_rule(rule);
        let rule_span = region.span;

        // Same as syntax rules: fold from the head, not @Regex etc.
        let head_span = spans.terminal(&rule.head).span;
        let start_line = input.line_column(head_span.left_extent).0;
        let mut end_line = input.line_column(rule_span.right_extent).0;
        if let Some(trailing) = region.trailing_comment {
            end_line = input.line_column(trailing.right_extent).0;
        }

        if end_line > start_line {
            out.push(FoldingRange {
                start_line,
                start_character: None,
                end_line,
                end_character: None,
                kind: Some(FoldingRangeKind::Region),
                collapsed_text: None,
            });
        }
    }

    out
}

/// The folding ranges of `comments`, the comments of a grammar in the order
/// of the source. A range is a run of two or more comments on consecutive
/// lines, each alone on its line. A comment after code on its line is not part
/// of a run, because folding from that line would hide the comments below a
/// line of code.
fn comment_ranges(comments: &[Token], input: &Input) -> Vec<FoldingRange> {
    let mut ranges = Vec::new();
    // The first and the last line of the run that is being collected.
    let mut run: Option<(u32, u32)> = None;
    let mut end_run = |run: &mut Option<(u32, u32)>| {
        if let Some((start_line, end_line)) = run.take()
            && end_line > start_line
        {
            ranges.push(FoldingRange {
                start_line,
                start_character: None,
                end_line,
                end_character: None,
                kind: Some(FoldingRangeKind::Comment),
                collapsed_text: None,
            });
        }
    };
    for comment in comments {
        let start = comment.span().left_extent;
        let (line, column) = input.line_column(start);
        let alone = input
            .chars(Span::new(start - column, start))
            .iter()
            .all(|c| c.is_whitespace());
        match run {
            Some((first, last)) if alone && line == last + 1 => run = Some((first, line)),
            _ => {
                end_run(&mut run);
                if alone {
                    run = Some((line, line));
                }
            }
        }
    }
    end_run(&mut run);
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use iguana_compiler::spans::build_spans;

    fn ranges(source: &str) -> Vec<FoldingRange> {
        use iguana_runtime::input::Input;
        let source = source.trim_prefix('\n');
        let input = Input::from(source);
        let tree_arena = iguana_runtime::arena::Arena::new();
        let crate::BuildResult::Success { tree, .. } = crate::build(&input, &tree_arena) else {
            return vec![];
        };
        let grammar_def = crate::build_grammar_def(tree, &input);
        let spans = build_spans(&grammar_def, tree, &input);
        folding_ranges(tree, &grammar_def, &spans, &input)
    }

    #[test]
    fn multiline_syntax_rule_folds() {
        let r = ranges(
            r#"
grammar T

Expr
  = "x"
  | "y"
"#,
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].start_line, 2);
        assert_eq!(r[0].end_line, 4);
    }

    #[test]
    fn annotated_single_line_lexical_rule_no_fold() {
        let r = ranges(
            r#"
grammar T

@Regex
Id = [a-z]+
"#,
        );
        // The rule head is on a single line; @Regex stays visible, no fold.
        assert_eq!(r.len(), 0);
    }

    #[test]
    fn multiple_rules_multiple_folds() {
        let r = ranges(
            r#"
grammar T

A
  = "a"
  | "b"

B
  = "c"
  | "d"
"#,
        );
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].start_line, 2);
        assert_eq!(r[1].start_line, 6);
    }

    #[test]
    fn annotated_multiline_syntax_rule_folds_from_head() {
        let r = ranges(
            r#"
grammar T

@NoLayout
Rule
  = "a"
  | "b"
"#,
        );
        assert_eq!(r.len(), 1);
        // Fold starts at the rule head, not the @NoLayout annotation.
        assert_eq!(r[0].start_line, 3);
        assert_eq!(r[0].end_line, 5);
    }

    /// The ranges of the comment kind, as (start line, end line).
    fn comment_folds(source: &str) -> Vec<(u32, u32)> {
        ranges(source)
            .into_iter()
            .filter(|r| r.kind == Some(FoldingRangeKind::Comment))
            .map(|r| (r.start_line, r.end_line))
            .collect()
    }

    #[test]
    fn comments_on_consecutive_lines_fold() {
        let folds = comment_folds(
            r#"
grammar T

// one
// two
// three
A = "a"

// alone

B
  // in a rule
  // of two lines
  = "b"
"#,
        );
        assert_eq!(folds, [(2, 4), (10, 11)]);
    }

    #[test]
    fn comments_before_the_grammar_and_at_the_end_of_the_file_fold() {
        let folds = comment_folds(
            r#"
// header
// of two lines
grammar T

A = "a"

// end
// of the file
"#,
        );
        assert_eq!(folds, [(0, 1), (6, 7)]);
    }

    #[test]
    fn a_blank_line_ends_a_run_of_comments() {
        let folds = comment_folds(
            r#"
grammar T

// one
// two

// three
// four
A = "a"
"#,
        );
        assert_eq!(folds, [(2, 3), (5, 6)]);
    }

    #[test]
    fn a_comment_after_code_is_not_in_a_run() {
        let folds = comment_folds(
            r#"
grammar T

A = "a" // after code
// one
// two
B = "b"
"#,
        );
        assert_eq!(folds, [(3, 4)]);
    }

    #[test]
    fn parse_failure_returns_empty() {
        assert!(ranges("not a grammar {{{").is_empty());
    }
}

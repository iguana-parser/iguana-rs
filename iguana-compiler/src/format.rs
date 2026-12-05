// Iggy Grammar Formatter
//
// Formatting rules:
// - Two-space indentation for `=`, `|`, and `>`
// - `=` for the first priority level, `>` for subsequent ones
// - `|` between alternatives within the same priority level
// - In a rule with an associativity (`left`, `right`, or `none`), the
//   associativities are in one column after `=`, `|`, and `>`, and every
//   alternative of the rule starts after that column
// - The caller gives the line width. `DEFAULT_LINE_WIDTH` is the default
//   line width of `iguana fmt` and of the editors
// - The body of a rule, with or without labels, is at most
//   `LABEL_GAP + LABEL_WIDTH` characters shorter than the line width. The
//   rest of the line is for the labels, and the bodies of all rules of a
//   grammar wrap at one width
// - Labels (`#Name`) are left-aligned to one column per rule (per nonterminal
//   head, not global), `LABEL_GAP` characters past the longest line of any
//   alternative in the rule, so no alternative body reaches into the label
//   column. A line that one long symbol makes longer than the body width
//   does not move the column, and its own label is `LABEL_GAP` characters
//   past it
// - A body that is longer than the body width wraps to the next line. A
//   continuation line starts two columns after the start of the alternative:
//   at column 6, or that much after the associativity column in a rule that
//   has one. The label sits at the alignment column on the last line
// - Widths are measured in characters, not bytes, so a multibyte character
//   (an accented letter in a string literal, say) counts as one column
// - Blank line between every rule
// - `@Regex` (optionally preceded by `@Layout` for a layout rule, or by
//   `@Identifier` for an identifier rule) on the line before the regex rule head
// - `@Layout` / `@NoLayout` annotation on the line before the syntax rule head
// - Regex rules with a single alternative are single-line
// - Regex rules with multiple alternatives use multi-line layout (one per line) (head = body postconditions)
// - Character classes have no internal spaces
// - Comments are emitted from Layout nodes during the tree walk
// - Final newline at end of file

use iggy::{IggyParser, parse_tree::*};
use iguana_runtime::{
    arena::Arena,
    input::{Input, Span},
    parse_tree::ParseTreeNode,
};
use rustc_hash::FxHashSet;

use crate::{
    comments::{all_comments, is_same_line},
    validation::GrammarError,
};

/// The default line width of `iguana fmt` and of the editors.
pub const DEFAULT_LINE_WIDTH: usize = 100;
/// The number of spaces between the longest line of a rule's alternatives and
/// the rule's labels.
const LABEL_GAP: usize = 2;
/// The number of characters the line width leaves for a label, with its `#`. A
/// longer label ends past the line width.
const LABEL_WIDTH: usize = 22;
const RULE_PREFIX: &str = "  = ";
const ALT_PREFIX: &str = "  | ";
const PRIO_PREFIX: &str = "  > ";
/// The indent of a continuation line. A rule with an associativity column adds
/// the width of the column.
const CONT_INDENT: &str = "      ";

/// The reason a grammar has no formatted text.
#[derive(Debug)]
pub enum FormatError {
    /// The grammar does not parse.
    Parse(GrammarError),
    /// The grammar has more than one parse tree.
    Ambiguous,
    /// The comment at the span is in a position the formatter does not
    /// support, for example inside a group, such as after `"a"` in
    /// `("a" | "b")`. The formatted text would not have the comment.
    UnsupportedComment(Span),
}

/// Formats `source` for lines of `line_width` characters. The line endings of
/// the formatted text follow the first line of `source`: CRLF when that line
/// ends with CRLF, and LF when it does not.
///
/// A comment is never wrapped, and a symbol is never split, so a line with
/// either can be longer than `line_width`.
pub fn format_source(source: &str, line_width: usize) -> Result<String, FormatError> {
    let input = Input::from(source);
    let parser_arena = Arena::new();
    let tree_arena = Arena::new();
    let success = IggyParser::new(&input, &parser_arena)
        .parse_grammar(&tree_arena)
        .map_err(|error| {
            FormatError::Parse(GrammarError {
                message: error.message,
                span: error.span,
            })
        })?;
    // The flag is set for an ambiguity anywhere in the parse, also in a part
    // the tree does not have. The tree is checked as well.
    if success.ambiguity_node_added && success.tree.node.as_parse_tree().contains_ambiguity() {
        return Err(FormatError::Ambiguous);
    }
    let tree = &success.tree;
    let mut formatter = Formatter::new(tree, &input, line_width);
    let formatted = formatter.format_grammar(tree);
    if let Some(comment) = formatter.first_unemitted_comment() {
        return Err(FormatError::UnsupportedComment(comment));
    }
    // The formatter writes LF line endings.
    if uses_crlf(source) {
        Ok(formatted.replace('\n', "\r\n"))
    } else {
        Ok(formatted)
    }
}

/// Whether the first line of `source` ends with CRLF.
fn uses_crlf(source: &str) -> bool {
    source
        .find('\n')
        .is_some_and(|i| source[..i].ends_with('\r'))
}

struct Formatter<'a> {
    input: &'a Input,
    line_width: usize,
    comments: Vec<Token>,
    emitted_comments: FxHashSet<Span>,
}

/// An alternative formatted into parts, before label alignment.
struct FormattedAlt {
    lines: Vec<String>,
    label: Option<String>,
    separator: Option<Span>,
}

impl<'a> Formatter<'a> {
    fn new(tree: &Start<&Grammar<'a>, &Layout<'a>>, input: &'a Input, line_width: usize) -> Self {
        Self {
            input,
            line_width,
            comments: all_comments(tree),
            emitted_comments: FxHashSet::default(),
        }
    }

    /// The width of the body of a rule, which is the line width without the
    /// room for the labels. A rule without labels has the same width, so that
    /// the bodies of all rules wrap at one width.
    fn body_width(&self) -> usize {
        self.line_width.saturating_sub(LABEL_GAP + LABEL_WIDTH)
    }

    /// The span of the first comment of the grammar that the formatted text
    /// does not have.
    fn first_unemitted_comment(&self) -> Option<Span> {
        self.comments
            .iter()
            .map(|comment| comment.span())
            .find(|span| !self.emitted_comments.contains(span))
    }

    /// Emits comments from a layout node. A comment on the line of `previous`
    /// is emitted after one space. Each standalone comment starts on its own
    /// line after `standalone_indent`. Returns whether the call emitted any
    /// comment.
    fn emit_comments(
        &mut self,
        out: &mut String,
        layout: &Layout,
        previous: Span,
        standalone_indent: &str,
    ) -> bool {
        let comments: Vec<_> = layout.line_comments().collect();
        self.emit_comment_tokens(out, comments, previous, standalone_indent)
    }

    fn emit_trailing_comments(
        &mut self,
        out: &mut String,
        layout: &Layout,
        previous: Span,
    ) -> bool {
        let comments: Vec<_> = layout.line_comments().collect();
        if comments.is_empty()
            || comments.iter().any(|comment| {
                comment.span().left_extent < previous.right_extent
                    || !is_same_line(
                        self.input,
                        comment.span().left_extent,
                        previous.right_extent,
                    )
            })
        {
            return false;
        }
        self.emit_comment_tokens(out, comments, previous, "")
    }

    fn emit_trailing_comment_between(
        &mut self,
        out: &mut String,
        left: u32,
        right: u32,
        previous: Span,
    ) -> bool {
        let Some(comment) = self.unemitted_comments_between(left, right).next() else {
            return false;
        };
        if !is_same_line(
            self.input,
            comment.span().left_extent,
            previous.right_extent,
        ) {
            return false;
        }
        self.emit_comment_tokens(out, vec![comment], previous, "")
    }

    fn emit_comments_between(
        &mut self,
        out: &mut String,
        left: u32,
        right: u32,
        previous: Span,
        standalone_indent: &str,
    ) -> bool {
        let comments = self.unemitted_comments_between(left, right).collect();
        self.emit_comment_tokens(out, comments, previous, standalone_indent)
    }

    fn unemitted_comments_between(
        &self,
        left: u32,
        right: u32,
    ) -> impl Iterator<Item = Token> + '_ {
        self.comments.iter().copied().filter(move |comment| {
            let start = comment.span().left_extent;
            start >= left && start < right && !self.emitted_comments.contains(&comment.span())
        })
    }

    /// Emits comments at a grammar-construct boundary.
    ///
    /// Each standalone comment block follows one of four placement rules:
    ///
    /// - **Blank line only after.** The formatter attaches the block to the
    ///   preceding construct.
    /// - **Blank line only before.** The formatter attaches the block to the
    ///   following construct.
    /// - **Blank lines on both sides.** The formatter separates the block from
    ///   both constructs.
    /// - **No blank line on either side.** The formatter cannot determine the
    ///   attachment. The block stays unemitted, and `format_source` returns
    ///   `FormatError::UnsupportedComment`.
    ///
    /// A blank line separates consecutive blocks, so every block after the first
    /// has a blank line before it. When `following` is `None`, the end of the
    /// document acts as a blank line after the final block. When `after_header`
    /// is true, `previous` is the `grammar` header, which does not take a comment
    /// below it. The first block is then placed as if a blank line preceded it,
    /// and a blank line separates it from the header.
    fn emit_rule_boundary_comments(
        &mut self,
        out: &mut String,
        previous: Span,
        following: Option<Span>,
        previous_indent: &str,
        after_header: bool,
    ) {
        let right = following.map_or_else(|| self.input.len(), |span| span.left_extent);
        self.emit_trailing_comment_between(out, previous.right_extent, right, previous);

        let comments: Vec<_> = self
            .unemitted_comments_between(previous.right_extent, right)
            .collect();
        if comments.is_empty() {
            if following.is_some() {
                out.push_str("\n\n");
            }
            return;
        }

        let blank_before = after_header
            || self.has_blank_line_between(previous.right_extent, comments[0].span().left_extent);
        let blank_after = following.is_none_or(|span| {
            self.has_blank_line_between(
                comments.last().unwrap().span().right_extent,
                span.left_extent,
            )
        });
        let block_boundaries: Vec<_> = comments
            .windows(2)
            .enumerate()
            .filter_map(|(index, pair)| {
                self.has_blank_line_between(pair[0].span().right_extent, pair[1].span().left_extent)
                    .then_some(index + 1)
            })
            .collect();

        if !blank_before && !blank_after && block_boundaries.is_empty() {
            out.push_str("\n\n");
            return;
        }

        if after_header {
            out.push_str("\n\n");
        }
        let mut block_start = 0;
        let mut source_previous = previous;
        for block_end in block_boundaries
            .iter()
            .copied()
            .chain(std::iter::once(comments.len()))
        {
            let block_blank_before = block_start > 0 || blank_before;
            let block_blank_after = block_end < comments.len() || blank_after;
            let indent = if !block_blank_before && block_blank_after {
                previous_indent
            } else {
                ""
            };
            let block = comments[block_start..block_end].to_vec();
            self.emit_comment_tokens(out, block, source_previous, indent);
            source_previous = comments[block_end - 1].span();
            block_start = block_end;
        }

        if following.is_some() {
            if blank_after {
                out.push_str("\n\n");
            } else {
                out.push('\n');
            }
        }
    }

    fn has_blank_line_between(&self, left: u32, right: u32) -> bool {
        let left_line = self.input.line_column(left).0;
        let right_line = self.input.line_column(right).0;
        right_line.saturating_sub(left_line) > 1
    }

    fn emit_comment_tokens(
        &mut self,
        out: &mut String,
        comments: Vec<Token>,
        previous: Span,
        standalone_indent: &str,
    ) -> bool {
        let mut emitted_any = false;
        let mut source_previous = previous.right_extent;
        for comment in comments {
            if self.emitted_comments.contains(&comment.span()) {
                source_previous = comment.span().right_extent;
                continue;
            }
            if !out.is_empty()
                && !out.ends_with('\n')
                && is_same_line(self.input, comment.span().left_extent, source_previous)
            {
                out.push(' ');
                out.push_str(&self.input.text(comment.span()));
            } else {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                if !out.is_empty()
                    && !out.ends_with("\n\n")
                    && self.has_blank_line_between(source_previous, comment.span().left_extent)
                {
                    out.push('\n');
                }
                out.push_str(standalone_indent);
                out.push_str(&self.input.text(comment.span()));
            }
            self.emitted_comments.insert(comment.span());
            source_previous = comment.span().right_extent;
            emitted_any = true;
        }
        emitted_any
    }

    fn format_grammar(&mut self, tree: &Start<&Grammar<'a>, &Layout<'a>>) -> String {
        let mut out = String::new();
        let grammar = tree.node;

        let last_comment_before_grammar = tree.before.line_comments().last();
        self.emit_comments(&mut out, tree.before, Span::new(0, 0), "");
        if !out.is_empty() {
            out.push('\n');
            let grammar_start = first_syntax_token(grammar.as_parse_tree()).unwrap();
            if last_comment_before_grammar.is_some_and(|comment| {
                self.has_blank_line_between(comment.span().right_extent, grammar_start.left_extent)
            }) {
                out.push('\n');
            }
        }

        if let Some(ignore_case) = grammar.ignore_case().value() {
            out.push_str("@IgnoreCase");
            self.emit_comments(&mut out, grammar.layout_1(), ignore_case.span(), "");
            out.push('\n');
        }

        // grammar Name
        out.push_str("grammar ");
        out.push_str(&self.input.text(grammar.name().span()));
        self.emit_trailing_comments(&mut out, grammar.layout_5(), grammar.name().span());

        // Rules
        let rules: Vec<_> = grammar.rules().rules().collect();
        let mut previous_indent = "";
        for (index, rule) in rules.iter().enumerate() {
            let previous = if index == 0 {
                grammar.name().span()
            } else {
                last_syntax_token(rules[index - 1].as_parse_tree()).unwrap()
            };
            let current = first_syntax_token(rule.as_parse_tree()).unwrap();
            self.emit_rule_boundary_comments(
                &mut out,
                previous,
                Some(current),
                previous_indent,
                index == 0,
            );
            previous_indent = self.format_rule(&mut out, rule);
        }

        let previous = rules
            .last()
            .and_then(|rule| last_syntax_token(rule.as_parse_tree()))
            .unwrap_or_else(|| grammar.name().span());
        self.emit_rule_boundary_comments(
            &mut out,
            previous,
            None,
            previous_indent,
            rules.is_empty(),
        );
        out.push('\n');
        out
    }

    /// Returns the indentation of the rule body, which an attached comment shares.
    fn format_rule(&mut self, out: &mut String, rule: &Rule) -> &'static str {
        match rule {
            Rule::SyntaxRule { syntax_rule, .. } => {
                self.format_syntax_rule(out, syntax_rule);
                "  "
            }
            Rule::RegexRule { regex_rule, .. } => {
                if self.format_regex_rule(out, regex_rule) {
                    "  "
                } else {
                    ""
                }
            }
            Rule::Amb(_) => unreachable!("ambiguous trees are rejected before this point"),
        }
    }

    fn symbol_to_string(&self, symbol: &Symbol) -> String {
        let mut s = String::new();
        self.format_symbol(&mut s, symbol);
        s
    }

    fn regex_to_string(&self, regex: &Regex) -> String {
        let mut s = String::new();
        self.format_regex(&mut s, regex);
        s
    }

    fn format_syntax_rule(&mut self, out: &mut String, rule: &SyntaxRule) {
        if let Some(annotation) = rule.annotation().value() {
            self.format_annotation(out, annotation);
            self.emit_comments(out, rule.layout_1(), annotation.span(), "");
            out.push('\n');
        }

        out.push_str(&self.input.text(rule.head().span()));
        self.emit_comments(out, rule.layout_3(), rule.head().span(), "  ");

        // Pass 1: format alternatives, keep references to originals
        let priority_levels: Vec<_> = rule.priority_levels().priority_levels().collect();
        let priority_separators = priority_level_separators(rule.priority_levels());
        let body_width = self.body_width();
        let mut formatted_alts: Vec<(FormattedAlt, &Alternative)> = Vec::new();

        // The associativity of each priority level, and the width of the
        // column that holds it. The column is as wide as the longest
        // associativity of the rule, and every alternative of the rule starts
        // after it, so the alternatives start in one column. A rule without an
        // associativity does not have the column.
        let associativities: Vec<Option<&str>> = priority_levels
            .iter()
            .map(|pl| {
                pl.associativity().value().map(|a| match a {
                    Associativity::Alt0 { .. } => "left",
                    Associativity::Alt1 { .. } => "right",
                    Associativity::Alt2 { .. } => "none",
                    Associativity::Amb(_) => {
                        unreachable!("ambiguous trees are rejected before this point")
                    }
                })
            })
            .collect();
        let assoc_width = associativities
            .iter()
            .flatten()
            .map(|assoc| assoc.len() + 1)
            .max()
            .unwrap_or(0);
        let cont_indent = format!("{CONT_INDENT}{:assoc_width$}", "");

        for (pi, pl) in priority_levels.iter().enumerate() {
            let prefix_first = if pi == 0 { RULE_PREFIX } else { PRIO_PREFIX };
            let alternatives: Vec<_> = pl.alternatives().alternatives().collect();
            let alt_separators = alternative_separators(pl.alternatives());

            for (ai, alt) in alternatives.iter().enumerate() {
                // The associativity of a level is written on its first
                // alternative.
                let assoc = if ai == 0 { associativities[pi] } else { None };
                let prefix = format!(
                    "{}{:assoc_width$}",
                    if ai == 0 { prefix_first } else { ALT_PREFIX },
                    assoc.unwrap_or("")
                );
                let mut chunks: Vec<String> = Vec::new();
                let label = match alt {
                    Alternative::Symbols { symbols, label, .. } => {
                        for sym in symbols.symbols() {
                            chunks.push(self.symbol_to_string(sym));
                        }
                        label.value()
                    }
                    Alternative::Empty { label, .. } => {
                        chunks.push("()".to_string());
                        label.value()
                    }
                    Alternative::Amb(_) => {
                        unreachable!("ambiguous trees are rejected before this point")
                    }
                }
                .map(|t| self.input.text(t.span()));
                let lines = wrap_chunks(&prefix, &chunks, &cont_indent, body_width);
                let separator = if ai > 0 {
                    Some(alt_separators[ai - 1])
                } else if pi > 0 {
                    Some(priority_separators[pi - 1])
                } else {
                    None
                };
                formatted_alts.push((
                    FormattedAlt {
                        lines,
                        label,
                        separator,
                    },
                    alt,
                ));
            }
        }

        // Compute label alignment column from the longest line of any
        // alternative, including the first lines of wrapped alternatives, so no
        // alternative body reaches into the label column. A line is longer
        // than body_width only when it has a single symbol that does not fit.
        // Such a line does not count, because it would move the labels of the
        // whole rule to the right.
        let label_column = formatted_alts
            .iter()
            .flat_map(|(fa, _)| &fa.lines)
            .map(|line| line.chars().count())
            .filter(|&len| len <= body_width)
            .max()
            .unwrap_or(0)
            + LABEL_GAP;

        // Pass 2: emit with alignment, visit layout nodes for comments
        let mut prev_span = rule.head().span();
        for (fa, alt) in &formatted_alts {
            if let Some(separator) = fa.separator {
                self.emit_comments_between(
                    out,
                    prev_span.right_extent,
                    separator.left_extent,
                    prev_span,
                    "  ",
                );
            }
            out.push('\n');
            for (i, line) in fa.lines.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                out.push_str(line);
            }
            if let Some(ref label) = fa.label {
                // A last line within body_width is one of the lines in
                // label_column's max, so the label is in the column. The label
                // of a longer line is LABEL_GAP spaces after the line.
                let last_len = fa.lines.last().unwrap().chars().count();
                for _ in 0..label_column.saturating_sub(last_len).max(LABEL_GAP) {
                    out.push(' ');
                }
                out.push_str(label);
                prev_span = match alt {
                    Alternative::Symbols { label, .. } | Alternative::Empty { label, .. } => {
                        label.value().unwrap().span()
                    }
                    Alternative::Amb(_) => {
                        unreachable!("ambiguous trees are rejected before this point")
                    }
                };
            } else {
                match alt {
                    Alternative::Symbols { symbols, .. } => {
                        if let Some(last_sym) = symbols.symbols().last() {
                            prev_span = last_sym.span();
                        }
                    }
                    Alternative::Empty { lit_2, .. } => prev_span = lit_2.span(),
                    Alternative::Amb(_) => {
                        unreachable!("ambiguous trees are rejected before this point")
                    }
                }
            }
            let layout = match alt {
                Alternative::Symbols { layout, .. } => *layout,
                Alternative::Empty { layout_3, .. } => *layout_3,
                Alternative::Amb(_) => {
                    unreachable!("ambiguous trees are rejected before this point")
                }
            };
            self.emit_trailing_comments(out, layout, prev_span);
        }
    }

    fn format_annotation(&self, out: &mut String, annotation: &Annotation) {
        match annotation {
            Annotation::NoLayout { .. } => out.push_str("@NoLayout"),
            Annotation::Layout { .. } => out.push_str("@Layout"),
            Annotation::Amb(_) => unreachable!("ambiguous trees are rejected before this point"),
        }
    }

    fn format_symbols<'i>(&self, out: &mut String, symbols: impl Iterator<Item = &'i Symbol<'i>>) {
        for (i, s) in symbols.enumerate() {
            if i > 0 {
                out.push(' ');
            }
            self.format_symbol(out, s);
        }
    }

    fn format_symbol(&self, out: &mut String, symbol: &Symbol) {
        match symbol {
            Symbol::Identifier { identifier, .. } => {
                out.push_str(&self.input.text(identifier.span()));
            }
            Symbol::Literal { literal, .. } => {
                out.push_str(&self.input.text(literal.span()));
            }
            Symbol::Paren { seqs, .. } => {
                out.push('(');
                for (i, seq) in seqs.symbols().enumerate() {
                    if i > 0 {
                        out.push_str(" | ");
                    }
                    self.format_symbols(out, seq);
                }
                out.push(')');
            }
            Symbol::Star { symbol, .. } => {
                self.format_symbol(out, symbol);
                out.push('*');
            }
            Symbol::Plus { symbol, .. } => {
                self.format_symbol(out, symbol);
                out.push('+');
            }
            Symbol::Opt { symbol, .. } => {
                self.format_symbol(out, symbol);
                out.push('?');
            }
            Symbol::StarSep { symbol, sep, .. } => {
                out.push_str("{ ");
                self.format_symbol(out, symbol);
                out.push(' ');
                self.format_symbol(out, sep);
                out.push_str(" }*");
            }
            Symbol::PlusSep { symbol, sep, .. } => {
                out.push_str("{ ");
                self.format_symbol(out, symbol);
                out.push(' ');
                self.format_symbol(out, sep);
                out.push_str(" }+");
            }
            Symbol::PostCondition {
                symbol, conditions, ..
            } => {
                self.format_symbol(out, symbol);
                // The grammar accepts the conditions in any order. The
                // formatter emits them in canonical order.
                let mut excludes = Vec::new();
                let mut excepts = Vec::new();
                let mut required = Vec::new();
                let mut follow = Vec::new();
                let mut layout_aware_follow = Vec::new();
                for condition in conditions.post_conditions() {
                    match condition {
                        PostCondition::Exclude { identifier, .. } => {
                            excludes.push(identifier.span())
                        }
                        PostCondition::Except { operand, .. } => excepts.push(operand.span()),
                        PostCondition::Require { operand, .. } => required.push(operand.span()),
                        PostCondition::FollowRestriction { operand, .. } => {
                            follow.push(operand.span())
                        }
                        PostCondition::LayoutAwareFollowRestriction { operand, .. } => {
                            layout_aware_follow.push(operand.span())
                        }
                        PostCondition::Amb(_) => {
                            unreachable!("ambiguous trees are rejected before this point")
                        }
                    }
                }
                for (operator, spans) in [
                    ("!", excludes),
                    (" \\ ", excepts),
                    (" & ", required),
                    (" !>> ", follow),
                    (" !>>> ", layout_aware_follow),
                ] {
                    for span in spans {
                        out.push_str(operator);
                        out.push_str(&self.input.text(span));
                    }
                }
            }
            Symbol::PreCondition {
                conditions, symbol, ..
            } => {
                for condition in conditions.pre_conditions() {
                    out.push_str(&self.input.text(condition.operand().span()));
                    out.push_str(" !<< ");
                }
                self.format_symbol(out, symbol);
            }
            Symbol::Labeled { label, symbol, .. } => {
                out.push_str(&self.input.text(label.span()));
                out.push(':');
                self.format_symbol(out, symbol);
            }
            Symbol::Amb(_) => unreachable!("ambiguous trees are rejected before this point"),
        }
    }

    fn postconditions_to_string(&self, rule: &RegexRule) -> String {
        let mut s = String::new();
        for condition in rule.regex_post_conditions().regex_post_conditions() {
            match condition {
                RegexPostCondition::Except { regex_operand, .. } => {
                    s.push_str(" \\ ");
                    self.format_regex_operand(&mut s, regex_operand);
                }
                RegexPostCondition::FollowRestriction { regex_operand, .. } => {
                    s.push_str(" !>> ");
                    self.format_regex_operand(&mut s, regex_operand);
                }
                RegexPostCondition::Amb(_) => {
                    unreachable!("ambiguous trees are rejected before this point")
                }
            }
        }
        s
    }

    /// Formats a lexical rule and reports whether its body spans multiple lines.
    fn format_regex_rule(&mut self, out: &mut String, rule: &RegexRule) -> bool {
        let mut annotations = Vec::new();
        if let Some(token) = rule.layout().value() {
            annotations.push(("@Layout", token.span()));
        }
        if let Some(token) = rule.id_annot().value() {
            annotations.push(("@Identifier", token.span()));
        }
        annotations.push(("@Regex", rule.lit_4().span()));
        for (index, (text, span)) in annotations.iter().enumerate() {
            out.push_str(text);
            let next = annotations
                .get(index + 1)
                .map_or_else(|| rule.identifier().span(), |(_, span)| *span);
            if self.emit_comments_between(out, span.right_extent, next.left_extent, *span, "") {
                out.push('\n');
            } else if index + 1 < annotations.len() {
                out.push(' ');
            } else {
                out.push('\n');
            }
        }

        let groups: Vec<Vec<_>> = rule
            .body()
            .regexes()
            .map(|group| group.collect::<Vec<_>>())
            .collect();

        let mut pre_prefix = String::new();
        for pre in rule.regex_pre_conditions().regex_pre_conditions() {
            self.format_regex_operand(&mut pre_prefix, pre.regex_operand());
            pre_prefix.push_str(" !<< ");
        }
        let pre_str = pre_prefix.as_str();
        let postcond = self.postconditions_to_string(rule);
        let name_span = rule.identifier().span();
        let name = self.input.text(name_span);
        let comments_after_name = self
            .unemitted_comments_between(name_span.right_extent, rule.lit_8().span().left_extent)
            .next()
            .is_some();

        if groups.len() > 1 {
            // Multi-alt: name on its own line, each alt on its own line(s)
            out.push_str(&name);
            self.emit_comments_between(
                out,
                name_span.right_extent,
                rule.lit_8().span().left_extent,
                name_span,
                "",
            );
            for (i, group) in groups.iter().enumerate() {
                let chunks: Vec<String> = group.iter().map(|r| self.regex_to_string(r)).collect();
                let prefix = if i == 0 {
                    format!("{}{}", RULE_PREFIX, pre_str)
                } else {
                    ALT_PREFIX.to_string()
                };
                let lines = wrap_chunks(&prefix, &chunks, CONT_INDENT, self.body_width());
                for (j, line) in lines.iter().enumerate() {
                    out.push('\n');
                    out.push_str(line);
                    if i == groups.len() - 1 && j == lines.len() - 1 {
                        out.push_str(&postcond);
                    }
                }
            }
            true
        } else {
            // Single-alt: try single line first
            let chunks: Vec<String> = groups[0].iter().map(|r| self.regex_to_string(r)).collect();
            let body = chunks.join(" ");
            let single = format!("{} = {}{}{}", name, pre_str, body, postcond);

            if single.chars().count() <= self.body_width() && !comments_after_name {
                out.push_str(&single);
                false
            } else {
                // Too long: name on its own line, wrapped body
                out.push_str(&name);
                self.emit_comments_between(
                    out,
                    name_span.right_extent,
                    rule.lit_8().span().left_extent,
                    name_span,
                    "",
                );
                let prefix = format!("{}{}", RULE_PREFIX, pre_str);
                let mut lines = wrap_chunks(&prefix, &chunks, CONT_INDENT, self.body_width());
                if let Some(last) = lines.last_mut() {
                    last.push_str(&postcond);
                }
                for line in &lines {
                    out.push('\n');
                    out.push_str(line);
                }
                true
            }
        }
    }

    fn format_regexes<'i>(&self, out: &mut String, regexes: impl Iterator<Item = &'i Regex<'i>>) {
        for (i, r) in regexes.enumerate() {
            if i > 0 {
                out.push(' ');
            }
            self.format_regex(out, r);
        }
    }

    fn format_regex(&self, out: &mut String, regex: &Regex) {
        match regex {
            Regex::Plus { regex, .. } => {
                self.format_regex(out, regex);
                out.push('+');
            }
            Regex::Star { regex, .. } => {
                self.format_regex(out, regex);
                out.push('*');
            }
            Regex::Opt { regex, .. } => {
                self.format_regex(out, regex);
                out.push('?');
            }
            Regex::Paren { seqs, .. } => {
                out.push('(');
                for (i, seq) in seqs.regexes().enumerate() {
                    if i > 0 {
                        out.push_str(" | ");
                    }
                    self.format_regexes(out, seq);
                }
                out.push(')');
            }
            Regex::CharClass { char_class, .. } => {
                self.format_char_class(out, char_class);
            }
            Regex::Char { char, .. } => {
                out.push_str(&self.input.text(char.span()));
            }
            Regex::Literal { literal, .. } => {
                out.push_str(&self.input.text(literal.span()));
            }
            Regex::Identifier { identifier, .. } => {
                out.push_str(&self.input.text(identifier.span()));
            }
            Regex::Amb(_) => unreachable!("ambiguous trees are rejected before this point"),
        }
    }

    /// Formats a restriction operand of a lexical rule. A character class is
    /// formatted as in a regex, and any other operand is a single token.
    fn format_regex_operand(&self, out: &mut String, operand: &RegexOperand) {
        match operand {
            RegexOperand::CharClass { char_class, .. } => self.format_char_class(out, char_class),
            RegexOperand::Amb(_) => unreachable!("ambiguous trees are rejected before this point"),
            _ => out.push_str(&self.input.text(operand.span())),
        }
    }

    fn format_char_class(&self, out: &mut String, cc: &CharClass) {
        if cc.neg().value().is_some() {
            out.push('!');
        }
        out.push('[');
        for re in cc.range_elements().range_elements() {
            match re {
                RangeElement::Alt0 { range, .. } => {
                    out.push_str(&self.input.text(range.start().span()));
                    out.push('-');
                    out.push_str(&self.input.text(range.end().span()));
                }
                RangeElement::Alt1 { range_char, .. } => {
                    out.push_str(&self.input.text(range_char.span()));
                }
                RangeElement::Amb(_) => {
                    unreachable!("ambiguous trees are rejected before this point")
                }
            }
        }
        out.push(']');
    }
}

fn first_syntax_token(tree: ParseTree<'_>) -> Option<Span> {
    match tree {
        ParseTree::Layout(_) => None,
        ParseTree::Token(token) => Some(token.span()),
        _ => tree.children().into_iter().find_map(first_syntax_token),
    }
}

fn last_syntax_token(tree: ParseTree<'_>) -> Option<Span> {
    match tree {
        ParseTree::Layout(_) => None,
        ParseTree::Token(token) => Some(token.span()),
        _ => tree
            .children()
            .into_iter()
            .rev()
            .find_map(last_syntax_token),
    }
}

fn priority_level_separators(priority_levels: &Plus1<'_>) -> Vec<Span> {
    let mut separators = Vec::new();
    collect_priority_level_separators(priority_levels, &mut separators);
    separators
}

fn collect_priority_level_separators(priority_levels: &Plus1<'_>, separators: &mut Vec<Span>) {
    match priority_levels {
        Plus1::Alt0 {
            priority_levels_0,
            lit_2,
            ..
        } => {
            collect_priority_level_separators(priority_levels_0, separators);
            separators.push(lit_2.span());
        }
        Plus1::Alt1 { .. } => {}
        Plus1::Amb(_) => unreachable!("ambiguous trees are rejected before this point"),
    }
}

fn alternative_separators(alternatives: &Plus6<'_>) -> Vec<Span> {
    let mut separators = Vec::new();
    collect_alternative_separators(alternatives, &mut separators);
    separators
}

fn collect_alternative_separators(alternatives: &Plus6<'_>, separators: &mut Vec<Span>) {
    match alternatives {
        Plus6::Alt0 {
            alternatives_0,
            lit_2,
            ..
        } => {
            collect_alternative_separators(alternatives_0, separators);
            separators.push(lit_2.span());
        }
        Plus6::Alt1 { .. } => {}
        Plus6::Amb(_) => unreachable!("ambiguous trees are rejected before this point"),
    }
}

/// Wrap a sequence of atomic chunks across lines, breaking only between chunks.
fn wrap_chunks(
    prefix: &str,
    chunks: &[String],
    cont_indent: &str,
    max_width: usize,
) -> Vec<String> {
    let single_line = format!("{}{}", prefix, chunks.join(" "));
    if single_line.chars().count() <= max_width {
        return vec![single_line];
    }

    let mut lines = Vec::new();
    let mut current = String::from(prefix);

    for (i, chunk) in chunks.iter().enumerate() {
        if i == 0 {
            current.push_str(chunk);
        } else if current.chars().count() + 1 + chunk.chars().count() <= max_width {
            current.push(' ');
            current.push_str(chunk);
        } else {
            lines.push(current);
            current = format!("{}{}", cont_indent, chunk);
        }
    }
    if !current.is_empty() && current != cont_indent {
        lines.push(current);
    }

    if lines.is_empty() {
        vec![single_line]
    } else {
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formatted text as an editor gets it: `source` unchanged when a
    /// comment is in an unsupported position, and `None` when `source` does
    /// not parse or is ambiguous.
    fn format_default(source: &str) -> Option<String> {
        match format_source(source, DEFAULT_LINE_WIDTH) {
            Ok(formatted) => Some(formatted),
            Err(FormatError::UnsupportedComment(_)) => Some(source.to_string()),
            Err(FormatError::Parse(_) | FormatError::Ambiguous) => None,
        }
    }

    #[test]
    fn test_simple_grammar() {
        let input = "grammar  Test\n\nRule\n  = \"hello\"\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(formatted, "grammar Test\n\nRule\n  = \"hello\"\n");
    }

    #[test]
    fn test_multiple_alternatives() {
        let input = "grammar T\n\nA\n  = \"x\"  #X\n  | \"y\"  #Y\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(formatted, "grammar T\n\nA\n  = \"x\"  #X\n  | \"y\"  #Y\n");
    }

    #[test]
    fn test_priority_levels() {
        let input = "grammar T\n\nA\n  = \"x\"\n  > \"y\"\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(formatted, "grammar T\n\nA\n  = \"x\"\n  > \"y\"\n");
    }

    #[test]
    fn test_crlf_line_endings() {
        let lf = "grammar T\n\n// Expressions\nA\n  = \"x\" // first\n  > \"y\"\n";
        let crlf = lf.replace('\n', "\r\n");
        assert_eq!(format_default(lf).unwrap(), lf);
        assert_eq!(format_default(&crlf).unwrap(), crlf);
        let unformatted = "grammar T\r\n\r\n// Expressions\r\nA = \"x\" // first\r\n> \"y\"\r\n";
        assert_eq!(format_default(unformatted).unwrap(), crlf);
    }

    #[test]
    fn test_comments_before_alternatives_and_priority_levels() {
        let input = r#"grammar       Test

S
=    "a"
// explanation of the next alternative
|     "b"
// explanation of the next priority level
>   left   "c"
"#;
        let expected = r#"grammar Test

S
  =      "a"
  // explanation of the next alternative
  |      "b"
  // explanation of the next priority level
  > left "c"
"#;

        let formatted = format_default(input).unwrap();
        assert_eq!(formatted, expected);
        for comment in [
            "// explanation of the next alternative",
            "// explanation of the next priority level",
        ] {
            assert_eq!(formatted.matches(comment).count(), 1);
        }
        assert_eq!(format_default(&formatted).unwrap(), expected);
    }

    #[test]
    fn test_regex_rule() {
        let input = "grammar T\n\n@Regex\nId = [a-zA-Z]+\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(formatted, "grammar T\n\n@Regex\nId = [a-zA-Z]+\n");
    }

    #[test]
    fn test_identifier_regex_rule() {
        let input = "grammar T\n\n@Identifier   @Regex\nId = [a-z]+\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(formatted, "grammar T\n\n@Identifier @Regex\nId = [a-z]+\n");
    }

    #[test]
    fn test_regex_rule_multi_alt() {
        let input = "grammar T\n\n@Regex\nInt = Dec | Hex | Oct\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(
            formatted,
            "grammar T\n\n@Regex\nInt\n  = Dec\n  | Hex\n  | Oct\n"
        );
    }

    #[test]
    fn test_layout_aware_follow_restriction() {
        let input = "grammar T\n\nS\n  = A  !>>>  B\n\n@Regex\nA = \"a\"\n\n@Regex\nB = \"b\"\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(
            formatted,
            "grammar T\n\nS\n  = A !>>> B\n\n@Regex\nA = \"a\"\n\n@Regex\nB = \"b\"\n"
        );
    }

    #[test]
    fn test_literal_restriction_operands() {
        let input = "grammar T\n\nS\n  = \"+\"  !<<  A  !>>  \"+\"  !>>>  i\"else\"  \\  s\"Do\"\n\n@Regex\nA = \"a\"\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(
            formatted,
            "grammar T\n\nS\n  = \"+\" !<< A \\ s\"Do\" !>> \"+\" !>>> i\"else\"\n\n@Regex\nA = \"a\"\n"
        );
    }

    #[test]
    fn test_lexical_precede_restriction_list() {
        let input = "grammar T\n\nS\n  = A\n\n@Regex\nA = 'x'  !<<  [ 0-9 ]  !<<  \"a\"\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(
            formatted,
            "grammar T\n\nS\n  = A\n\n@Regex\nA = 'x' !<< [0-9] !<< \"a\"\n"
        );
    }

    #[test]
    fn test_lexical_restriction_operands() {
        let input = "grammar T\n\nS\n  = A\n\n@Regex\nA = 'x'  !<<  \"a\"  \\  i\"ab\"  !>>  [ a-z 0-9 ]  !>>  s\"b\"\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(
            formatted,
            "grammar T\n\nS\n  = A\n\n@Regex\nA = 'x' !<< \"a\" \\ i\"ab\" !>> [a-z0-9] !>> s\"b\"\n"
        );
    }

    #[test]
    fn test_postfix_conditions_normalized() {
        let input = r#"grammar T

S
  = A !>> B & R \ K !X A

A
  = "a" #X

B
  = "b"

@Regex
K = "k"

@Regex
R = "a"
"#;
        let expected = r#"grammar T

S
  = A!X \ K & R !>> B A

A
  = "a"  #X

B
  = "b"

@Regex
K = "k"

@Regex
R = "a"
"#;
        assert_eq!(format_default(input).unwrap(), expected);
    }

    #[test]
    fn test_precede_restriction_list() {
        let input = r#"grammar T

S
  = X  !<<  Y  !<<  A

A
  = "a"

@Regex
X = "x"

@Regex
Y = "y"
"#;
        let expected = r#"grammar T

S
  = X !<< Y !<< A

A
  = "a"

@Regex
X = "x"

@Regex
Y = "y"
"#;
        assert_eq!(format_default(input).unwrap(), expected);
    }

    #[test]
    fn test_label_alignment() {
        let input = "grammar T\n\nS\n  = \"a\" #Short\n  | \"longer\" \"alt\" #Long\n";
        let formatted = format_default(input).unwrap();
        let lines: Vec<_> = formatted.lines().collect();
        let short_line = lines.iter().find(|l| l.contains("#Short")).unwrap();
        let long_line = lines.iter().find(|l| l.contains("#Long")).unwrap();
        let short_col = short_line.find('#').unwrap();
        let long_col = long_line.find('#').unwrap();
        assert_eq!(short_col, long_col);
    }

    #[test]
    fn test_label_alignment_with_wrapped_alternative() {
        // When an alternative is long enough to wrap, its first line must not
        // reach into the label column: every label aligns past every body line.
        let long_alt = "Sym ".repeat(30);
        let input = format!("grammar T\n\nS\n  = \"a\" #Short\n  | {long_alt}#Long\n");
        let formatted = format_default(&input).unwrap();
        let lines: Vec<_> = formatted.lines().collect();

        let label_cols: Vec<_> = lines
            .iter()
            .filter(|l| l.contains('#'))
            .map(|l| l.find('#').unwrap())
            .collect();
        assert!(
            label_cols.windows(2).all(|w| w[0] == w[1]),
            "labels are not aligned to one column: {label_cols:?}"
        );

        let label_col = label_cols[0];
        for line in &lines {
            // The body ends where the padding before the label starts; an
            // unlabeled line's body is the whole trimmed line.
            let body_end = line.find('#').unwrap_or_else(|| line.trim_end().len());
            assert!(
                body_end <= label_col,
                "alternative body reaches into the label column: {line:?}"
            );
        }
    }

    #[test]
    fn test_line_width() {
        // A body is at most 40 - 24 = 16 characters, in S, which has labels,
        // in T, which has none, and in the lexical rule R. The labels of S are
        // 2 past its longest line.
        let input = r#"grammar T

S = "aa" "bb" "cc" "dd" "ee" #Long | "a" #Short

T = "aa" "bb" "cc" "dd"

@Regex
R = "aa" "bb" "cc" "dd"
"#;
        let expected = r#"grammar T

S
  = "aa" "bb"
      "cc" "dd"
      "ee"       #Long
  | "a"          #Short

T
  = "aa" "bb"
      "cc" "dd"

@Regex
R
  = "aa" "bb"
      "cc" "dd"
"#;
        assert_eq!(format_source(input, 40).unwrap(), expected);
    }

    #[test]
    fn test_associativity_column() {
        // The column is as wide as `right`, the longest associativity of E.
        // Every alternative of E starts after the column, and so does the
        // continuation line of a wrapped alternative, two columns further. S
        // does not have an associativity, so it does not have the column.
        let input = r#"grammar T

E = "a" #A | "(" E ")" > left E "*" E #Mul > E "is" T > right E "=" E #Assign > none E "<" E > left E "+" "+" "+" "+" "+" "+" "+" "+" "+" "+" E

S = "a" | "b"
"#;
        let expected = r#"grammar T

E
  =       "a"          #A
  |       "(" E ")"
  > left  E "*" E      #Mul
  >       E "is" T
  > right E "=" E      #Assign
  > none  E "<" E
  > left  E "+" "+"
            "+" "+"
            "+" "+"
            "+" "+"
            "+" "+" E

S
  = "a"
  | "b"
"#;
        assert_eq!(format_source(input, 46).unwrap(), expected);
    }

    #[test]
    fn test_line_longer_than_the_body_width() {
        // A body is at most 16 characters. The exclusion in the first
        // alternative is one symbol of 18, so its line does not move the label
        // column, which is 2 past `  | "a"`. The label of such a line is 2
        // past the line.
        let input =
            "grammar T\n\nS = Aaaaaa!Bbbbbb!Cccc | \"a\" #Short | Aaaaaa!Bbbbbb!Dddd #Long\n";
        let expected = r#"grammar T

S
  = Aaaaaa!Bbbbbb!Cccc
  | "a"  #Short
  | Aaaaaa!Bbbbbb!Dddd  #Long
"#;
        assert_eq!(format_source(input, 40).unwrap(), expected);
    }

    #[test]
    fn test_label_longer_than_its_room() {
        // The label starts at column 15, 2 past the alternative, and has 30
        // characters, so it ends past the line width of 40.
        let input = "grammar T\n\nS = \"aa\" \"bb\" #ALabelOfThirtyCharactersInAll\n";
        let expected = "grammar T\n\nS\n  = \"aa\" \"bb\"  #ALabelOfThirtyCharactersInAll\n";
        assert_eq!(format_source(input, 40).unwrap(), expected);
    }

    /// Assert every label in the formatted grammar starts at the same column.
    fn assert_labels_aligned(input: &str) {
        let formatted = format_default(input).unwrap();
        let cols: Vec<_> = formatted
            .lines()
            .filter(|l| l.contains('#'))
            .map(|l| l[..l.find('#').unwrap()].chars().count())
            .collect();
        assert!(cols.len() >= 2, "expected at least two labels: {cols:?}");
        assert!(
            cols.windows(2).all(|w| w[0] == w[1]),
            "labels are not aligned: {cols:?}"
        );
    }

    #[test]
    fn test_label_alignment_not_byte_based() {
        // A non-ASCII string literal spans more bytes than characters, so a
        // byte-based width count would misalign these labels.
        assert_labels_aligned("grammar T\n\nS\n  = \"café\" #A\n  | \"ab\" #B\n");
    }

    #[test]
    fn test_trailing_comment() {
        let input = "grammar T // a grammar\n\nRule\n  = \"a\"\n";
        let formatted = format_default(input).unwrap();
        assert!(formatted.starts_with("grammar T // a grammar\n"));
    }

    #[test]
    fn test_standalone_comments_between_rules_retain_attachment() {
        let cases = [
            (
                "grammar T\n\nA=\"a\" // trailing\n// explains A\n\nB=\"b\"\n",
                "grammar T\n\nA\n  = \"a\" // trailing\n  // explains A\n\nB\n  = \"b\"\n",
            ),
            (
                "grammar T\n\nA=\"a\"\n\n// explains B\nB=\"b\"\n",
                "grammar T\n\nA\n  = \"a\"\n\n// explains B\nB\n  = \"b\"\n",
            ),
            (
                "grammar T\n\nA=\"a\"\n\n// separate context\n\nB=\"b\"\n",
                "grammar T\n\nA\n  = \"a\"\n\n// separate context\n\nB\n  = \"b\"\n",
            ),
            (
                "grammar T\n\nA=\"a\"\n// explains A\n\n// explains B\nB=\"b\"\n",
                "grammar T\n\nA\n  = \"a\"\n  // explains A\n\n// explains B\nB\n  = \"b\"\n",
            ),
            (
                "grammar T\n\nA=\"a\"\n// explains A\n\n// separate context\n\n// explains B\nB=\"b\"\n",
                "grammar T\n\nA\n  = \"a\"\n  // explains A\n\n// separate context\n\n// explains B\nB\n  = \"b\"\n",
            ),
        ];

        for (input, expected) in cases {
            let formatted = format_default(input).unwrap();
            assert_eq!(formatted, expected);
            assert_eq!(format_default(&formatted).unwrap(), expected);
        }
    }

    #[test]
    fn test_trailing_comments_before_next_rule() {
        let cases = [
            (
                "grammar T\n\n@Regex\nX = \"x\" // t\n@Regex\nY = \"y\"\n",
                "grammar T\n\n@Regex\nX = \"x\" // t\n\n@Regex\nY = \"y\"\n",
            ),
            (
                "grammar T\n\nS = \"a\" #L // t\nT = \"b\"\n",
                "grammar T\n\nS\n  = \"a\"  #L // t\n\nT\n  = \"b\"\n",
            ),
            (
                "grammar T\n\nS = \"a\" // t\n\n// c\nT = \"b\"\n",
                "grammar T\n\nS\n  = \"a\" // t\n\n// c\nT\n  = \"b\"\n",
            ),
        ];

        for (input, expected) in cases {
            let formatted = format_default(input).unwrap();
            assert_eq!(formatted, expected);
            assert_eq!(format_default(&formatted).unwrap(), expected);
        }
    }

    #[test]
    fn test_blank_lines_between_comment_blocks() {
        let cases = [
            (
                "grammar T\n\nA=\"a\"\n\n// first block\n\n\n// second block\nB=\"b\"\n",
                "grammar T\n\nA\n  = \"a\"\n\n// first block\n\n// second block\nB\n  = \"b\"\n",
            ),
            (
                "grammar T\n\nA=\"a\"\n// first block\n\n\n// second block\n\nB=\"b\"\n",
                "grammar T\n\nA\n  = \"a\"\n  // first block\n\n// second block\n\nB\n  = \"b\"\n",
            ),
        ];

        for (input, expected) in cases {
            let formatted = format_default(input).unwrap();
            assert_eq!(formatted, expected);
            assert_eq!(format_default(&formatted).unwrap(), expected);
        }
    }

    #[test]
    fn test_comments_around_syntax_and_regex_rules() {
        let input = r#"grammar Test

Rule
// explanation of the first alternative
=   "a"

@Regex
First="first"

// explanation of the following lexical rule
@Regex
Second   = "second"
"#;
        let expected = r#"grammar Test

Rule
  // explanation of the first alternative
  = "a"

@Regex
First = "first"

// explanation of the following lexical rule
@Regex
Second = "second"
"#;

        let formatted = format_default(input).unwrap();
        assert_eq!(formatted, expected);
        for comment in [
            "// explanation of the first alternative",
            "// explanation of the following lexical rule",
        ] {
            assert_eq!(formatted.matches(comment).count(), 1);
        }
        assert_eq!(format_default(&formatted).unwrap(), expected);
    }

    #[test]
    fn test_unsupported_comment_positions_leave_source_unchanged() {
        for input in [
            "grammar Test\n\nS=(\"a\" // inside group\n| \"b\")\n",
            "grammar Test\n\nS = \"a\"\n| // after the alternative marker\n\"b\"\n",
            "grammar Test\n\nA=\"a\"\n// ambiguous attachment\nB=\"b\"\n",
        ] {
            assert_eq!(format_default(input).unwrap(), input);
            let crlf = input.replace('\n', "\r\n");
            assert_eq!(format_default(&crlf).unwrap(), crlf);
        }
    }

    #[test]
    fn test_comments_below_the_grammar_header() {
        let cases = [
            (
                r#"grammar T
// c
A = "x"
"#,
                r#"grammar T

// c
A
  = "x"
"#,
            ),
            (
                r#"grammar T
// c

A = "x"
"#,
                r#"grammar T

// c

A
  = "x"
"#,
            ),
            (
                r#"grammar T

// c
A = "x"
"#,
                r#"grammar T

// c
A
  = "x"
"#,
            ),
            (
                r#"grammar T

// c

A = "x"
"#,
                r#"grammar T

// c

A
  = "x"
"#,
            ),
            (
                r#"grammar T
// a

// b
A = "x"
"#,
                r#"grammar T

// a

// b
A
  = "x"
"#,
            ),
            (
                r#"grammar T
// c
"#,
                r#"grammar T

// c
"#,
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(format_default(input).unwrap(), expected, "{input}");
        }
    }

    #[test]
    fn test_comments_inside_regex_rule_layouts() {
        let input = r#"grammar Test

@Regex // describes the lexical rule
Token // separates the head from equals
= "token"
"#;
        let expected = r#"grammar Test

@Regex // describes the lexical rule
Token // separates the head from equals
  = "token"
"#;

        let formatted = format_default(input).unwrap();
        assert_eq!(formatted, expected);
        for comment in [
            "// describes the lexical rule",
            "// separates the head from equals",
        ] {
            assert_eq!(formatted.matches(comment).count(), 1);
        }
        assert_eq!(format_default(&formatted).unwrap(), expected);
    }

    #[test]
    fn test_comments_before_and_after_the_grammar() {
        let input = "// before grammar\ngrammar Test\n\nS = \"a\"\n// after final rule\n";
        let expected = "// before grammar\ngrammar Test\n\nS\n  = \"a\"\n  // after final rule\n";

        let formatted = format_default(input).unwrap();
        assert_eq!(formatted, expected);
        for comment in ["// before grammar", "// after final rule"] {
            assert_eq!(formatted.matches(comment).count(), 1);
        }
        assert_eq!(format_default(&formatted).unwrap(), expected);
    }

    #[test]
    fn test_comments_after_final_rule_use_rule_indentation() {
        let cases = [
            (
                "grammar Test\n\nS = \"a\"\n\n// separate context\n",
                "grammar Test\n\nS\n  = \"a\"\n\n// separate context\n",
            ),
            (
                "grammar Test\n\n@Regex\nX=\"x\"\n// explains X\n",
                "grammar Test\n\n@Regex\nX = \"x\"\n// explains X\n",
            ),
            (
                "grammar Test\n\n@Regex\nX=\"x\"|\"y\"\n// explains X\n",
                "grammar Test\n\n@Regex\nX\n  = \"x\"\n  | \"y\"\n  // explains X\n",
            ),
        ];

        for (input, expected) in cases {
            let formatted = format_default(input).unwrap();
            assert_eq!(formatted, expected);
            assert_eq!(format_default(&formatted).unwrap(), expected);
        }
    }

    #[test]
    fn test_comments_after_lexical_rules_follow_body_indentation() {
        let cases = [
            (
                "grammar Test\n\n@Regex\nX=\"x\"\n// explains X\n\n@Regex\nY=\"y\"\n",
                "grammar Test\n\n@Regex\nX = \"x\"\n// explains X\n\n@Regex\nY = \"y\"\n",
            ),
            (
                "grammar Test\n\n@Regex\nX=\"x\"|\"y\"\n// explains X\n\n@Regex\nY=\"y\"\n",
                "grammar Test\n\n@Regex\nX\n  = \"x\"\n  | \"y\"\n  // explains X\n\n@Regex\nY = \"y\"\n",
            ),
        ];

        for (input, expected) in cases {
            let formatted = format_default(input).unwrap();
            assert_eq!(formatted, expected);
            assert_eq!(format_default(&formatted).unwrap(), expected);
        }
    }

    #[test]
    fn test_comments_around_grammar_and_first_rule_preserve_blank_lines() {
        let cases = [
            (
                "// before grammar\n\ngrammar Test\n\nS = \"a\"\n",
                "// before grammar\n\ngrammar Test\n\nS\n  = \"a\"\n",
            ),
            (
                "grammar Test\n\n// separate context\n\nS = \"a\"\n",
                "grammar Test\n\n// separate context\n\nS\n  = \"a\"\n",
            ),
            (
                "grammar Test // trailing\n// explains grammar\n\nS = \"a\"\n",
                "grammar Test // trailing\n\n// explains grammar\n\nS\n  = \"a\"\n",
            ),
        ];

        for (input, expected) in cases {
            let formatted = format_default(input).unwrap();
            assert_eq!(formatted, expected);
            assert_eq!(format_default(&formatted).unwrap(), expected);
        }
    }

    #[test]
    fn test_parse_failure_returns_none() {
        assert!(format_default("not a valid {{{ grammar").is_none());
    }

    #[test]
    fn test_wrap_chunks_short() {
        let chunks: Vec<String> = vec!["A", "B", "C"].into_iter().map(String::from).collect();
        let lines = wrap_chunks("  = ", &chunks, "      ", 100);
        assert_eq!(lines, vec!["  = A B C"]);
    }

    #[test]
    fn test_wrap_chunks_long() {
        let chunks: Vec<String> = vec!["A", "B", "C", "D", "E", "F"]
            .into_iter()
            .map(String::from)
            .collect();
        let lines = wrap_chunks("  = ", &chunks, "      ", 12);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("  = "));
        assert!(lines[1].starts_with("      "));
    }

    #[test]
    fn test_wrap_chunks_preserves_atomic_symbol() {
        // A symbol like { A "," }+ should never be split
        let chunks: Vec<String> = vec!["AAAA", "{ B \",\" }+", "CCCC"]
            .into_iter()
            .map(String::from)
            .collect();
        let lines = wrap_chunks("  = ", &chunks, "      ", 20);
        // { B "," }+ must appear intact on one line
        let joined = lines.join("\n");
        assert!(
            joined.contains("{ B \",\" }+"),
            "separator list symbol was split: {lines:?}"
        );
    }

    #[test]
    fn test_regex_rule_long_single_alt() {
        let input = "grammar T\n\n\
            @Regex\n\
            VeryLongRuleNameHere =[a-zA-Z] [a-zA-Z] [a-zA-Z] [a-zA-Z] [a-zA-Z] [a-zA-Z] [a-zA-Z] [a-zA-Z] [a-zA-Z]+\n";
        let formatted = format_default(input).unwrap();
        // Should wrap: name on its own line, body wrapped
        assert!(formatted.contains("VeryLongRuleNameHere\n  = "));
        // Idempotent
        let second = format_default(&formatted).unwrap();
        assert_eq!(formatted, second);
    }

    #[test]
    fn test_idempotent() {
        let input = "grammar Iggy\n\n@Layout\nLayout = WS*\n\nRule\n  = SyntaxRule #SyntaxRule\n  | RegexRule  #RegexRule\n";
        let first = format_default(input).unwrap();
        let second = format_default(&first).unwrap();
        assert_eq!(first, second, "Formatting should be idempotent");
    }

    #[test]
    fn test_ignore_case_literal_keeps_its_prefix() {
        let input = "grammar G\n\nS = i\"select\"   A\n\n@Regex\nA = i\"as\"|  \"b\"\n";
        let formatted = format_default(input).unwrap();
        assert_eq!(
            formatted,
            "grammar G\n\nS\n  = i\"select\" A\n\n@Regex\nA\n  = i\"as\"\n  | \"b\"\n"
        );
    }

    #[test]
    fn test_exact_literal_keeps_its_prefix() {
        let input = r#"grammar G

S = s"0x"   A

@Regex
A = s"as"|  "b"
"#;
        let formatted = format_default(input).unwrap();
        assert_eq!(
            formatted,
            r#"grammar G

S
  = s"0x" A

@Regex
A
  = s"as"
  | "b"
"#
        );
    }

    #[test]
    fn test_ignore_case_annotation_is_on_its_own_line() {
        let input = r#"// A
@IgnoreCase   grammar G // B

S = "a"
"#;
        let formatted = format_default(input).unwrap();
        assert_eq!(
            formatted,
            r#"// A
@IgnoreCase
grammar G // B

S
  = "a"
"#
        );
    }
}

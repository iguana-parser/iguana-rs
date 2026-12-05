use by_address::ByAddress;
use iggy::parse_tree::{self, Layout, OptNode, ParseTree};
use iguana_runtime::{
    input::{Input, Span},
    parse_tree::ParseTreeNode,
};
use rustc_hash::FxHashMap;

use crate::comments::{leading_comments, trailing_comment};
use crate::grammar::{
    def::{Alternative, GrammarDef, LexicalRule, SyntaxRule},
    regex::Regex,
    symbols::{Identifier, Nonterminal, RestrictionOperand, Symbol, Terminal},
};
use crate::iggy::has_layout_annotation;

/// Walk the right spine of `node`, skipping `Layout` children, and return the
/// `right_extent` of the rightmost non-layout `Token` leaf. Parse tree nodes
/// fold trailing layout into their `.span()`, so this walk finds the actual
/// content end. Cost is O(tree depth) per call.
fn rightmost_token_end(node: ParseTree<'_>) -> Option<u32> {
    if let ParseTree::Token(t) = node {
        return Some(t.span().right_extent);
    }
    for child in node.children().iter().rev() {
        if matches!(child, ParseTree::Layout(_)) {
            continue;
        }
        if let Some(end) = rightmost_token_end(*child) {
            return Some(end);
        }
    }
    None
}

/// A source region contains a node's span and its associated leading and
/// trailing comments.
///
/// A leading comment sits on the lines directly above the node, and a trailing
/// comment on the same line as its last token. The leading and trailing comments
/// are stored as spans, not their text.
#[derive(Debug, Clone)]
pub struct SourceRegion {
    pub span: Span,
    pub leading_comments: Vec<Span>,
    pub trailing_comment: Option<Span>,
}

impl SourceRegion {
    /// A region with no comments attached to it.
    fn new(span: Span) -> Self {
        SourceRegion {
            span,
            leading_comments: Vec::new(),
            trailing_comment: None,
        }
    }
}

/// A source region per grammar node, one map per node kind.
///
/// The grammar IR does not have a span field of its own, so the positions are
/// recovered from the parse tree and stored here.
///
/// A node is keyed by its address, which is the only identity it has. Every
/// node of a parsed grammar has a region, so the accessors return it
/// directly; a missing entry is a bug in the span-building walk and panics.
#[derive(Default)]
pub struct GrammarSpans<'a> {
    /// The name in the `grammar` header.
    pub grammar_name: Span,
    pub syntax_rules: FxHashMap<ByAddress<&'a SyntaxRule>, SourceRegion>,
    pub lexical_rules: FxHashMap<ByAddress<&'a LexicalRule>, SourceRegion>,
    pub alternatives: FxHashMap<ByAddress<&'a Alternative>, SourceRegion>,
    /// A map from each labeled alternative to the span of its `#label`.
    pub alternative_labels: FxHashMap<ByAddress<&'a Alternative>, Span>,
    pub symbols: FxHashMap<ByAddress<&'a Symbol>, SourceRegion>,
    pub identifiers: FxHashMap<ByAddress<&'a Identifier>, SourceRegion>,
    /// A map from each restriction operand of a syntax rule to its region.
    pub restriction_operands: FxHashMap<ByAddress<&'a RestrictionOperand>, SourceRegion>,
    /// A map from each restriction operand of a lexical rule to its region.
    pub restriction_regexes: FxHashMap<ByAddress<&'a Regex>, SourceRegion>,
    pub nonterminals: FxHashMap<ByAddress<&'a Nonterminal>, SourceRegion>,
    pub terminals: FxHashMap<ByAddress<&'a Terminal>, SourceRegion>,
    /// A map from an `Exclude` symbol to one span per `!label` on it, in
    /// source order.
    pub label_spans: FxHashMap<ByAddress<&'a Symbol>, Vec<Span>>,
    /// Names and head spans of rules marked `@Layout`, in source order.
    /// `GrammarDef::layout` keeps only one rule, so validation needs this
    /// record of every declaration to report duplicates.
    pub layout_rules: Vec<(&'a str, Span)>,
    /// The spans of the empty string literals (`""` and `i""`) of the lexical
    /// rules, in source order.
    pub empty_strings: Vec<Span>,
}

impl<'a> GrammarSpans<'a> {
    pub fn syntax_rule(&self, rule: &'a SyntaxRule) -> &SourceRegion {
        self.syntax_rules
            .get(&ByAddress(rule))
            .unwrap_or_else(|| panic!("rule `{}` has no source region", rule.head.name))
    }

    pub fn lexical_rule(&self, rule: &'a LexicalRule) -> &SourceRegion {
        self.lexical_rules
            .get(&ByAddress(rule))
            .unwrap_or_else(|| panic!("rule `{}` has no source region", rule.head.name))
    }

    pub fn alternative(&self, alternative: &'a Alternative) -> &SourceRegion {
        self.alternatives
            .get(&ByAddress(alternative))
            .unwrap_or_else(|| panic!("alternative {alternative:?} has no source region"))
    }

    pub fn symbol(&self, symbol: &'a Symbol) -> &SourceRegion {
        self.symbols
            .get(&ByAddress(symbol))
            .unwrap_or_else(|| panic!("symbol {symbol:?} has no source region"))
    }

    pub fn identifier(&self, identifier: &'a Identifier) -> &SourceRegion {
        self.identifiers
            .get(&ByAddress(identifier))
            .unwrap_or_else(|| panic!("identifier `{}` has no source region", identifier.name))
    }

    pub fn restriction_operand(&self, operand: &'a RestrictionOperand) -> &SourceRegion {
        self.restriction_operands
            .get(&ByAddress(operand))
            .unwrap_or_else(|| panic!("restriction operand `{operand}` has no source region"))
    }

    pub fn restriction_regex(&self, operand: &'a Regex) -> &SourceRegion {
        self.restriction_regexes
            .get(&ByAddress(operand))
            .unwrap_or_else(|| panic!("restriction operand `{operand}` has no source region"))
    }

    pub fn nonterminal(&self, nonterminal: &'a Nonterminal) -> &SourceRegion {
        self.nonterminals
            .get(&ByAddress(nonterminal))
            .unwrap_or_else(|| panic!("nonterminal `{}` has no source region", nonterminal.name))
    }

    pub fn terminal(&self, terminal: &'a Terminal) -> &SourceRegion {
        self.terminals
            .get(&ByAddress(terminal))
            .unwrap_or_else(|| panic!("terminal `{}` has no source region", terminal.name))
    }

    /// The span of the `#label` of `alternative`, or `None` when the
    /// alternative does not have a label.
    pub fn alternative_label(&self, alternative: &'a Alternative) -> Option<Span> {
        self.alternative_labels
            .get(&ByAddress(alternative))
            .copied()
    }

    /// The spans of the `!label` conditions on an `Exclude` symbol, in source
    /// order. Empty for any other symbol.
    pub fn label_spans(&self, symbol: &'a Symbol) -> &[Span] {
        self.label_spans
            .get(&ByAddress(symbol))
            .map_or(&[], Vec::as_slice)
    }
}

/// Walks the parse tree top-down to populate GrammarSpans. The walk mirrors
/// the structure of GrammarDef: syntax_idx and lexical_idx track which
/// GrammarDef rule corresponds to the current parse tree rule. This relies
/// on both structures being in the same source order, which is guaranteed
/// by construction (build_grammar in iggy.rs builds GrammarDef from the
/// same parse tree, in the same order).
struct SpanBuilder<'a, 'b> {
    grammar_def: &'a GrammarDef,
    input: &'b Input,
    spans: GrammarSpans<'a>,
    /// The most recently visited non-empty Layout node. Used to attach
    /// leading comments (before a rule) and trailing comments (after recursing
    /// into a rule's children).
    last_layout: Option<&'b Layout<'b>>,
    /// Index into grammar_def.syntax_rules, advanced each time we visit a SyntaxRule.
    syntax_idx: usize,
    /// Index into grammar_def.lexical_rules, advanced each time we visit a RegexRule.
    lexical_idx: usize,
}

impl<'a, 'b> SpanBuilder<'a, 'b> {
    fn walk(&mut self, node: ParseTree<'b>) {
        match node {
            ParseTree::Layout(l) => {
                if !l.span().is_empty() {
                    self.last_layout = Some(l);
                }
            }
            ParseTree::Rule(rule) => match rule {
                parse_tree::Rule::SyntaxRule { syntax_rule, .. } => {
                    let gr_rule = &self.grammar_def.syntax_rules[self.syntax_idx];
                    let head_start = syntax_rule.head().span().left_extent;

                    let leading = self
                        .last_layout
                        .map(|l| leading_comments(l, self.input, head_start))
                        .unwrap_or_default()
                        .iter()
                        .map(|t| t.span())
                        .collect();

                    for child in node.children().iter() {
                        self.walk(*child);
                    }

                    let content_end = rightmost_token_end(syntax_rule.as_parse_tree())
                        .unwrap_or(syntax_rule.span().right_extent);
                    let trailing = self
                        .last_layout
                        .and_then(|l| trailing_comment(l, self.input, content_end))
                        .map(|t| t.span());
                    let rule_span = Span::new(syntax_rule.span().left_extent, content_end);

                    self.spans.syntax_rules.insert(
                        ByAddress(gr_rule),
                        SourceRegion {
                            span: rule_span,
                            leading_comments: leading,
                            trailing_comment: trailing,
                        },
                    );
                    let head_span = syntax_rule.head().span();
                    if has_layout_annotation(syntax_rule) {
                        self.spans
                            .layout_rules
                            .push((&gr_rule.head.name, head_span));
                    }
                    self.spans
                        .nonterminals
                        .insert(ByAddress(&gr_rule.head), SourceRegion::new(head_span));
                    self.syntax_idx += 1;
                }
                parse_tree::Rule::RegexRule { regex_rule, .. } => {
                    let gr_rule = &self.grammar_def.lexical_rules[self.lexical_idx];
                    let head_start = regex_rule.identifier().span().left_extent;

                    let leading = self
                        .last_layout
                        .map(|l| leading_comments(l, self.input, head_start))
                        .unwrap_or_default()
                        .iter()
                        .map(|t| t.span())
                        .collect();

                    for child in node.children().iter() {
                        self.walk(*child);
                    }

                    let content_end = rightmost_token_end(regex_rule.as_parse_tree())
                        .unwrap_or(regex_rule.span().right_extent);
                    let trailing = self
                        .last_layout
                        .and_then(|l| trailing_comment(l, self.input, content_end))
                        .map(|t| t.span());
                    let rule_span = Span::new(regex_rule.span().left_extent, content_end);

                    self.spans.lexical_rules.insert(
                        ByAddress(gr_rule),
                        SourceRegion {
                            span: rule_span,
                            leading_comments: leading,
                            trailing_comment: trailing,
                        },
                    );
                    let head_span = regex_rule.identifier().span();
                    if regex_rule.layout().value().is_some() {
                        self.spans
                            .layout_rules
                            .push((&gr_rule.head.name, head_span));
                    }
                    self.spans
                        .terminals
                        .insert(ByAddress(&gr_rule.head), SourceRegion::new(head_span));
                    self.lexical_idx += 1;
                }
                parse_tree::Rule::Amb(_) => {
                    unreachable!("ambiguous trees are rejected before this point")
                }
            },
            _ => {
                for child in node.children().iter() {
                    self.walk(*child);
                }
            }
        }
    }
}

pub fn build_spans<'a>(
    grammar_def: &'a GrammarDef,
    parse_tree: &parse_tree::Start<&parse_tree::Grammar<'_>, &parse_tree::Layout<'_>>,
    input: &Input,
) -> GrammarSpans<'a> {
    let grammar = &parse_tree.node;
    let mut builder = SpanBuilder {
        grammar_def,
        input,
        spans: GrammarSpans::default(),
        last_layout: None,
        syntax_idx: 0,
        lexical_idx: 0,
    };
    builder.spans.grammar_name = grammar.name().span();
    builder.walk(grammar.as_parse_tree());

    // Now collect the finer-grained spans (alternatives, symbols) by walking
    // the GrammarDef and parse tree in parallel.
    let mut syntax_idx = 0;
    let mut lexical_idx = 0;
    for rule in grammar.rules().rules() {
        match rule {
            parse_tree::Rule::SyntaxRule { syntax_rule, .. } => {
                let gr_rule = &grammar_def.syntax_rules[syntax_idx];
                collect_syntax_rule_spans(gr_rule, syntax_rule, input, &mut builder.spans);
                syntax_idx += 1;
            }
            parse_tree::Rule::RegexRule { regex_rule, .. } => {
                let gr_rule = &grammar_def.lexical_rules[lexical_idx];
                collect_regex_rule_spans(gr_rule, regex_rule, &mut builder.spans);
                lexical_idx += 1;
            }
            parse_tree::Rule::Amb(_) => {
                unreachable!("ambiguous trees are rejected before this point")
            }
        }
    }

    builder.spans
}

fn collect_syntax_rule_spans<'a>(
    gr_rule: &'a SyntaxRule,
    pt_rule: &parse_tree::SyntaxRule,
    input: &Input,
    spans: &mut GrammarSpans<'a>,
) {
    for (gr_level, pt_level) in gr_rule
        .priority_levels
        .iter()
        .zip(pt_rule.priority_levels().priority_levels())
    {
        for (gr_alt, pt_alt) in gr_level
            .alternatives
            .iter()
            .zip(pt_level.alternatives().alternatives())
        {
            let alt_end =
                rightmost_token_end(pt_alt.as_parse_tree()).unwrap_or(pt_alt.span().right_extent);
            let alt_span = Span::new(pt_alt.span().left_extent, alt_end);
            spans
                .alternatives
                .insert(ByAddress(gr_alt), SourceRegion::new(alt_span));
            let (pt_syms, label): (Vec<_>, _) = match pt_alt {
                parse_tree::Alternative::Symbols { symbols, label, .. } => {
                    (symbols.symbols().collect(), label)
                }
                parse_tree::Alternative::Empty { label, .. } => (Vec::new(), label),
                parse_tree::Alternative::Amb(_) => {
                    unreachable!("ambiguous trees are rejected before this point")
                }
            };
            if let Some(label) = label.value() {
                spans
                    .alternative_labels
                    .insert(ByAddress(gr_alt), label.span());
            }
            for (gr_sym, pt_sym) in gr_alt.symbols.iter().zip(pt_syms) {
                collect_symbol_spans(gr_sym, pt_sym, input, spans);
            }
        }
    }
}

fn collect_regex_rule_spans<'a>(
    gr_rule: &'a LexicalRule,
    pt_rule: &parse_tree::RegexRule,
    spans: &mut GrammarSpans<'a>,
) {
    // The rule's own restrictions come off one list in source order, while the
    // rule bins them by kind, so each is paired with the token it was built
    // from rather than with the identifier at the same position.
    let mut excepts = gr_rule.except.iter();
    let mut follow = gr_rule.follow_restriction.iter();
    for condition in pt_rule.regex_post_conditions().regex_post_conditions() {
        let (bucket, operand) = match condition {
            parse_tree::RegexPostCondition::Except { regex_operand, .. } => {
                (&mut excepts, regex_operand)
            }
            parse_tree::RegexPostCondition::FollowRestriction { regex_operand, .. } => {
                (&mut follow, regex_operand)
            }
            parse_tree::RegexPostCondition::Amb(_) => {
                unreachable!("ambiguous trees are rejected before this point")
            }
        };
        assign_regex_operand_span(bucket.next(), operand, spans);
    }
    let conditions = pt_rule.regex_pre_conditions().regex_pre_conditions();
    for (operand, condition) in gr_rule.precede_restriction.iter().zip(conditions) {
        assign_regex_operand_span(Some(operand), condition.regex_operand(), spans);
    }

    let Regex::Alt(alts) = &gr_rule.regex else {
        return;
    };
    for (gr_alt, pt_alt_regexes) in alts.iter().zip(pt_rule.body().regexes()) {
        let Regex::Seq(parts) = gr_alt else {
            continue;
        };
        for (gr_regex, pt_regex) in parts.iter().zip(pt_alt_regexes) {
            collect_regex_spans(gr_regex, pt_regex, spans);
        }
    }
}

/// Records the span of `pt_operand` for `operand`, the restriction operand of
/// a lexical rule it converted to. A rule name also gets the span as an
/// identifier.
fn assign_regex_operand_span<'a>(
    operand: Option<&'a Regex>,
    pt_operand: &parse_tree::RegexOperand,
    spans: &mut GrammarSpans<'a>,
) {
    let operand = operand.expect("each restriction operand converts to one operand");
    let region = SourceRegion::new(pt_operand.span());
    if let Regex::Identifier(identifier) = operand {
        spans
            .identifiers
            .insert(ByAddress(identifier), region.clone());
    }
    spans.restriction_regexes.insert(ByAddress(operand), region);
}

fn collect_regex_spans<'a>(
    gr_regex: &'a Regex,
    pt_regex: &parse_tree::Regex,
    spans: &mut GrammarSpans<'a>,
) {
    match (gr_regex, pt_regex) {
        (Regex::Seq(parts), parse_tree::Regex::Literal { literal, .. }) if parts.is_empty() => {
            spans.empty_strings.push(literal.span());
        }
        (Regex::Identifier(id), parse_tree::Regex::Identifier { identifier, .. }) => {
            let span = identifier.span();
            spans
                .identifiers
                .insert(ByAddress(id), SourceRegion::new(span));
        }
        (Regex::Plus(inner), parse_tree::Regex::Plus { regex, .. })
        | (Regex::Star(inner), parse_tree::Regex::Star { regex, .. })
        | (Regex::Opt(inner), parse_tree::Regex::Opt { regex, .. }) => {
            collect_regex_spans(inner, regex, spans);
        }
        // A Paren node pairs with what its sequences converted to: a Seq
        // when there is one sequence, an Alt with one element per sequence
        // when there are several.
        (Regex::Seq(parts), parse_tree::Regex::Paren { seqs, .. }) => {
            if let Some(seq) = seqs.regexes().next() {
                for (gr, pt) in parts.iter().zip(seq) {
                    collect_regex_spans(gr, pt, spans);
                }
            }
        }
        (Regex::Alt(choices), parse_tree::Regex::Paren { seqs, .. }) => {
            let pt_seqs: Vec<Vec<&parse_tree::Regex>> =
                seqs.regexes().map(|seq| seq.collect()).collect();
            for (gr, pt_seq) in choices.iter().zip(pt_seqs) {
                collect_regex_seq_spans(gr, &pt_seq, spans);
            }
        }
        _ => {}
    }
}

// Pairs one sequence of an Alt with the element it converted to. A
// one-regex sequence converted to the regex itself and pairs with it
// directly. A longer sequence converted to a Seq, and its regexes pair
// with the Seq's parts positionally.
fn collect_regex_seq_spans<'a>(
    gr_regex: &'a Regex,
    pt_seq: &[&parse_tree::Regex],
    spans: &mut GrammarSpans<'a>,
) {
    match (gr_regex, pt_seq) {
        (_, [pt_regex]) => collect_regex_spans(gr_regex, pt_regex, spans),
        (Regex::Seq(gr_parts), _) => {
            for (gr, pt) in gr_parts.iter().zip(pt_seq) {
                collect_regex_spans(gr, pt, spans);
            }
        }
        _ => {}
    }
}

// The symbol counterpart of collect_regex_seq_spans. The Group a
// multi-symbol sequence converted to has no parse-tree node of its own, so
// its span runs from the sequence's first symbol to its last.
fn collect_symbol_seq_spans<'a>(
    gr_sym: &'a Symbol,
    pt_seq: &[&parse_tree::Symbol],
    input: &Input,
    spans: &mut GrammarSpans<'a>,
) {
    match (gr_sym, pt_seq) {
        (_, [pt_sym]) => collect_symbol_spans(gr_sym, pt_sym, input, spans),
        (Symbol::Group(gr_parts), [pt_first, .., pt_last]) => {
            let span = Span::new(pt_first.span().left_extent, pt_last.span().right_extent);
            spans
                .symbols
                .insert(ByAddress(gr_sym), SourceRegion::new(span));
            for (gr, pt) in gr_parts.iter().zip(pt_seq) {
                collect_symbol_spans(gr, pt, input, spans);
            }
        }
        _ => {}
    }
}

/// Records the span of `pt_operand` for `operand`, the operand it converted
/// to. An identifier operand also gets the span as an identifier.
fn assign_restriction_span<'a>(
    operand: Option<&'a RestrictionOperand>,
    pt_operand: &parse_tree::Operand,
    spans: &mut GrammarSpans<'a>,
) {
    let operand = operand.expect("each restriction operand converts to one operand");
    let region = SourceRegion::new(pt_operand.span());
    if let RestrictionOperand::Identifier(identifier) = operand {
        spans
            .identifiers
            .insert(ByAddress(identifier), region.clone());
    }
    spans
        .restriction_operands
        .insert(ByAddress(operand), region);
}

fn collect_symbol_spans<'a>(
    gr_sym: &'a Symbol,
    pt_sym: &parse_tree::Symbol,
    input: &Input,
    spans: &mut GrammarSpans<'a>,
) {
    let sym_span = pt_sym.span();
    spans
        .symbols
        .insert(ByAddress(gr_sym), SourceRegion::new(sym_span));
    match gr_sym {
        Symbol::Identifier(id) => {
            spans
                .identifiers
                .insert(ByAddress(id), SourceRegion::new(sym_span));
        }
        Symbol::Call { name, .. } => {
            spans
                .identifiers
                .insert(ByAddress(name), SourceRegion::new(sym_span));
        }
        _ => {}
    }
    match (gr_sym, pt_sym) {
        (Symbol::Star(gr_inner, None), parse_tree::Symbol::Star { symbol, .. })
        | (Symbol::Plus(gr_inner, None), parse_tree::Symbol::Plus { symbol, .. })
        | (Symbol::Opt(gr_inner), parse_tree::Symbol::Opt { symbol, .. }) => {
            collect_symbol_spans(gr_inner, symbol, input, spans);
        }
        (Symbol::Star(gr_inner, Some(gr_sep)), parse_tree::Symbol::StarSep { symbol, sep, .. })
        | (Symbol::Plus(gr_inner, Some(gr_sep)), parse_tree::Symbol::PlusSep { symbol, sep, .. }) =>
        {
            collect_symbol_spans(gr_inner, symbol, input, spans);
            collect_symbol_spans(gr_sep, sep, input, spans);
        }
        // A Paren node pairs with what its sequences converted to: a Group
        // when there is one sequence, an Alt with one element per sequence
        // when there are several.
        (Symbol::Group(gr_syms), parse_tree::Symbol::Paren { seqs, .. }) => {
            if let Some(seq) = seqs.symbols().next() {
                for (gr, pt) in gr_syms.iter().zip(seq) {
                    collect_symbol_spans(gr, pt, input, spans);
                }
            }
        }
        (Symbol::Alt(gr_syms), parse_tree::Symbol::Paren { seqs, .. }) => {
            let pt_seqs: Vec<Vec<&parse_tree::Symbol>> =
                seqs.symbols().map(|seq| seq.collect()).collect();
            for (gr, pt_seq) in gr_syms.iter().zip(pt_seqs) {
                collect_symbol_seq_spans(gr, &pt_seq, input, spans);
            }
        }
        (
            Symbol::Labeled {
                symbol: gr_inner, ..
            },
            parse_tree::Symbol::Labeled { symbol, .. },
        ) => {
            collect_symbol_spans(gr_inner, symbol, input, spans);
        }
        // The conditions of one symbol reference become one `Restricted`
        // node, with the `!label` conditions as an `Exclude` node below it.
        // The conversion keeps every operand in source order, so the n-th
        // condition of a kind pairs with the n-th operand of that kind.
        (
            Symbol::Restricted { .. } | Symbol::Exclude { .. },
            parse_tree::Symbol::PreCondition { .. } | parse_tree::Symbol::PostCondition { .. },
        ) => {
            let restrictions = gr_sym.restrictions();
            let gr_inner = match gr_sym {
                Symbol::Restricted { symbol, .. } => symbol.as_ref(),
                _ => gr_sym,
            };

            let mut pt_node = pt_sym;
            if let parse_tree::Symbol::PreCondition {
                conditions, symbol, ..
            } = pt_node
            {
                let mut precede = restrictions.precede.iter();
                for condition in conditions.pre_conditions() {
                    assign_restriction_span(precede.next(), condition.operand(), spans);
                }
                pt_node = symbol;
            }

            let mut excepts = restrictions.excepts.iter();
            let mut required = restrictions.required.iter();
            let mut follow = restrictions.follow.iter();
            let mut layout_aware_follow = restrictions.layout_aware_follow.iter();
            let mut label_spans = Vec::new();
            if let parse_tree::Symbol::PostCondition {
                conditions, symbol, ..
            } = pt_node
            {
                for condition in conditions.post_conditions() {
                    let (bucket, operand) = match condition {
                        parse_tree::PostCondition::Except { operand, .. } => {
                            (&mut excepts, operand)
                        }
                        parse_tree::PostCondition::Require { operand, .. } => {
                            (&mut required, operand)
                        }
                        parse_tree::PostCondition::FollowRestriction { operand, .. } => {
                            (&mut follow, operand)
                        }
                        parse_tree::PostCondition::LayoutAwareFollowRestriction {
                            operand, ..
                        } => (&mut layout_aware_follow, operand),
                        parse_tree::PostCondition::Exclude { identifier, .. } => {
                            label_spans.push(identifier.span());
                            continue;
                        }
                        parse_tree::PostCondition::Amb(_) => {
                            unreachable!("ambiguous trees are rejected before this point")
                        }
                    };
                    assign_restriction_span(bucket.next(), operand, spans);
                }
                pt_node = symbol;
            }

            // An `Exclude` node below `Restricted` has no parse-tree node
            // of its own and gets the span of the whole spelling.
            let gr_core = if let Symbol::Exclude { symbol, .. } = gr_inner {
                spans
                    .symbols
                    .insert(ByAddress(gr_inner), SourceRegion::new(sym_span));
                spans.label_spans.insert(ByAddress(gr_inner), label_spans);
                symbol.as_ref()
            } else {
                gr_inner
            };
            collect_symbol_spans(gr_core, pt_node, input, spans);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::symbols::Nonterminal;
    use iguana_runtime::arena::Arena;

    /// The accessors treat a missing entry as a bug in the span-building
    /// walk rather than a normal state.
    #[test]
    #[should_panic(expected = "nonterminal `S` has no source region")]
    fn a_missing_entry_panics() {
        let spans = GrammarSpans::default();
        let head = Nonterminal::new("S");
        spans.nonterminal(&head);
    }

    /// The accessors panic on a missing entry, so calling each one for every
    /// node the compiler and the language server look up is the assertion.
    /// The grammar mixes the constructs whose pairing is non-trivial: nested
    /// groups, parenthesized alternations, separated repetitions, labels,
    /// repeated and mixed restrictions, exclusions, and lexical rules with
    /// restrictions and composed regexes.
    #[test]
    fn every_node_of_a_parsed_grammar_has_a_region() {
        let source = r#"grammar t

S
  = x:(A | A B) (A B) A* {A ","}+ A? #One
  | X !<< A \ Kw & X !>> Y !>> Y !>>> Y !One B
  | ()

A
  = "a" #One
  | "b"

B
  = A A

@Regex
X = [x]+

@Regex
Y = [y]+ (X | Y [0-9])?

@Regex
Kw = "if" !>> Y

@Regex
Id = X !<< [a-z]+ \ Kw

@Layout @Regex
WS = [\ ]*
"#;
        let input = Input::from(source);
        let parser_arena = Arena::new();
        let tree_arena = Arena::new();
        let success = iggy::IggyParser::new(&input, &parser_arena)
            .parse_grammar(&tree_arena)
            .expect("the grammar should parse");
        let grammar_def = crate::iggy::build_grammar(&success.tree, &input).resolve();
        let spans = build_spans(&grammar_def, &success.tree, &input);

        for rule in &grammar_def.syntax_rules {
            spans.syntax_rule(rule);
            spans.nonterminal(&rule.head);
            for alternative in rule.alternatives() {
                spans.alternative(alternative);
            }
        }
        for rule in &grammar_def.lexical_rules {
            spans.lexical_rule(rule);
            spans.terminal(&rule.head);
            for operand in rule
                .except
                .iter()
                .chain(rule.follow_restriction.iter())
                .chain(rule.precede_restriction.iter())
            {
                spans.restriction_regex(operand);
                if let Regex::Identifier(identifier) = operand {
                    spans.identifier(identifier);
                }
            }
        }
        grammar_def.for_each_symbol(&mut |symbol| {
            spans.symbol(symbol);
        });
        grammar_def.for_each_identifier(&mut |identifier| {
            spans.identifier(identifier);
        });
    }
}

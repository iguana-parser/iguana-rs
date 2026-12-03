use std::fmt::Display;
use std::str::FromStr;

use indexmap::IndexMap;
use itertools::Itertools;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    grammar::{
        regex::Regex,
        symbols::{
            Definition, DefinitionId, Expr, Identifier, Literal, Nonterminal, RestrictionOperand,
            Symbol, Terminal,
        },
        transformations::{
            ebnf_to_bnf, exact_keyword_match, exclude_desugaring, layout_insertion,
            precedence_desugaring, restriction_dedup, transform_regex, transform_syntax_rule,
            visit_syntax_rule,
        },
    },
    priority_level,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Associativity {
    Left,
    Right,
    NonAssoc,
}

/// Controls how layout (whitespace/comments) is inserted between symbols in a syntax rule.
///
/// By default, the grammar's layout definition is inserted between consecutive symbols in a rule.
/// For character-level rules (e.g., `Id = Char+ !>> Char`), layout must be suppressed to avoid
/// inserting whitespace between individual characters. These character-level definitions correspond
/// to lexical definitions in scannerless parsers like Rascal or SDF.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum LayoutStrategy {
    #[default]
    Default,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Alternative {
    pub symbols: Vec<Symbol>,
    pub label: Option<String>,
}

impl Alternative {
    pub fn len(&self) -> usize {
        self.symbols.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn empty() -> Self {
        Self {
            symbols: vec![],
            label: None,
        }
    }

    pub fn display_name(&self, grammar: &Grammar) -> String {
        let symbols: Vec<String> = self
            .symbols
            .iter()
            .map(|s| s.display_name(grammar))
            .collect();
        let mut result = symbols.join(" ");
        if let Some(label) = &self.label {
            result = format!("{} #{}", result, label);
        }
        result
    }
}

impl Display for Alternative {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let symbols = self.symbols.iter().join(" ");
        write!(f, "{}", symbols)?;
        if let Some(label) = &self.label {
            write!(f, " #{}", label)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct SyntaxRule {
    pub head: Nonterminal,
    pub priority_levels: Vec<PriorityLevel>,
    pub layout: LayoutStrategy,
}

impl SyntaxRule {
    pub fn new(head: Nonterminal, priority_levels: Vec<PriorityLevel>) -> Self {
        Self {
            head,
            priority_levels,
            layout: LayoutStrategy::Default,
        }
    }

    /// Every alternative across all priority levels, in order.
    pub fn alternatives(&self) -> impl Iterator<Item = &Alternative> {
        self.priority_levels
            .iter()
            .flat_map(|level| &level.alternatives)
    }

    /// Whether this rule has an alternative labeled `label`.
    pub fn has_label(&self, label: &str) -> bool {
        self.alternatives()
            .any(|alternative| alternative.label.as_deref() == Some(label))
    }
}

#[derive(Debug)]
pub struct PriorityLevel {
    pub alternatives: Vec<Alternative>,
    pub associativity: Option<Associativity>,
}

impl PriorityLevel {
    pub fn new(alternatives: Vec<Alternative>) -> Self {
        Self {
            alternatives,
            associativity: None,
        }
    }

    pub fn with_associativity(
        alternatives: Vec<Alternative>,
        associativity: Option<Associativity>,
    ) -> Self {
        Self {
            alternatives,
            associativity,
        }
    }
}

impl From<Alternative> for PriorityLevel {
    fn from(alt: Alternative) -> Self {
        Self {
            alternatives: vec![alt],
            associativity: None,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct LexicalRule {
    pub head: Terminal,
    pub regex: Regex,
    pub except: Vec<Regex>,
    pub follow_restriction: Vec<Regex>,
    pub precede_restriction: Option<Regex>,
}

impl LexicalRule {
    pub fn new(head: Terminal, regex: Regex) -> Self {
        Self {
            head,
            regex,
            except: vec![],
            follow_restriction: vec![],
            precede_restriction: None,
        }
    }
}

impl Display for LexicalRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} = ", self.head)?;
        if let Some(restriction) = &self.precede_restriction {
            write!(f, "{} !<< ", restriction)?;
        }
        write!(f, "{}", self.regex)?;
        for except in &self.except {
            write!(f, " \\ {}", except)?;
        }
        for restriction in &self.follow_restriction {
            write!(f, " !>> {}", restriction)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct GrammarDef {
    pub name: String,
    pub syntax_rules: Vec<SyntaxRule>,
    pub lexical_rules: Vec<LexicalRule>,
    // The layout nonterminal is used to define whitespace/comments that can
    // appear anywhere in the program.
    pub layout: Option<Symbol>,
    // The lexical rules marked with `@Identifier`.
    pub identifier_rules: Vec<Identifier>,
}

impl GrammarDef {
    /// A map from each rule name to its definition ID.
    pub fn symbol_table(&self) -> SymbolTable {
        create_symbol_table(&self.syntax_rules, &self.lexical_rules).1
    }

    /// The lexical rule that `id` refers to, or `None` if `id` refers to a
    /// syntax rule. `create_symbol_table` numbers the lexical rules first, in
    /// order, and the syntax rules after them.
    pub fn lexical_rule(&self, id: DefinitionId) -> Option<&LexicalRule> {
        self.lexical_rules.get(usize::from(id.0))
    }

    pub fn resolve(self) -> GrammarDef {
        let symbol_table = self.symbol_table();
        let (syntax_rules, lexical_rules) =
            resolve_identifiers(self.syntax_rules, self.lexical_rules, &symbol_table);
        GrammarDef {
            name: self.name,
            syntax_rules,
            lexical_rules,
            layout: self.layout,
            identifier_rules: self.identifier_rules,
        }
    }

    pub fn for_each_symbol<'a>(&'a self, f: &mut impl FnMut(&'a Symbol)) {
        for rule in &self.syntax_rules {
            visit_syntax_rule(rule, f);
        }
    }

    pub fn for_each_identifier<'a>(&'a self, f: &mut impl FnMut(&'a Identifier)) {
        self.for_each_symbol(&mut |symbol| match symbol {
            Symbol::Identifier(id) | Symbol::Call { name: id, .. } => f(id),
            Symbol::Restricted { restrictions, .. } => restrictions.ids().for_each(&mut *f),
            _ => {}
        });
        for rule in &self.lexical_rules {
            visit_regex_identifiers(&rule.regex, f);
        }
    }

    /// Resolves the definition and lowers it to a `Grammar`.
    ///
    /// Grammar validation is the caller's job, because reporting an error needs
    /// the source spans that only a parsed grammar carries. The errors returned
    /// here come from lowering itself.
    pub fn to_grammar(self, dump: &[Phase]) -> Result<Grammar, Vec<String>> {
        build_grammar(self.resolve(), dump)
    }
}

impl TryFrom<GrammarDef> for Grammar {
    type Error = Vec<String>;

    fn try_from(grammar_def: GrammarDef) -> Result<Self, Self::Error> {
        grammar_def.to_grammar(&[])
    }
}

pub(crate) fn visit_regex_identifiers<'a>(regex: &'a Regex, f: &mut impl FnMut(&'a Identifier)) {
    match regex {
        Regex::Identifier(id) => f(id),
        Regex::Seq(rs) | Regex::Alt(rs) => {
            for r in rs {
                visit_regex_identifiers(r, f);
            }
        }
        Regex::Star(r) | Regex::Plus(r) | Regex::Opt(r) => {
            visit_regex_identifiers(r, f);
        }
        Regex::Char(_) | Regex::CharRange(_) | Regex::CharClass(_) | Regex::Epsilon => {}
    }
}

impl Display for SyntaxRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The layout annotation (@Layout / @NoLayout) is a
        // grammar-level concern, so GrammarDef's Display emits it.
        writeln!(f, "{}", self.head)?;
        for (level_idx, level) in self.priority_levels.iter().enumerate() {
            for (alt_idx, alternative) in level.alternatives.iter().enumerate() {
                // `=` opens the first level, `>` each later level, `|` the rest.
                let prefix = match (level_idx, alt_idx) {
                    (0, 0) => "  = ",
                    (_, 0) => "  > ",
                    _ => "  | ",
                };
                write!(f, "{prefix}{}", alternative.symbols.iter().join(" "))?;
                if let Some(label) = &alternative.label {
                    write!(f, " #{}", label)?;
                }
                writeln!(f)?;
            }
        }
        Ok(())
    }
}

impl Display for GrammarDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "grammar {}\n", self.name)?;
        let layout_name = match &self.layout {
            Some(Symbol::Identifier(id)) => Some(id.name.as_str()),
            _ => None,
        };
        for rule in &self.syntax_rules {
            if layout_name == Some(rule.head.name.as_str()) {
                writeln!(f, "@Layout")?;
            } else {
                match &rule.layout {
                    LayoutStrategy::None => writeln!(f, "@NoLayout")?,
                    LayoutStrategy::Default => {}
                }
            }
            writeln!(f, "{}", rule)?;
        }
        for lexical_rule in &self.lexical_rules {
            let is_identifier_rule = self
                .identifier_rules
                .iter()
                .any(|id| id.name == lexical_rule.head.name);
            if layout_name == Some(lexical_rule.head.name.as_str()) {
                writeln!(f, "@Layout @Regex")?;
            } else if is_identifier_rule {
                writeln!(f, "@Identifier @Regex")?;
            } else {
                writeln!(f, "@Regex")?;
            }
            writeln!(f, "{} = {}", lexical_rule.head, lexical_rule.regex)?;
        }
        Ok(())
    }
}

#[derive(Default, Debug, PartialEq)]
pub struct SymbolTable {
    symbol_table: FxHashMap<String, DefinitionId>,
    next_id: u16,
}

impl SymbolTable {
    pub fn insert(&mut self, name: String) -> DefinitionId {
        let def_id = DefinitionId(self.next_id);
        self.next_id += 1;
        self.symbol_table.insert(name, def_id);
        def_id
    }
    pub fn get(&self, name: &str) -> Option<DefinitionId> {
        self.symbol_table.get(name).copied()
    }
}

/// Creates a map from names to definitions (terminal or nonterminal).
pub fn create_symbol_table(
    syntax_rules: &[SyntaxRule],
    lexical_rules: &[LexicalRule],
) -> (Vec<Definition>, SymbolTable) {
    let mut symbol_table = SymbolTable::default();
    let mut definitions = vec![];
    for lexical_rule in lexical_rules {
        let terminal = &lexical_rule.head;
        symbol_table.insert(terminal.name.clone());
        definitions.push(Definition::Terminal(terminal.clone()));
    }
    for syntax_rule in syntax_rules {
        symbol_table.insert(syntax_rule.head.name.clone());
        definitions.push(Definition::Nonterminal(syntax_rule.head.clone()));
    }
    (definitions, symbol_table)
}

/// Converts string literals (e.g., `"+"`) in syntax rules into terminal references
/// and generates corresponding lexical rules. Specifically:
/// 1. Converts each `Symbol::Literal` into a `Symbol::Identifier` referencing a terminal,
///    and each literal restriction operand, such as `"+"` in `"+" !>> "+"`, into a
///    reference to the terminal of the literal
/// 2. Creates a lexical rule that matches the literal string exactly
///
/// The name of the terminal is the same as the string literal.
fn add_lexical_rules_for_literals(
    syntax_rules: Vec<SyntaxRule>,
    lexical_rules: &mut Vec<LexicalRule>,
) -> Vec<SyntaxRule> {
    let mut transformed_syntax_rules = vec![];
    let mut added_terminals = FxHashSet::default();
    for rule in syntax_rules {
        let transformed = transform_syntax_rule(rule, |s| {
            add_lexical_rules(s, lexical_rules, &mut added_terminals)
        });
        transformed_syntax_rules.push(transformed);
    }
    transformed_syntax_rules
}

fn add_lexical_rules(
    symbol: Symbol,
    lexical_rules: &mut Vec<LexicalRule>,
    added_terminals: &mut FxHashSet<Terminal>,
) -> Symbol {
    match symbol {
        Symbol::Labeled { label, symbol } => {
            let transformed = add_lexical_rules(*symbol, lexical_rules, added_terminals);
            Symbol::Labeled {
                label,
                symbol: Box::new(transformed),
            }
        }
        Symbol::Literal(literal) => Symbol::Identifier(add_lexical_rule_for_literal(
            &literal,
            lexical_rules,
            added_terminals,
        )),
        Symbol::Group(symbols) => {
            let transformed_symbols = symbols
                .into_iter()
                .map(|s| add_lexical_rules(s, lexical_rules, added_terminals))
                .collect();
            Symbol::Group(transformed_symbols)
        }
        Symbol::Opt(symbol) => {
            let transformed_symbol = add_lexical_rules(*symbol, lexical_rules, added_terminals);
            Symbol::Opt(Box::new(transformed_symbol))
        }
        Symbol::Alt(symbols) => {
            let transformed_symbols = symbols
                .into_iter()
                .map(|s| add_lexical_rules(s, lexical_rules, added_terminals))
                .collect();
            Symbol::Alt(transformed_symbols)
        }
        Symbol::Star(symbol, sep) => {
            let transformed_symbol = add_lexical_rules(*symbol, lexical_rules, added_terminals);
            match sep {
                Some(sep) => {
                    let transformed_sep = add_lexical_rules(*sep, lexical_rules, added_terminals);
                    Symbol::Star(
                        Box::new(transformed_symbol),
                        Some(Box::new(transformed_sep)),
                    )
                }
                None => Symbol::Star(Box::new(transformed_symbol), None),
            }
        }
        Symbol::Plus(symbol, sep) => {
            let transformed_symbol = add_lexical_rules(*symbol, lexical_rules, added_terminals);
            match sep {
                Some(sep) => {
                    let transformed_sep = add_lexical_rules(*sep, lexical_rules, added_terminals);
                    Symbol::Plus(
                        Box::new(transformed_symbol),
                        Some(Box::new(transformed_sep)),
                    )
                }
                None => Symbol::Plus(Box::new(transformed_symbol), None),
            }
        }
        Symbol::Binding { pattern, symbol } => {
            let transformed = add_lexical_rules(*symbol, lexical_rules, added_terminals);
            Symbol::Binding {
                pattern,
                symbol: Box::new(transformed),
            }
        }
        Symbol::Restricted {
            symbol,
            restrictions,
        } => {
            let transformed = add_lexical_rules(*symbol, lexical_rules, added_terminals);
            Symbol::Restricted {
                symbol: Box::new(transformed),
                restrictions: restrictions.map_operands(|operand| match operand {
                    RestrictionOperand::Literal(literal) => RestrictionOperand::Identifier(
                        add_lexical_rule_for_literal(&literal, lexical_rules, added_terminals),
                    ),
                    identifier @ RestrictionOperand::Identifier(_) => identifier,
                }),
            }
        }
        _ => symbol,
    }
}

/// Adds the lexical rule of the terminal of `literal`, unless an earlier
/// literal added it, and returns a reference to the terminal.
fn add_lexical_rule_for_literal(
    literal: &Literal,
    lexical_rules: &mut Vec<LexicalRule>,
    added_terminals: &mut FxHashSet<Terminal>,
) -> Identifier {
    let terminal = literal.terminal();
    let name = terminal.name.clone();
    if added_terminals.insert(terminal.clone()) {
        lexical_rules.push(LexicalRule::new(terminal, literal.regex()));
    }
    Identifier {
        name,
        definition: None,
    }
}

/// In each lexical rule, replaces a restriction operand that is not a rule
/// name with a reference to a lexical rule that matches the operand. For
/// example, `[a-z]` in `Keyword = "if" !>> [a-z]` becomes a reference to the
/// rule `[a-z]`, which the pass adds on first use.
///
/// The terminal of the added rule is:
/// - for a character or a string, the terminal of its string literal, such as
///   `"Digit"` for `"Digit"` and `"x"` for `'x'`. The rendering of the
///   operand, `Digit`, can be the name of a rule in the grammar. A syntax
///   literal with the same text has the same terminal, so the operand refers
///   to its rule.
/// - for any other operand, a terminal whose name is the rendering of the
///   operand, such as `[a-z]`. The class rules of `exact_keyword_match` have
///   the same names.
fn add_lexical_rules_for_operands(mut lexical_rules: Vec<LexicalRule>) -> Vec<LexicalRule> {
    let mut names: FxHashSet<String> = lexical_rules
        .iter()
        .map(|rule| rule.head.name.clone())
        .collect();
    let mut added = vec![];
    for rule in &mut lexical_rules {
        let operands = rule
            .except
            .iter_mut()
            .chain(&mut rule.follow_restriction)
            .chain(&mut rule.precede_restriction);
        for operand in operands {
            if matches!(operand, Regex::Identifier(_)) {
                continue;
            }
            let terminal = match exact_text(operand) {
                Some(text) => Literal::exact(text).terminal(),
                None => Terminal::new(operand.to_string()),
            };
            let reference = Regex::Identifier(Identifier {
                name: terminal.name.clone(),
                definition: None,
            });
            let regex = std::mem::replace(operand, reference);
            if names.insert(terminal.name.clone()) {
                added.push(LexicalRule::new(terminal, regex));
            }
        }
    }
    lexical_rules.extend(added);
    lexical_rules
}

/// The text that `regex` matches if it is a character or a sequence of
/// characters, such as the regex of `"else"`.
fn exact_text(regex: &Regex) -> Option<String> {
    match regex {
        Regex::Char(c) => Some(c.to_string()),
        Regex::Seq(parts) => parts
            .iter()
            .map(|part| match part {
                Regex::Char(c) => Some(*c),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

fn resolve_identifiers(
    syntax_rules: Vec<SyntaxRule>,
    lexical_rules: Vec<LexicalRule>,
    symbol_table: &SymbolTable,
) -> (Vec<SyntaxRule>, Vec<LexicalRule>) {
    let syntax_rules = syntax_rules
        .into_iter()
        .map(|rule| {
            let mut rule = transform_syntax_rule(rule, |s| resolve_identifier(s, symbol_table));
            rule.head.origin = rule
                .head
                .origin
                .map(|s| resolve_identifier(s, symbol_table));
            rule
        })
        .collect();
    let lexical_rules = lexical_rules
        .into_iter()
        .map(|mut rule| {
            rule.regex = transform_regex(rule.regex, &mut |regex| match regex {
                Regex::Identifier(id) => Regex::Identifier(Identifier {
                    definition: symbol_table.get(&id.name),
                    name: id.name,
                }),
                other => other,
            });
            let operands = rule
                .except
                .iter_mut()
                .chain(&mut rule.follow_restriction)
                .chain(&mut rule.precede_restriction);
            for operand in operands {
                if let Regex::Identifier(identifier) = operand {
                    identifier.definition = symbol_table.get(&identifier.name);
                }
            }
            rule
        })
        .collect();
    (syntax_rules, lexical_rules)
}

fn resolve_identifier(symbol: Symbol, symbol_table: &SymbolTable) -> Symbol {
    match symbol {
        Symbol::Labeled { label, symbol } => {
            let transformed = resolve_identifier(*symbol, symbol_table);
            Symbol::Labeled {
                label,
                symbol: Box::new(transformed),
            }
        }
        Symbol::Call { name, arguments } => Symbol::Call {
            name: Identifier {
                definition: symbol_table.get(&name.name),
                name: name.name,
            },
            arguments,
        },
        Symbol::Identifier(identifier) => Symbol::Identifier(Identifier {
            definition: symbol_table.get(&identifier.name),
            name: identifier.name,
        }),
        Symbol::Group(symbols) => {
            let resolved_symbols = symbols
                .into_iter()
                .map(|s| resolve_identifier(s, symbol_table))
                .collect();
            Symbol::Group(resolved_symbols)
        }
        Symbol::Opt(symbol) => {
            let resolved_symbol = resolve_identifier(*symbol, symbol_table);
            Symbol::Opt(Box::new(resolved_symbol))
        }
        Symbol::Alt(symbols) => {
            let resolved_symbols = symbols
                .into_iter()
                .map(|s| resolve_identifier(s, symbol_table))
                .collect();
            Symbol::Alt(resolved_symbols)
        }
        Symbol::Star(symbol, sep) => {
            let resolved_symbol = resolve_identifier(*symbol, symbol_table);
            match sep {
                Some(sep) => {
                    let transformed_sep = resolve_identifier(*sep, symbol_table);
                    Symbol::Star(Box::new(resolved_symbol), Some(Box::new(transformed_sep)))
                }
                None => Symbol::Star(Box::new(resolved_symbol), None),
            }
        }
        Symbol::Plus(symbol, sep) => {
            let resolved_symbol = resolve_identifier(*symbol, symbol_table);
            match sep {
                Some(sep) => {
                    let transformed_sep = resolve_identifier(*sep, symbol_table);
                    Symbol::Plus(Box::new(resolved_symbol), Some(Box::new(transformed_sep)))
                }
                None => Symbol::Plus(Box::new(resolved_symbol), None),
            }
        }
        Symbol::Binding { pattern, symbol } => Symbol::Binding {
            pattern,
            symbol: Box::new(resolve_identifier(*symbol, symbol_table)),
        },
        Symbol::Restricted {
            symbol,
            restrictions,
        } => Symbol::Restricted {
            symbol: Box::new(resolve_identifier(*symbol, symbol_table)),
            restrictions: restrictions.map_operands(|operand| match operand {
                RestrictionOperand::Identifier(id) => RestrictionOperand::Identifier(Identifier {
                    definition: symbol_table.get(&id.name),
                    name: id.name,
                }),
                literal @ RestrictionOperand::Literal(_) => literal,
            }),
        },
        Symbol::Exclude { symbol, labels } => Symbol::Exclude {
            symbol: Box::new(resolve_identifier(*symbol, symbol_table)),
            labels,
        },
        Symbol::Literal(_) | Symbol::Condition(_) | Symbol::Return(_) => symbol,
    }
}

/// Simplifies a regex by removing redundant structure. A regex only determines
/// whether a string matches and does not capture structure, so grouping has no
/// meaning in a regex. A sequence or an alternation with one part becomes that
/// part. For example, `(A)` becomes `A`.
fn simplify_regex(regex: Regex) -> Regex {
    match regex {
        Regex::Seq(parts) => {
            let mut parts: Vec<Regex> = parts.into_iter().map(simplify_regex).collect();
            if parts.len() == 1 {
                parts.pop().unwrap()
            } else {
                Regex::Seq(parts)
            }
        }
        Regex::Alt(choices) => {
            let mut choices: Vec<Regex> = choices.into_iter().map(simplify_regex).collect();
            if choices.len() == 1 {
                choices.pop().unwrap()
            } else {
                Regex::Alt(choices)
            }
        }
        Regex::Star(inner) => Regex::Star(Box::new(simplify_regex(*inner))),
        Regex::Plus(inner) => Regex::Plus(Box::new(simplify_regex(*inner))),
        Regex::Opt(inner) => Regex::Opt(Box::new(simplify_regex(*inner))),
        regex => regex,
    }
}

/// Returns the reference that `regex` consists of, if the regex is a single
/// reference to a rule, as in `A = B` or `A = (B)`.
pub(crate) fn single_reference(regex: &Regex) -> Option<&Identifier> {
    match regex {
        Regex::Identifier(identifier) => Some(identifier),
        Regex::Seq(parts) | Regex::Alt(parts) => match parts.as_slice() {
            [part] => single_reference(part),
            _ => None,
        },
        _ => None,
    }
}

/// Flattens each sequence inside a sequence into its parent. For example,
/// `Seq(Seq(R1, R2), R3)` becomes `Seq(R1, R2, R3)`.
fn flatten_sequences(regex: Regex) -> Regex {
    match regex {
        Regex::Seq(parts) => {
            let mut flattened = Vec::with_capacity(parts.len());
            for part in parts {
                append_flattened(part, &mut flattened);
            }
            Regex::Seq(flattened)
        }
        Regex::Alt(choices) => Regex::Alt(choices.into_iter().map(flatten_sequences).collect()),
        Regex::Star(inner) => Regex::Star(Box::new(flatten_sequences(*inner))),
        Regex::Plus(inner) => Regex::Plus(Box::new(flatten_sequences(*inner))),
        Regex::Opt(inner) => Regex::Opt(Box::new(flatten_sequences(*inner))),
        regex => regex,
    }
}

fn append_flattened(regex: Regex, flattened: &mut Vec<Regex>) {
    match regex {
        Regex::Seq(parts) => {
            for part in parts {
                append_flattened(part, flattened);
            }
        }
        regex => flattened.push(flatten_sequences(regex)),
    }
}

/// A lexical rule's restrictions: excepts (`\`), follow restrictions (`!>>`),
/// and a precede restriction (`!<<`).
#[derive(Default, Clone)]
struct LexicalRestrictions {
    except: Vec<Regex>,
    follow_restriction: Vec<Regex>,
    precede_restriction: Option<Regex>,
}

impl LexicalRestrictions {
    fn of(rule: &LexicalRule) -> Self {
        Self {
            except: rule.except.clone(),
            follow_restriction: rule.follow_restriction.clone(),
            precede_restriction: rule.precede_restriction.clone(),
        }
    }

    fn is_empty(&self) -> bool {
        self.except.is_empty()
            && self.follow_restriction.is_empty()
            && self.precede_restriction.is_none()
    }

    /// Adds the restrictions of `other`. An except or a follow restriction
    /// that is already present is not added again. Two different precede
    /// restrictions are an error, because a rule can have only one.
    fn merge(&mut self, other: LexicalRestrictions, head: &Terminal, errors: &mut Vec<String>) {
        for restriction in other.except {
            if !self.except.contains(&restriction) {
                self.except.push(restriction);
            }
        }
        for restriction in other.follow_restriction {
            if !self.follow_restriction.contains(&restriction) {
                self.follow_restriction.push(restriction);
            }
        }
        if let Some(precede) = other.precede_restriction {
            match &self.precede_restriction {
                Some(existing) if *existing != precede => {
                    errors.push(format!(
                        "`{head}` stacks precede restrictions `!<< {existing}` and `!<< {precede}`; \
                         a rule can have only one"
                    ));
                }
                Some(_) => {}
                None => self.precede_restriction = Some(precede),
            }
        }
    }
}

impl Display for LexicalRestrictions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut parts = Vec::new();
        parts.extend(self.except.iter().map(|e| format!("\\ {e}")));
        parts.extend(self.follow_restriction.iter().map(|r| format!("!>> {r}")));
        parts.extend(self.precede_restriction.iter().map(|r| format!("!<< {r}")));
        write!(f, "{}", parts.join(" "))
    }
}

/// Lexical-rule names in dependency order: a single-symbol rule's referenced
/// rule comes before it, so restrictions resolve in one forward pass. The
/// reference edges form a DAG; a reference to a non-lexical name has no edge,
/// and a cycle is left for `inline_regex` to report.
fn dependency_order(lexical_rules: &[LexicalRule]) -> Vec<String> {
    let names: FxHashSet<&str> = lexical_rules.iter().map(|r| r.head.name.as_str()).collect();
    let reference: FxHashMap<&str, &str> = lexical_rules
        .iter()
        .filter_map(|rule| match &rule.regex {
            Regex::Identifier(id) if names.contains(id.name.as_str()) => {
                Some((rule.head.name.as_str(), id.name.as_str()))
            }
            _ => None,
        })
        .collect();
    let mut order = Vec::new();
    let mut placed = FxHashSet::default();
    for rule in lexical_rules {
        place(&rule.head.name, &reference, &mut placed, &mut order);
    }
    order
}

/// Post-order placement: a rule's reference is pushed before the rule itself.
/// `placed` both dedups shared references and stops a cyclic chain.
fn place(
    name: &str,
    reference: &FxHashMap<&str, &str>,
    placed: &mut FxHashSet<String>,
    order: &mut Vec<String>,
) {
    if !placed.insert(name.to_string()) {
        return;
    }
    if let Some(&referenced) = reference.get(name) {
        place(referenced, reference, placed, order);
    }
    order.push(name.to_string());
}

/// Inlines `Regex::Identifier` references in lexical rules by substituting them
/// with the referenced rule's regex body. For example, given:
///   Digit = [0-9]
///   Digits = Digit+
/// After inlining, `Digits` becomes `[0-9]+`.
///
/// A referenced rule may itself carry restrictions (`Identifier = … \ Keyword`)
/// that inlining would drop. So before inlining, each rule whose whole body is a
/// single reference inherits its referenced rule's restrictions. A reference
/// inside a larger regex matches only a sub-span, so its restrictions can't be
/// hoisted: that is a grammar error rather than a silent drop.
fn inline_regex_refs(lexical_rules: Vec<LexicalRule>) -> Result<Vec<LexicalRule>, Vec<String>> {
    // Simplify bodies so a whole-body reference is a bare `Regex::Identifier`.
    let lexical_rules: Vec<LexicalRule> = lexical_rules
        .into_iter()
        .map(|rule| LexicalRule {
            regex: simplify_regex(rule.regex),
            ..rule
        })
        .collect();
    let rules: FxHashMap<String, &LexicalRule> = lexical_rules
        .iter()
        .map(|rule| (rule.head.name.clone(), rule))
        .collect();

    // Resolve each rule's restrictions in dependency order, so a single-symbol
    // rule's reference is already final when we reach it: the rule's
    // restrictions are its own plus its reference's.
    let mut errors = Vec::new();
    let mut resolved: FxHashMap<String, LexicalRestrictions> = FxHashMap::default();
    for name in dependency_order(&lexical_rules) {
        let rule = rules[name.as_str()];
        let mut restrictions = LexicalRestrictions::of(rule);
        if let Regex::Identifier(id) = &rule.regex {
            if let Some(referenced) = resolved.get(&id.name) {
                restrictions.merge(referenced.clone(), &rule.head, &mut errors);
            }
        }
        resolved.insert(name, restrictions);
    }

    // A reference inside a compound regex matches a sub-span, so the referenced
    // rule's restrictions can't carry over. Reject it instead of dropping them.
    if errors.is_empty() {
        for rule in &lexical_rules {
            if matches!(rule.regex, Regex::Identifier(_)) {
                continue;
            }
            let mut referenced: Vec<String> = Vec::new();
            visit_regex_identifiers(&rule.regex, &mut |id| {
                if !referenced.contains(&id.name) {
                    referenced.push(id.name.clone());
                }
            });
            for name in referenced {
                // A non-lexical reference has no entry; `inline_regex` reports it.
                let Some(restrictions) = resolved.get(&name) else {
                    continue;
                };
                if !restrictions.is_empty() {
                    errors.push(format!(
                        "`{}` references `{name}` inside a larger regex, but `{name}` carries \
                         restrictions ({restrictions}) that apply to its whole match; reference it \
                         as the only symbol of a rule, or inline its definition",
                        rule.head
                    ));
                }
            }
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    // Inline pass: flatten every reference's regex body, attaching each rule's
    // resolved restrictions.
    let regex_map: FxHashMap<String, Regex> = lexical_rules
        .iter()
        .map(|rule| (rule.head.name.clone(), rule.regex.clone()))
        .collect();
    let mut inlined_regexes: FxHashMap<String, Option<Regex>> = FxHashMap::default();
    let lexical_rules: Vec<LexicalRule> = lexical_rules
        .into_iter()
        .map(|rule| {
            let restrictions = resolved.remove(&rule.head.name).unwrap();
            LexicalRule {
                head: rule.head,
                regex: inline_regex(rule.regex, &regex_map, &mut inlined_regexes),
                except: restrictions.except,
                follow_restriction: restrictions.follow_restriction,
                precede_restriction: restrictions.precede_restriction,
            }
        })
        .collect();

    // Nested sequences do not change what a regex matches, and can be
    // flattened. For example, `Seq(Seq(R1, R2), R3)` is equivalent to
    // `Seq(R1, R2, R3)`.
    let lexical_rules: Vec<LexicalRule> = lexical_rules
        .into_iter()
        .map(|rule| LexicalRule {
            regex: flatten_sequences(rule.regex),
            ..rule
        })
        .collect();
    Ok(lexical_rules)
}

/// Substitutes each `Regex::Identifier` with the referenced rule's regex body,
/// using `inlined_regexes` (`Option<Regex>` values) to track resolution state:
/// `None` means resolution is in progress on the current stack, `Some(regex)`
/// is the cached result. A name found mapped to `None` is a cyclic reference
/// (`A = B`, `B = A`). Grammar validation reports a cyclic lexical rule as an
/// error (`check_lexical_rule_cycles`), so a validated grammar does not have
/// a cyclic reference.
// TODO: return a proper Result instead of panicking on an undefined reference.
fn inline_regex(
    regex: Regex,
    regex_map: &FxHashMap<String, Regex>,
    inlined_regexes: &mut FxHashMap<String, Option<Regex>>,
) -> Regex {
    match regex {
        Regex::Identifier(id) => match inlined_regexes.get(&id.name) {
            Some(Some(resolved)) => resolved.clone(),
            Some(None) => unreachable!(
                "lexical rule `{}` depends on itself, which is a validation error",
                id.name
            ),
            None => {
                let raw = regex_map
                    .get(&id.name)
                    .unwrap_or_else(|| panic!("Undefined @regex rule: '{}'", id.name));
                inlined_regexes.insert(id.name.clone(), None);
                let resolved = inline_regex(raw.clone(), regex_map, inlined_regexes);
                inlined_regexes.insert(id.name.clone(), Some(resolved.clone()));
                resolved
            }
        },
        Regex::Seq(rs) => Regex::Seq(
            rs.into_iter()
                .map(|r| inline_regex(r, regex_map, inlined_regexes))
                .collect(),
        ),
        Regex::Alt(rs) => Regex::Alt(
            rs.into_iter()
                .map(|r| inline_regex(r, regex_map, inlined_regexes))
                .collect(),
        ),
        Regex::Star(r) => Regex::Star(Box::new(inline_regex(*r, regex_map, inlined_regexes))),
        Regex::Plus(r) => Regex::Plus(Box::new(inline_regex(*r, regex_map, inlined_regexes))),
        Regex::Opt(r) => Regex::Opt(Box::new(inline_regex(*r, regex_map, inlined_regexes))),
        Regex::Char(_) | Regex::CharRange(_) | Regex::CharClass(_) | Regex::Epsilon => regex,
    }
}

/// A stage of the grammar transformation pipeline whose output can be dumped via
/// `iguana generate --print-phase`. Listed in the order the pipeline runs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Resolve,
    Keywords,
    Ebnf,
    Exclude,
    Precedence,
    ExcludeCheck,
    Layout,
}

impl Phase {
    pub const ALL: [Phase; 7] = [
        Phase::Resolve,
        Phase::Keywords,
        Phase::Ebnf,
        Phase::Exclude,
        Phase::Precedence,
        Phase::ExcludeCheck,
        Phase::Layout,
    ];

    /// The token accepted on the command line.
    pub fn token(self) -> &'static str {
        match self {
            Phase::Resolve => "resolve",
            Phase::Keywords => "keywords",
            Phase::Ebnf => "ebnf",
            Phase::Exclude => "exclude",
            Phase::Precedence => "precedence",
            Phase::ExcludeCheck => "exclude-check",
            Phase::Layout => "layout",
        }
    }

    /// What the phase shows, used in the dump header and the phase listing.
    pub fn description(self) -> &'static str {
        match self {
            Phase::Resolve => "identifier resolution",
            Phase::Keywords => "exact keyword matching",
            Phase::Ebnf => "EBNF-to-BNF expansion",
            Phase::Exclude => "exclusion labels",
            Phase::Precedence => "precedence desugaring",
            Phase::ExcludeCheck => "exclusion checks",
            Phase::Layout => "layout insertion and start wrapping",
        }
    }
}

impl FromStr for Phase {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Phase::ALL
            .into_iter()
            .find(|phase| phase.token() == s)
            .ok_or_else(|| format!("unknown phase `{s}`"))
    }
}

/// Prints the grammar after a pipeline phase to stderr, when `dump` requests it.
/// Both the syntax rules (which the transformations rewrite) and the lexical
/// rules (which they leave alone) are shown, so each phase is the complete
/// grammar at that point. Generation continues afterward; this is a diagnostic
/// side effect.
fn dump_phase(phase: Phase, rules: &[SyntaxRule], lexical: &[LexicalRule], dump: &[Phase]) {
    if !dump.contains(&phase) {
        return;
    }
    eprintln!("===== after {} =====", phase.description());
    for rule in rules {
        eprintln!("{rule}");
    }
    for rule in lexical {
        eprintln!("{rule}");
    }
}

/// Runs the full transformation pipeline on a resolved GrammarDef: adds
/// literal terminals, inlines regex references, desugars EBNF/exclude/
/// precedence, inserts layout, and assembles the final Grammar.
fn build_grammar(grammar_def: GrammarDef, dump: &[Phase]) -> Result<Grammar, Vec<String>> {
    let mut lexical_rules = grammar_def.lexical_rules;
    let syntax_rules = grammar_def.syntax_rules;
    // Built before transformations run: precedence and exclude desugaring would
    // otherwise reposition rules and lose source order.
    let source_order: FxHashMap<String, u16> = syntax_rules
        .iter()
        .enumerate()
        .map(|(i, r)| (r.head.name.clone(), i as u16))
        .collect();
    let syntax_rules = add_lexical_rules_for_literals(syntax_rules, &mut lexical_rules);
    let lexical_rules = add_lexical_rules_for_operands(lexical_rules);
    let syntax_rules = restriction_dedup::transform(syntax_rules);
    let (_, symbol_table) = create_symbol_table(&syntax_rules, &lexical_rules);
    let (syntax_rules, lexical_rules) =
        resolve_identifiers(syntax_rules, lexical_rules, &symbol_table);
    let lexical_rules = inline_regex_refs(lexical_rules)?;
    dump_phase(Phase::Resolve, &syntax_rules, &lexical_rules, dump);
    let (syntax_rules, lexical_rules) =
        exact_keyword_match::transform(syntax_rules, lexical_rules, &grammar_def.identifier_rules);
    dump_phase(Phase::Keywords, &syntax_rules, &lexical_rules, dump);
    let syntax_rules = ebnf_to_bnf::transform(syntax_rules);
    dump_phase(Phase::Ebnf, &syntax_rules, &lexical_rules, dump);
    let (_, symbol_table) = create_symbol_table(&syntax_rules, &lexical_rules);
    let (syntax_rules, lexical_rules) =
        resolve_identifiers(syntax_rules, lexical_rules, &symbol_table);
    let (syntax_rules, exclusion_targets) = exclude_desugaring::transform(syntax_rules);
    dump_phase(Phase::Exclude, &syntax_rules, &lexical_rules, dump);
    let (_, symbol_table) = create_symbol_table(&syntax_rules, &lexical_rules);
    let (syntax_rules, lexical_rules) =
        resolve_identifiers(syntax_rules, lexical_rules, &symbol_table);
    let syntax_rules = precedence_desugaring::transform(syntax_rules, &exclusion_targets)?;
    dump_phase(Phase::Precedence, &syntax_rules, &lexical_rules, dump);
    let syntax_rules = exclude_desugaring::check_returned_labels(syntax_rules, &exclusion_targets)?;
    dump_phase(Phase::ExcludeCheck, &syntax_rules, &lexical_rules, dump);
    // Create the final symbol table after all transformations. This must happen
    // after precedence desugaring because desugaring may add parameters to
    // nonterminals (e.g., E becomes E(p)), and the definitions must reflect that.
    let (definitions, symbol_table) = create_symbol_table(&syntax_rules, &lexical_rules);
    let lexical_rules: Vec<LexicalRule> = lexical_rules
        .into_iter()
        .map(|mut r| {
            let resolve = |operand: &mut Regex, kind: &str| {
                let Regex::Identifier(identifier) = operand else {
                    panic!("{kind} operand {operand} is not a rule name");
                };
                identifier.definition =
                    Some(symbol_table.get(&identifier.name).unwrap_or_else(|| {
                        panic!("{kind} terminal {} not found", identifier.name)
                    }));
            };
            for except in &mut r.except {
                resolve(except, "Except");
            }
            for restriction in &mut r.follow_restriction {
                resolve(restriction, "Follow restriction");
            }
            if let Some(restriction) = &mut r.precede_restriction {
                resolve(restriction, "Precede restriction");
            }
            r
        })
        .collect();

    let layout = grammar_def
        .layout
        .as_ref()
        .map(|layout| resolve_identifier(layout.clone(), &symbol_table));
    let mut syntax_rules = layout_insertion::transform(syntax_rules, layout.as_ref());

    // Every source nonterminal is an entry point and gets a start wrapper rule
    // (`StartX = Layout start:X Layout`, or `StartX = start:X` without layout),
    // so parsing always enters through a wrapper. The wrapper of the layout
    // nonterminal is `StartLayout = start:Layout`, without layout around it.
    // Derived nonterminals (EBNF expansion, desugaring helpers) are not entry
    // points.
    let layout_name = layout
        .as_ref()
        .and_then(|l| l.as_identifier())
        .map(|id| id.name.clone());
    let is_entry = |r: &SyntaxRule| source_order.contains_key(&r.head.name);
    let start_rules: Vec<_> = syntax_rules
        .iter()
        .filter(|r| is_entry(r))
        .map(|r| {
            let start_layout = layout
                .as_ref()
                .filter(|_| Some(&r.head.name) != layout_name.as_ref());
            add_start_rule(&r.head, start_layout, &symbol_table)
        })
        .collect();
    let start_nonterminals: FxHashMap<String, String> = syntax_rules
        .iter()
        .filter(|r| is_entry(r))
        .map(|r| (r.head.name.clone(), format!("Start{}", r.head.name)))
        .collect();
    let start_wrapper_names: FxHashSet<String> = start_nonterminals.values().cloned().collect();
    syntax_rules.extend(start_rules);
    // Dumped after the start wrappers are added so the layout phase shows the
    // StartX rules too, not only layout woven into existing rules. A grammar
    // without layout weaves nothing in but still gets its wrappers here, so the
    // dump runs unconditionally.
    dump_phase(Phase::Layout, &syntax_rules, &lexical_rules, dump);

    let lexical_rules_map: IndexMap<Terminal, LexicalRule> = lexical_rules
        .into_iter()
        .map(|r| (r.head.clone(), r))
        .collect();
    let productions: IndexMap<Nonterminal, Vec<Alternative>> =
        syntax_rules
            .into_iter()
            .fold(IndexMap::new(), |mut acc, r| {
                let alternatives: Vec<Alternative> = r
                    .priority_levels
                    .into_iter()
                    .flat_map(|l| l.alternatives)
                    .collect();
                acc.entry(r.head).or_default().extend(alternatives);
                acc
            });
    Ok(Grammar {
        name: grammar_def.name,
        productions,
        lexical_rules: lexical_rules_map,
        definitions,
        layout,
        symbol_table,
        start_nonterminals,
        start_wrapper_names,
        source_order,
    })
}

fn add_start_rule(
    nt: &Nonterminal,
    layout_identifier: Option<&Symbol>,
    symbol_table: &SymbolTable,
) -> SyntaxRule {
    let nt_name = &nt.name;
    let def_id = symbol_table
        .get(nt_name)
        .unwrap_or_else(|| panic!("{} is not defined", nt_name));
    let name = format!("Start{}", nt_name);
    let identifier = Identifier {
        name: nt_name.into(),
        definition: Some(def_id),
    };
    let symbol = if !nt.parameters.is_empty() {
        let arguments = Vec::from_fn(nt.parameters.len(), |_| Expr::Int(0));
        Symbol::Call {
            name: identifier,
            arguments,
        }
    } else {
        Symbol::Identifier(identifier)
    };

    let start_symbol = Symbol::Labeled {
        label: "start".into(),
        symbol: Box::new(symbol.clone()),
    };
    let symbols = match layout_identifier {
        Some(layout) => vec![layout.clone(), start_symbol, layout.clone()],
        None => vec![start_symbol],
    };
    SyntaxRule {
        head: Nonterminal {
            name,
            origin: Some(symbol),
            parameters: vec![],
        },
        priority_levels: vec![priority_level!(Alternative {
            symbols,
            label: None
        })],
        layout: LayoutStrategy::Default,
    }
}

#[derive(Debug)]
pub struct Grammar {
    pub name: String,
    productions: IndexMap<Nonterminal, Vec<Alternative>>,
    lexical_rules: IndexMap<Terminal, LexicalRule>,
    definitions: Vec<Definition>,
    pub symbol_table: SymbolTable,
    pub layout: Option<Symbol>,
    start_nonterminals: FxHashMap<String, String>,
    start_wrapper_names: FxHashSet<String>,
    source_order: FxHashMap<String, u16>,
}

impl PartialEq for Grammar {
    fn eq(&self, other: &Self) -> bool {
        self.productions == other.productions && self.lexical_rules == other.lexical_rules
    }
}

impl Grammar {
    pub fn count_nonterminals(&self) -> usize {
        self.productions.len()
    }
    /// Returns `u16::MAX` for derived rules, so callers can sort directly without
    /// special-casing missing entries.
    pub fn source_index(&self, name: &str) -> u16 {
        self.source_order.get(name).copied().unwrap_or(u16::MAX)
    }
    pub fn nonterminals(&self) -> impl Iterator<Item = &'_ Nonterminal> {
        self.productions.keys()
    }
    pub fn nonterminal(&self, name: &str) -> Option<&Nonterminal> {
        self.productions.keys().find(|n| n.name == name)
    }
    pub fn is_start(&self, nonterminal: &Nonterminal) -> bool {
        self.start_wrapper_names.contains(&nonterminal.name)
    }
    /// The definition of the layout of the grammar, which is a nonterminal or
    /// a terminal. `None` when the grammar does not have layout.
    pub fn layout_definition(&self) -> Option<&Definition> {
        let layout = self.layout.as_ref()?.as_identifier()?;
        Some(self.definition(layout.resolve()))
    }
    /// Returns true if `nonterminal` is the layout of the grammar.
    pub fn is_layout(&self, nonterminal: &Nonterminal) -> bool {
        matches!(
            self.layout_definition(),
            Some(Definition::Nonterminal(layout)) if layout == nonterminal
        )
    }
    /// The layout around the nonterminal that the start wrapper `start`
    /// wraps. This is the layout of the grammar, or `None` when the grammar
    /// does not have layout or `start` wraps the layout nonterminal.
    pub fn start_layout(&self, start: &Nonterminal) -> Option<&Symbol> {
        let wrapped = start.origin.as_ref()?.as_identifier()?;
        let layout = self.layout.as_ref()?;
        (layout.as_identifier()?.name != wrapped.name).then_some(layout)
    }
    /// Returns the associated start nonterminal for the given nonterminal, if it exists.
    pub fn start_nonterminal(&self, nonterminal: &Nonterminal) -> Option<&Nonterminal> {
        let wrapper_name = self.start_nonterminals.get(&nonterminal.name)?;
        self.nonterminal(wrapper_name)
    }
    pub fn alternatives(&self, nonterminal: &Nonterminal) -> &[Alternative] {
        self.productions.get(nonterminal).map_or(&[], |v| v)
    }
    pub fn terminals(&self) -> impl Iterator<Item = &'_ Terminal> {
        self.lexical_rules.keys()
    }
    pub fn terminal(&self, name: &str) -> Option<&Terminal> {
        self.lexical_rules.keys().find(|t| t.name == name)
    }
    pub fn lexical_rule(&self, terminal: &Terminal) -> Option<&LexicalRule> {
        self.lexical_rules.get(terminal)
    }
    /// The terminal an except (`\`) or required match (`&`) operand refers
    /// to, with its lexical rule. Panics when the operand is not a terminal or
    /// has restrictions of its own. Both restrictions use only the language of
    /// the operand.
    pub fn match_exact_operand(&self, operand: &Identifier) -> (&Terminal, &LexicalRule) {
        let Definition::Terminal(terminal) = self.definition(operand.resolve()) else {
            panic!(
                "The operand {} of an except or a required match must refer to a terminal",
                operand.name
            );
        };
        let rule = self
            .lexical_rule(terminal)
            .unwrap_or_else(|| panic!("Terminal {} is not defined", terminal.name));
        assert!(
            rule.except.is_empty()
                && rule.follow_restriction.is_empty()
                && rule.precede_restriction.is_none(),
            "The operand {} of an except or a required match must not have restrictions of its own",
            terminal.name
        );
        (terminal, rule)
    }
    pub fn definition(&self, definition_id: DefinitionId) -> &Definition {
        &self.definitions[definition_id.0 as usize]
    }
    pub fn is_terminal(&self, ident: &Identifier) -> bool {
        matches!(
            ident.definition.map(|d| self.definition(d)),
            Some(Definition::Terminal(_))
        )
    }
}

impl Display for Grammar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "grammar {}\n", self.name)?;
        for (head, alternatives) in &self.productions {
            writeln!(f, "{}", head)?;
            if let Some((first, rest)) = alternatives.split_first() {
                writeln!(f, "  = {}", first)?;
                for alternative in rest {
                    writeln!(f, "  | {}", alternative)?;
                }
            }
            writeln!(f)?;
        }
        for (_, rule) in &self.lexical_rules {
            writeln!(f, "{}", rule)?;
        }
        Ok(())
    }
}

#[macro_export]
macro_rules! labeled {
    ($label:literal, $symbol:expr) => {
        $crate::grammar::symbols::Symbol::Labeled {
            label: $label.into(),
            symbol: Box::new($symbol),
        }
    };
}

#[macro_export]
macro_rules! id {
    ($name:expr) => {
        $crate::grammar::symbols::Symbol::Identifier($crate::grammar::symbols::Identifier {
            name: $name.into(),
            definition: None,
        })
    };
}

#[macro_export]
macro_rules! lit {
    ($name:literal) => {
        $crate::grammar::symbols::Symbol::Literal($crate::grammar::symbols::Literal::exact($name))
    };
}

#[macro_export]
macro_rules! alt {
    ($($symbol:expr),* $(,)?) => {
        $crate::grammar::symbols::Symbol::Alt(vec![$($symbol),*])
    };
}

#[macro_export]
macro_rules! group {
    ($($symbol:expr),* $(,)?) => {
        $crate::grammar::symbols::Symbol::Group(vec![$($symbol),*])
    };
}

#[macro_export]
macro_rules! plus {
    ($symbol:expr) => {
        $crate::grammar::symbols::Symbol::Plus(Box::new($symbol), None)
    };
    ($symbol:expr, $sep:expr) => {
        $crate::grammar::symbols::Symbol::Plus(Box::new($symbol), Some(Box::new($sep)))
    };
}

#[macro_export]
macro_rules! star {
    ($symbol:expr) => {
        $crate::grammar::symbols::Symbol::Star(Box::new($symbol), None)
    };
    ($symbol:expr, $sep:expr) => {
        $crate::grammar::symbols::Symbol::Star(Box::new($symbol), Some(Box::new($sep)))
    };
}

#[macro_export]
macro_rules! opt {
    ($symbol:expr) => {
        $crate::grammar::symbols::Symbol::Opt(Box::new($symbol))
    };
}

#[macro_export]
macro_rules! except {
    ($symbol:expr, $($except:expr),+ $(,)?) => {
        $crate::grammar::symbols::Symbol::restricted(
            $symbol,
            $crate::grammar::symbols::Restrictions {
                excepts: $crate::restriction_ids!($($except),+),
                ..Default::default()
            },
        )
    };
}

#[macro_export]
macro_rules! require {
    ($symbol:expr, $($operand:expr),+ $(,)?) => {
        $crate::grammar::symbols::Symbol::restricted(
            $symbol,
            $crate::grammar::symbols::Restrictions {
                required: $crate::restriction_ids!($($operand),+),
                ..Default::default()
            },
        )
    };
}

#[macro_export]
macro_rules! follow {
    ($symbol:expr, $($restriction:expr),+ $(,)?) => {
        $crate::grammar::symbols::Symbol::restricted(
            $symbol,
            $crate::grammar::symbols::Restrictions {
                follow: $crate::restriction_ids!($($restriction),+),
                ..Default::default()
            },
        )
    };
}

#[macro_export]
macro_rules! precede {
    ($symbol:expr, $($restriction:expr),+ $(,)?) => {
        $crate::grammar::symbols::Symbol::restricted(
            $symbol,
            $crate::grammar::symbols::Restrictions {
                precede: $crate::restriction_ids!($($restriction),+),
                ..Default::default()
            },
        )
    };
}

/// The operand list of one restriction kind, with an identifier operand for
/// each name.
#[macro_export]
macro_rules! restriction_ids {
    ($($name:expr),+ $(,)?) => {
        vec![
            $(
                $crate::grammar::symbols::RestrictionOperand::Identifier(
                    $crate::grammar::symbols::Identifier {
                        name: $name.into(),
                        definition: None,
                    },
                ),
            )+
        ]
    };
}

#[macro_export]
macro_rules! exclude {
    ($symbol:expr, $($label:expr),+ $(,)?) => {
        $crate::grammar::symbols::Symbol::Exclude {
            symbol: Box::new($symbol),
            labels: vec![$($label.into()),+],
        }
    };
}

#[macro_export]
macro_rules! call {
    ($name:expr, $($arg:expr),* $(,)?) => {
        $crate::grammar::symbols::Symbol::Call {
            name: $crate::grammar::symbols::Identifier {
                name: $name.into(),
                definition: None,
            },
            arguments: vec![$($crate::grammar::symbols::IntoExpr::into_expr($arg)),*],
        }
    };
}

/// Creates an equality expression.
#[macro_export]
macro_rules! eq {
    ($left:expr, $right:expr $(,)?) => {
        $crate::grammar::symbols::Expr::Cond($crate::grammar::symbols::Cond {
            left: Box::new($crate::grammar::symbols::IntoExpr::into_expr($left)),
            right: Box::new($crate::grammar::symbols::IntoExpr::into_expr($right)),
            op: $crate::grammar::symbols::CondOp::Eq,
        })
    };
}

/// Creates an inequality expression.
#[macro_export]
macro_rules! ne {
    ($left:expr, $right:expr $(,)?) => {
        $crate::grammar::symbols::Expr::Cond($crate::grammar::symbols::Cond {
            left: Box::new($crate::grammar::symbols::IntoExpr::into_expr($left)),
            right: Box::new($crate::grammar::symbols::IntoExpr::into_expr($right)),
            op: $crate::grammar::symbols::CondOp::Neq,
        })
    };
}

/// Creates a less-than-or-equal expression.
#[macro_export]
macro_rules! le {
    ($left:expr, $right:expr $(,)?) => {
        $crate::grammar::symbols::Expr::Cond($crate::grammar::symbols::Cond {
            left: Box::new($crate::grammar::symbols::IntoExpr::into_expr($left)),
            right: Box::new($crate::grammar::symbols::IntoExpr::into_expr($right)),
            op: $crate::grammar::symbols::CondOp::Leq,
        })
    };
}

/// Creates a greater-than-or-equal expression.
#[macro_export]
macro_rules! ge {
    ($left:expr, $right:expr $(,)?) => {
        $crate::grammar::symbols::Expr::Cond($crate::grammar::symbols::Cond {
            left: Box::new($crate::grammar::symbols::IntoExpr::into_expr($left)),
            right: Box::new($crate::grammar::symbols::IntoExpr::into_expr($right)),
            op: $crate::grammar::symbols::CondOp::Geq,
        })
    };
}

/// Creates a logical disjunction.
#[macro_export]
macro_rules! or {
    ($left:expr, $right:expr $(,)?) => {
        $crate::grammar::symbols::Expr::Or(
            Box::new($crate::grammar::symbols::IntoExpr::into_expr($left)),
            Box::new($crate::grammar::symbols::IntoExpr::into_expr($right)),
        )
    };
}

/// Creates a logical conjunction.
#[macro_export]
macro_rules! and {
    ($left:expr, $right:expr $(,)?) => {
        $crate::grammar::symbols::Expr::And(
            Box::new($crate::grammar::symbols::IntoExpr::into_expr($left)),
            Box::new($crate::grammar::symbols::IntoExpr::into_expr($right)),
        )
    };
}

#[macro_export]
macro_rules! cond_expr {
    ($left:literal == $right:literal) => {
        $crate::eq!($left, $right)
    };
    ($left:literal != $right:literal) => {
        $crate::ne!($left, $right)
    };
    ($left:literal <= $right:literal) => {
        $crate::le!($left, $right)
    };
    ($left:literal >= $right:literal) => {
        $crate::ge!($left, $right)
    };
}

/// Creates a condition symbol from a comparison or a composed expression.
#[macro_export]
macro_rules! cond {
    (($($c1:tt)*) || ($($c2:tt)*)) => {
        $crate::cond!($crate::or!(
            $crate::cond_expr!($($c1)*),
            $crate::cond_expr!($($c2)*),
        ))
    };
    ($left:literal == $right:literal) => {
        $crate::cond!($crate::eq!($left, $right))
    };
    ($left:literal != $right:literal) => {
        $crate::cond!($crate::ne!($left, $right))
    };
    ($left:literal <= $right:literal) => {
        $crate::cond!($crate::le!($left, $right))
    };
    ($left:literal >= $right:literal) => {
        $crate::cond!($crate::ge!($left, $right))
    };
    ($expression:expr $(,)?) => {
        $crate::grammar::symbols::Symbol::Condition($expression)
    };
}

#[macro_export]
macro_rules! ternary {
    ($cond:expr, $then:expr, $else:expr) => {
        $crate::grammar::symbols::Expr::Ternary {
            cond: Box::new($cond),
            then: Box::new($crate::grammar::symbols::IntoExpr::into_expr($then)),
            r#else: Box::new($crate::grammar::symbols::IntoExpr::into_expr($else)),
        }
    };
}

#[macro_export]
macro_rules! min {
    ($a:expr, $b:expr) => {
        $crate::grammar::symbols::Expr::Min(
            Box::new($crate::grammar::symbols::IntoExpr::into_expr($a)),
            Box::new($crate::grammar::symbols::IntoExpr::into_expr($b)),
        )
    };
}

#[macro_export]
macro_rules! tuple {
    ($($value:expr),+ $(,)?) => {
        $crate::grammar::symbols::Expr::Tuple(vec![$($crate::grammar::symbols::IntoExpr::into_expr($value)),+])
    };
}

#[macro_export]
macro_rules! ret {
    (expr $e:expr) => {
        $crate::grammar::symbols::Symbol::Return($e)
    };
    ($value:expr) => {
        $crate::grammar::symbols::Symbol::Return($crate::grammar::symbols::Expr::Int($value))
    };
}

#[macro_export]
macro_rules! bind {
    (($($name:literal),+ $(,)?), $symbol:expr) => {
        $crate::grammar::symbols::Symbol::Binding {
            pattern: $crate::grammar::symbols::BindingPattern::Tuple(vec![$($name.into()),+]),
            symbol: Box::new($symbol),
        }
    };
    ($name:literal, $symbol:expr) => {
        $crate::grammar::symbols::Symbol::Binding {
            pattern: $name.into(),
            symbol: Box::new($symbol),
        }
    };
}

#[macro_export]
macro_rules! alternative {
    ($($symbol:expr),* $(,)?) => {
        $crate::grammar::def::Alternative {
            symbols: vec![$($symbol),*],
            label: None,
        }
    };
    ($($symbol:expr),+ $(,)? ; #$label:ident) => {
        $crate::grammar::def::Alternative {
            symbols: vec![$($symbol),+],
            label: Some(stringify!($label).to_string()),
        }
    };
}

#[macro_export]
macro_rules! left {
    () => {
        $crate::grammar::def::Associativity::Left
    };
}

#[macro_export]
macro_rules! right {
    () => {
        $crate::grammar::def::Associativity::Right
    };
}

#[macro_export]
macro_rules! non_assoc {
    () => {
        $crate::grammar::def::Associativity::NonAssoc
    };
}

#[macro_export]
macro_rules! priority_level {
    ($assoc:expr; $($alt:expr),* $(,)?) => {
        $crate::grammar::def::PriorityLevel {
            alternatives: vec![$($alt),*],
            associativity: Some($assoc),
        }
    };
    ($($alt:expr),* $(,)?) => {
        $crate::grammar::def::PriorityLevel {
            alternatives: vec![$($alt),*],
            associativity: None,
        }
    };
}

#[macro_export]
macro_rules! syntax_rule {
    ($head:literal ( $( $pname:literal : $pty:ident ),* $(,)? ) => $($level:expr),* $(,)?) => {
        $crate::grammar::def::SyntaxRule {
            head: $crate::grammar::symbols::Nonterminal::with_params(
                $head,
                vec![$($crate::grammar::symbols::Parameter {
                    name: $pname.into(),
                    ty: $crate::grammar::symbols::ParamType::$pty,
                }),*],
            ),
            priority_levels: vec![$($level.into()),*],
            layout: $crate::grammar::def::LayoutStrategy::Default,
        }
    };
    ($head:literal => $($level:expr),* $(,)?) => {
        $crate::grammar::def::SyntaxRule {
            head: $crate::grammar::symbols::Nonterminal::new($head),
            priority_levels: vec![$($level.into()),*],
            layout: $crate::grammar::def::LayoutStrategy::Default,
        }
    };
}

#[macro_export]
macro_rules! lexical_rule {
    ($head:literal => $regex:expr) => {
        $crate::grammar::def::LexicalRule::new(
            $crate::grammar::symbols::Terminal::new($head),
            $regex,
        )
    };
}

#[macro_export]
macro_rules! grammar_def {
    (
        $name:literal,
        syntax: [$($syntax:expr),* $(,)?]
        $(, lexical: [$($lexical:expr),* $(,)?])?
        , layout: $layout:expr
        $(,)?
    ) => {
        $crate::grammar::def::GrammarDef {
            name: $name.to_string(),
            syntax_rules: vec![$($syntax),*],
            lexical_rules: vec![$($($lexical),*)?],
            layout: Some($layout),
            identifier_rules: vec![],
        }
    };
    (
        $name:literal,
        syntax: [$($syntax:expr),* $(,)?]
        $(, lexical: [$($lexical:expr),* $(,)?])?
        $(,)?
    ) => {
        $crate::grammar::def::GrammarDef {
            name: $name.to_string(),
            syntax_rules: vec![$($syntax),*],
            lexical_rules: vec![$($($lexical),*)?],
            layout: None,
            identifier_rules: vec![],
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::regex::{CharRange, Regex};
    use crate::grammar::symbols::TerminalKind;

    #[test]
    fn condition_macros_compose_expressions_and_evaluate_arguments_once() {
        let mut evaluations = 0;
        let condition = cond!(and!(
            ge!(
                {
                    evaluations += 1;
                    Expr::Ref("p".to_string())
                },
                1,
            ),
            or!(eq!(min!("p", 3), 3), le!("p", 2)),
        ));

        assert_eq!(cond!("a" != 3), cond!(ne!("a", 3)));
        assert_eq!(cond!(ne!("a", 3)).to_string(), "[a != 3]");
        assert_eq!(
            cond!(("a" != 3) || ("p" == 0)),
            cond!(or!(ne!("a", 3), eq!("p", 0))),
        );
        assert_eq!(evaluations, 1);
        assert_eq!(
            condition.to_string(),
            "[(p >= 1) && ((min(p, 3) == 3) || (p <= 2))]"
        );
        assert_eq!(
            cond!(("p" == 0) || ("p" >= 2)),
            cond!(or!(eq!("p", 0), ge!("p", 2))),
        );
    }

    fn id(name: &str) -> Identifier {
        Identifier {
            name: name.into(),
            definition: None,
        }
    }

    fn lexical(name: &str, regex: Regex) -> LexicalRule {
        LexicalRule::new(Terminal::new(name), regex)
    }

    fn reference(name: &str) -> Regex {
        Regex::Identifier(id(name))
    }

    fn names(operands: &[Regex]) -> Vec<&str> {
        operands
            .iter()
            .map(|operand| operand.identifier().name.as_str())
            .collect()
    }

    fn find<'a>(rules: &'a [LexicalRule], name: &str) -> &'a LexicalRule {
        rules.iter().find(|r| r.head.name == name).unwrap()
    }

    /// A whole-body reference inherits the referenced rule's `\`, `!>>`, and
    /// `!<<`, following the chain past intermediate references, while the body
    /// itself inlines to the chain's base regex.
    #[test]
    fn whole_body_reference_inherits_restrictions() {
        let letters = lexical("Letters", Regex::plus(Regex::range('a', 'z')));
        let mut identifier = lexical("Identifier", reference("Letters"));
        identifier.except = vec![reference("Keyword")];
        identifier.follow_restriction = vec![reference("Digit")];
        identifier.precede_restriction = Some(reference("JavaLetter"));
        let mut type_id = lexical("TypeId", reference("Identifier"));
        type_id.except = vec![reference("Var")];

        let rules = inline_regex_refs(vec![letters, identifier, type_id]).unwrap();

        let type_id = find(&rules, "TypeId");
        assert_eq!(names(&type_id.except), ["Var", "Keyword"]);
        assert_eq!(names(&type_id.follow_restriction), ["Digit"]);
        assert_eq!(
            type_id
                .precede_restriction
                .as_ref()
                .unwrap()
                .identifier()
                .name,
            "JavaLetter"
        );
        assert_eq!(type_id.regex, Regex::plus(Regex::range('a', 'z')));
        // The referenced rule keeps exactly its own restrictions.
        let identifier = find(&rules, "Identifier");
        assert_eq!(names(&identifier.except), ["Keyword"]);
    }

    /// A restricted reference buried in a larger regex can't carry its
    /// restrictions to the whole rule, so it is an error rather than a drop.
    #[test]
    fn restricted_reference_in_a_sequence_is_rejected() {
        let mut identifier = lexical("Identifier", Regex::plus(Regex::range('a', 'z')));
        identifier.except = vec![reference("Keyword")];
        let bar = lexical("Bar", Regex::plus(Regex::range('0', '9')));
        let foo = lexical(
            "Foo",
            Regex::seq(vec![reference("Identifier"), reference("Bar")]),
        );

        let errors = inline_regex_refs(vec![identifier, bar, foo]).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("`Foo` references `Identifier` inside a larger regex"));
    }

    /// Two different precede restrictions stacked along a whole-body chain
    /// can't share one rule.
    #[test]
    fn conflicting_precede_restrictions_are_rejected() {
        let letters = lexical("Letters", Regex::plus(Regex::range('a', 'z')));
        let mut identifier = lexical("Identifier", reference("Letters"));
        identifier.precede_restriction = Some(reference("Bang"));
        let mut foo = lexical("Foo", reference("Identifier"));
        foo.precede_restriction = Some(reference("Dot"));

        let errors = inline_regex_refs(vec![letters, identifier, foo]).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("stacks precede restrictions"));
    }

    /// `Call = i"sum" "("` has the regex of `i"sum("`.
    #[test]
    fn a_sequence_inside_a_sequence_is_flattened() {
        let call = lexical(
            "Call",
            Regex::Seq(vec![
                Regex::ignore_case_literal("sum"),
                Regex::exact_literal("("),
            ]),
        );

        let rules = inline_regex_refs(vec![call]).unwrap();

        assert_eq!(
            find(&rules, "Call").regex,
            Regex::ignore_case_literal("sum(")
        );
    }

    /// `Call = Callee "("` with `Callee = i"sum"` has the regex of `i"sum("`.
    #[test]
    fn an_inlined_sequence_is_flattened() {
        let callee = lexical("Callee", Regex::ignore_case_literal("sum"));
        let call = lexical(
            "Call",
            Regex::Seq(vec![reference("Callee"), Regex::exact_literal("(")]),
        );

        let rules = inline_regex_refs(vec![call, callee]).unwrap();

        assert_eq!(
            find(&rules, "Call").regex,
            Regex::ignore_case_literal("sum(")
        );
    }

    /// Flattening the body of `Alias` would leave the reference as its only
    /// part, and `Alias` would inherit the restriction.
    #[test]
    fn a_restricted_reference_beside_an_empty_sequence_is_rejected() {
        let mut identifier = lexical("Identifier", Regex::plus(Regex::range('a', 'z')));
        identifier.except = vec![reference("Keyword")];
        let alias = lexical(
            "Alias",
            Regex::Seq(vec![Regex::Seq(vec![]), reference("Identifier")]),
        );

        let errors = inline_regex_refs(vec![identifier, alias]).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("`Alias` references `Identifier` inside a larger regex"));
    }

    /// In `Name = Digit !<< [a-z]+ \ "Digit" !>> [0-9] !>> '+'`, the operand
    /// `"Digit"` refers to a new rule `"Digit"`, not to the rule `Digit`, and
    /// `'+'` refers to the rule of the syntax literal `"+"`.
    #[test]
    fn lexical_operands_become_references_to_added_rules() {
        let digits = Regex::char_class(
            vec![CharRange {
                start: '0',
                end: '9',
            }],
            false,
        );
        let plus = Literal::exact("+");
        let plus = LexicalRule::new(plus.terminal(), plus.regex());
        let digit = lexical("Digit", digits.clone());
        let mut name = lexical("Name", Regex::plus(Regex::range('a', 'z')));
        name.precede_restriction = Some(reference("Digit"));
        name.except = vec![Regex::exact_literal("Digit")];
        name.follow_restriction = vec![digits.clone(), Regex::Char('+')];

        let rules = add_lexical_rules_for_operands(vec![plus, digit, name]);

        let name = find(&rules, "Name");
        assert_eq!(name.precede_restriction, Some(reference("Digit")));
        assert_eq!(names(&name.except), [r#""Digit""#]);
        assert_eq!(names(&name.follow_restriction), ["[0-9]", r#""+""#]);
        let heads: Vec<&str> = rules.iter().map(|rule| rule.head.name.as_str()).collect();
        assert_eq!(heads, [r#""+""#, "Digit", "Name", r#""Digit""#, "[0-9]"]);
        let digit_text = find(&rules, r#""Digit""#);
        assert_eq!(digit_text.regex, Regex::exact_literal("Digit"));
        assert_eq!(digit_text.head.kind, TerminalKind::Literal);
        let digits_class = find(&rules, "[0-9]");
        assert_eq!(digits_class.regex, digits);
        assert_eq!(digits_class.head.kind, TerminalKind::LexicalRule);
    }

    /// In `Name = [a-z]+ !>> i"a+" !>> i"+"`, the operand `i"a+"` refers to a
    /// new rule `[A a]+`, the rendering of its regex. The operand `i"+"`
    /// refers to a new rule `"+"`, because its regex is the regex of `"+"`.
    #[test]
    fn ignore_case_lexical_operands_become_references_to_added_rules() {
        let mut name = lexical("Name", Regex::plus(Regex::range('a', 'z')));
        name.follow_restriction = vec![
            Regex::ignore_case_literal("a+"),
            Regex::ignore_case_literal("+"),
        ];

        let rules = add_lexical_rules_for_operands(vec![name]);

        let name = find(&rules, "Name");
        assert_eq!(names(&name.follow_restriction), ["[A a]+", r#""+""#]);
        let a_plus = find(&rules, "[A a]+");
        assert_eq!(a_plus.regex, Regex::ignore_case_literal("a+"));
        assert_eq!(a_plus.head.kind, TerminalKind::LexicalRule);
        let plus = find(&rules, r#""+""#);
        assert_eq!(plus.regex, Regex::exact_literal("+"));
        assert_eq!(plus.head.kind, TerminalKind::Literal);
    }
}

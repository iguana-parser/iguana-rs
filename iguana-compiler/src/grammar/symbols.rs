use core::hash;
use std::{fmt::Display, hash::Hasher};

use itertools::Itertools;
use quote::{ToTokens, quote};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::escapes::escape_literal;
use crate::grammar::def::Grammar;
use crate::grammar::regex::Regex;
use crate::grammar::transformations::transform_symbol;

#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Definition {
    Terminal(Terminal),
    Nonterminal(Nonterminal),
}

impl Definition {
    pub fn name(&self) -> &str {
        match self {
            Definition::Terminal(terminal) => &terminal.name,
            Definition::Nonterminal(nonterminal) => &nonterminal.name,
        }
    }
    pub fn display_name(&self) -> String {
        match self {
            Definition::Terminal(terminal) => terminal.display_name().to_string(),
            Definition::Nonterminal(nonterminal) => nonterminal.display_name(),
        }
    }
    pub fn as_nonterminal(&self) -> &Nonterminal {
        match self {
            Definition::Terminal(_) => panic!(),
            Definition::Nonterminal(n) => n,
        }
    }
}

impl Display for Definition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Definition::Terminal(t) => write!(f, "{}", t),
            Definition::Nonterminal(n) => write!(f, "{}", n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Symbol {
    Labeled {
        label: String,
        symbol: Box<Symbol>,
    },
    Identifier(Identifier),
    Literal(Literal),
    Group(Vec<Symbol>),
    Opt(Box<Symbol>),
    Alt(Vec<Symbol>),
    Star(Box<Symbol>, Option<Box<Symbol>>), // symbol, separator
    Plus(Box<Symbol>, Option<Box<Symbol>>), // symbol, separator
    // A symbol reference with its restrictions, which correspond to the `\`,
    // `&`, `!>>`, `!>>>`, and `!<<` operators in the concrete syntax.
    //
    // In the following, Id is the restricted symbol and X the restriction, always a regular
    // expression:
    //
    // - Except restriction: `Id \ X` disallows a string of Id that is also in the language
    //   of X.
    // - Required match: `Id & X` disallows a string of Id that is not in the language of X.
    // - Follow restriction: `Id !>> X` disallows X directly after Id. `Id !>>> X` disallows
    //   X after the layout that follows Id.
    // - Precede restriction: `X !<< Id` disallows X directly before Id.
    Restricted {
        symbol: Box<Symbol>,
        restrictions: Restrictions,
    },
    // Corresponds to the `!` operator in the concrete syntax.
    // `A !label` means use nonterminal A but exclude the alternative labeled `label`.
    // Desugared into a new nonterminal with the excluded alternatives removed.
    Exclude {
        symbol: Box<Symbol>,
        labels: Vec<String>,
    },
    Call {
        name: Identifier,
        arguments: Vec<Expr>,
    },
    // Data-dependent condition
    Condition(Expr),
    Return(Expr),
    Binding {
        pattern: BindingPattern,
        symbol: Box<Symbol>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Expr {
    Int(i64),
    /// Components of a tuple, in order.
    Tuple(Vec<Expr>),
    /// An integer with a display name preserved by transformations.
    /// Evaluates to `value`; grammar printing uses `name`.
    DisplayInt {
        value: i64,
        name: String,
    },
    Cond(Cond),
    Ref(String),
    Or(Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    BitAnd(Box<Expr>, Box<Expr>),
    BitOr(Box<Expr>, Box<Expr>),
    Shl(Box<Expr>, Box<Expr>),
    Shr(Box<Expr>, Box<Expr>),
    Min(Box<Expr>, Box<Expr>),
    Ternary {
        cond: Box<Expr>,
        then: Box<Expr>,
        r#else: Box<Expr>,
    },
}

impl Expr {
    /// Rewrites expressions from their innermost children outward.
    pub fn transform(self, f: &mut impl FnMut(Expr) -> Expr) -> Expr {
        let child = |expr: Box<Expr>, f: &mut _| Box::new(expr.transform(f));
        let expr = match self {
            Self::Tuple(values) => {
                Self::Tuple(values.into_iter().map(|value| value.transform(f)).collect())
            }
            Self::Cond(cond) => Self::Cond(Cond {
                left: child(cond.left, f),
                right: child(cond.right, f),
                op: cond.op,
            }),
            Self::Or(l, r) => Self::Or(child(l, f), child(r, f)),
            Self::And(l, r) => Self::And(child(l, f), child(r, f)),
            Self::BitAnd(l, r) => Self::BitAnd(child(l, f), child(r, f)),
            Self::BitOr(l, r) => Self::BitOr(child(l, f), child(r, f)),
            Self::Shl(l, r) => Self::Shl(child(l, f), child(r, f)),
            Self::Shr(l, r) => Self::Shr(child(l, f), child(r, f)),
            Self::Min(l, r) => Self::Min(child(l, f), child(r, f)),
            Self::Ternary { cond, then, r#else } => Self::Ternary {
                cond: child(cond, f),
                then: child(then, f),
                r#else: child(r#else, f),
            },
            leaf => leaf,
        };
        f(expr)
    }

    /// Whether the expression reads `name`.
    pub fn reads(&self, name: &str) -> bool {
        match self {
            Self::Ref(reference) => reference == name,
            Self::Int(_) | Self::DisplayInt { .. } => false,
            Self::Tuple(values) => values.iter().any(|value| value.reads(name)),
            Self::Cond(cond) => cond.left.reads(name) || cond.right.reads(name),
            Self::Or(l, r)
            | Self::And(l, r)
            | Self::BitAnd(l, r)
            | Self::BitOr(l, r)
            | Self::Shl(l, r)
            | Self::Shr(l, r)
            | Self::Min(l, r) => l.reads(name) || r.reads(name),
            Self::Ternary { cond, then, r#else } => {
                cond.reads(name) || then.reads(name) || r#else.reads(name)
            }
        }
    }
}

/// Names bound by a nonterminal call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BindingPattern {
    /// Binds the whole returned value to one name.
    Name(String),
    /// Binds the components of a tuple to names in order.
    Tuple(Vec<String>),
}

impl BindingPattern {
    /// The names bound by this pattern, in assignment order.
    pub fn names(&self) -> &[String] {
        match self {
            Self::Name(name) => std::slice::from_ref(name),
            Self::Tuple(names) => names,
        }
    }
}

impl From<String> for BindingPattern {
    fn from(name: String) -> Self {
        Self::Name(name)
    }
}

impl From<&str> for BindingPattern {
    fn from(name: &str) -> Self {
        Self::Name(name.to_string())
    }
}

impl Display for BindingPattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Name(name) => write!(f, "{name}"),
            Self::Tuple(names) => write!(f, "({})", names.iter().join(", ")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Cond {
    pub left: Box<Expr>,
    pub right: Box<Expr>,
    pub op: CondOp,
}

impl Display for Cond {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} {}", self.left, self.op, self.right)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CondOp {
    Eq,
    Neq,
    Leq,
    Geq,
}

impl Display for CondOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CondOp::Eq => write!(f, "=="),
            CondOp::Neq => write!(f, "!="),
            CondOp::Leq => write!(f, "<="),
            CondOp::Geq => write!(f, ">="),
        }
    }
}

impl Display for Expr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Expr::Int(i) => write!(f, "{i}"),
            Expr::Tuple(values) => write!(f, "({})", values.iter().join(", ")),
            Expr::DisplayInt { name, .. } => write!(f, "{name}"),
            Expr::Cond(cond) => write!(f, "{}", cond),
            Expr::Ref(name) => write!(f, "{}", name),
            Expr::Or(left, right) => write!(f, "{} || {}", Operand(left), Operand(right)),
            Expr::And(left, right) => write!(f, "{} && {}", Operand(left), Operand(right)),
            Expr::BitAnd(left, right) => write!(f, "{} & {}", Operand(left), Operand(right)),
            Expr::BitOr(left, right) => write!(f, "{} | {}", Operand(left), Operand(right)),
            Expr::Shl(left, right) => write!(f, "{} << {}", Operand(left), Operand(right)),
            Expr::Shr(left, right) => write!(f, "{} >> {}", Operand(left), Operand(right)),
            Expr::Min(left, right) => write!(f, "min({}, {})", left, right),
            Expr::Ternary { cond, then, r#else } => {
                write!(
                    f,
                    "{} ? {} : {}",
                    Operand(cond),
                    Operand(then),
                    Operand(r#else)
                )
            }
        }
    }
}

/// Display wrapper that parenthesizes compound expressions when they
/// appear as operands of another expression. Without this, the bare
/// `Display` for `Expr` would print `(p == 0 || p >= 2) && a != 1` as
/// `p == 0 || p >= 2 && a != 1`, which reads as a different grouping. The generator
/// emits correct parenthesized code regardless; this only affects how
/// expressions appear in grammar-rule comments and debug output.
struct Operand<'a>(&'a Expr);

impl<'a> Display for Operand<'a> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Expr::Int(_)
            | Expr::Ref(_)
            | Expr::Min(..)
            | Expr::Tuple(_)
            | Expr::DisplayInt { .. } => write!(f, "{}", self.0),
            _ => write!(f, "({})", self.0),
        }
    }
}

/// Converts literals to `Expr` values: string literals become `Expr::Ref`,
/// integer literals become `Expr::Int`. Used by the expression constructor macros.
pub trait IntoExpr {
    fn into_expr(self) -> Expr;
}

impl IntoExpr for &str {
    fn into_expr(self) -> Expr {
        Expr::Ref(self.into())
    }
}

impl IntoExpr for i32 {
    fn into_expr(self) -> Expr {
        Expr::Int(self as i64)
    }
}

impl IntoExpr for i64 {
    fn into_expr(self) -> Expr {
        Expr::Int(self)
    }
}

impl IntoExpr for Expr {
    fn into_expr(self) -> Expr {
        self
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Restrictions {
    /// The `!<<` restrictions.
    pub precede: Vec<RestrictionOperand>,
    /// The `\` restrictions.
    pub excepts: Vec<RestrictionOperand>,
    /// The `&` restrictions.
    pub required: Vec<RestrictionOperand>,
    /// The `!>>` restrictions.
    pub follow: Vec<RestrictionOperand>,
    /// The `!>>>` restrictions.
    pub layout_aware_follow: Vec<RestrictionOperand>,
}

impl Restrictions {
    pub fn is_empty(&self) -> bool {
        self.precede.is_empty()
            && self.excepts.is_empty()
            && self.required.is_empty()
            && self.follow.is_empty()
            && self.layout_aware_follow.is_empty()
    }

    /// True if any restriction is tested at or after the matched span (`\`,
    /// `&`, `!>>`, `!>>>`).
    pub fn has_post_conditions(&self) -> bool {
        !self.excepts.is_empty()
            || !self.required.is_empty()
            || !self.follow.is_empty()
            || !self.layout_aware_follow.is_empty()
    }

    /// The restrictions with `f` applied to each operand.
    pub fn map_operands(self, mut f: impl FnMut(RestrictionOperand) -> RestrictionOperand) -> Self {
        let mut map =
            |operands: Vec<RestrictionOperand>| operands.into_iter().map(&mut f).collect();
        Restrictions {
            precede: map(self.precede),
            excepts: map(self.excepts),
            required: map(self.required),
            follow: map(self.follow),
            layout_aware_follow: map(self.layout_aware_follow),
        }
    }

    /// The operands of all restrictions.
    pub fn operands(&self) -> impl Iterator<Item = &RestrictionOperand> {
        self.precede
            .iter()
            .chain(&self.excepts)
            .chain(&self.required)
            .chain(&self.follow)
            .chain(&self.layout_aware_follow)
    }

    /// The identifiers of all restrictions. A literal operand has no
    /// identifier and is skipped.
    pub fn ids(&self) -> impl Iterator<Item = &Identifier> {
        self.operands().filter_map(|operand| match operand {
            RestrictionOperand::Identifier(identifier) => Some(identifier),
            RestrictionOperand::Literal(_) => None,
        })
    }
}

impl Symbol {
    /// The symbol with `restrictions` attached, or the symbol itself when
    /// `restrictions` is empty. `Restricted` nodes do not nest: a symbol
    /// reference holds all its restrictions in one node.
    pub fn restricted(symbol: Symbol, restrictions: Restrictions) -> Symbol {
        debug_assert!(
            !matches!(symbol, Symbol::Restricted { .. }),
            "Restricted nodes do not nest"
        );
        if restrictions.is_empty() {
            symbol
        } else {
            Symbol::Restricted {
                symbol: Box::new(symbol),
                restrictions,
            }
        }
    }

    /// Returns `true` if this symbol produces a node in the parse tree.
    /// Symbols like `Condition` and `Return` are semantic-only and do not
    /// appear in the parse tree.
    pub fn is_parse_tree_symbol(&self) -> bool {
        !matches!(self, Symbol::Condition(_) | Symbol::Return(_))
    }

    /// Returns true for a repetition symbol (`A*` or `A+`).
    pub fn is_list(&self) -> bool {
        matches!(self, Symbol::Star(_, _) | Symbol::Plus(_, _))
    }

    pub fn label(&self) -> Option<&str> {
        match self {
            Symbol::Labeled { label, .. } => Some(label),
            _ => None,
        }
    }

    /// Returns the inner symbol if this is a wrapper (`Labeled` or `Binding`),
    /// or `self` otherwise.
    pub fn unwrap(&self) -> &Symbol {
        match self {
            Symbol::Labeled { symbol, .. }
            | Symbol::Binding { symbol, .. }
            | Symbol::Restricted { symbol, .. }
            | Symbol::Exclude { symbol, .. } => symbol,
            Symbol::Identifier(_)
            | Symbol::Literal(_)
            | Symbol::Group(_)
            | Symbol::Opt(_)
            | Symbol::Alt(_)
            | Symbol::Star(_, _)
            | Symbol::Plus(_, _)
            | Symbol::Call { .. }
            | Symbol::Condition(_)
            | Symbol::Return(_) => self,
        }
    }

    pub fn resolved_def(&self) -> DefinitionId {
        self.as_identifier()
            .unwrap_or_else(|| panic!("Symbol should be an Identifier or Call but was {}", self))
            .definition
            .expect("Symbol should be resolved")
    }

    pub fn as_identifier(&self) -> Option<&Identifier> {
        match self {
            Symbol::Identifier(identifier) => Some(identifier),
            Symbol::Call { name, .. } => Some(name),
            Symbol::Labeled { symbol, .. }
            | Symbol::Binding { symbol, .. }
            | Symbol::Restricted { symbol, .. }
            | Symbol::Exclude { symbol, .. } => symbol.as_identifier(),
            Symbol::Literal(_)
            | Symbol::Group(_)
            | Symbol::Opt(_)
            | Symbol::Alt(_)
            | Symbol::Star(_, _)
            | Symbol::Plus(_, _)
            | Symbol::Condition(_)
            | Symbol::Return(_) => None,
        }
    }

    /// The inner `Call`'s arguments, reached by unwrapping any `Labeled`,
    /// `Binding`, or restriction wrapper. `&[]` if the inner symbol is a bare
    /// `Identifier`.
    pub fn call_arguments(&self) -> &[Expr] {
        match self {
            Symbol::Call { arguments, .. } => arguments,
            Symbol::Labeled { symbol, .. }
            | Symbol::Binding { symbol, .. }
            | Symbol::Restricted { symbol, .. }
            | Symbol::Exclude { symbol, .. } => symbol.call_arguments(),
            Symbol::Identifier(_)
            | Symbol::Literal(_)
            | Symbol::Group(_)
            | Symbol::Opt(_)
            | Symbol::Alt(_)
            | Symbol::Star(_, _)
            | Symbol::Plus(_, _)
            | Symbol::Condition(_)
            | Symbol::Return(_) => &[],
        }
    }

    /// The call's binding pattern, after unwrapping labels and restrictions.
    pub fn binding_pattern(&self) -> Option<&BindingPattern> {
        match self {
            Symbol::Binding { pattern, .. } => Some(pattern),
            Symbol::Labeled { symbol, .. }
            | Symbol::Restricted { symbol, .. }
            | Symbol::Exclude { symbol, .. } => symbol.binding_pattern(),
            Symbol::Identifier(_)
            | Symbol::Call { .. }
            | Symbol::Literal(_)
            | Symbol::Group(_)
            | Symbol::Opt(_)
            | Symbol::Alt(_)
            | Symbol::Star(_, _)
            | Symbol::Plus(_, _)
            | Symbol::Condition(_)
            | Symbol::Return(_) => None,
        }
    }

    /// The restrictions attached to this symbol reference. A `Restricted`
    /// node can sit inside a `Labeled`, `Binding`, or `Exclude` wrapper, so
    /// the lookup unwraps those wrappers.
    pub fn restrictions(&self) -> &Restrictions {
        static NONE: Restrictions = Restrictions {
            precede: Vec::new(),
            excepts: Vec::new(),
            required: Vec::new(),
            follow: Vec::new(),
            layout_aware_follow: Vec::new(),
        };
        match self {
            Symbol::Restricted { restrictions, .. } => restrictions,
            Symbol::Labeled { symbol, .. }
            | Symbol::Binding { symbol, .. }
            | Symbol::Exclude { symbol, .. } => symbol.restrictions(),
            Symbol::Identifier(_)
            | Symbol::Literal(_)
            | Symbol::Group(_)
            | Symbol::Opt(_)
            | Symbol::Alt(_)
            | Symbol::Star(_, _)
            | Symbol::Plus(_, _)
            | Symbol::Call { .. }
            | Symbol::Condition(_)
            | Symbol::Return(_) => &NONE,
        }
    }

    /// True if a `\`, `!>>`, `!>>>`, or `!<<` restriction applies to this
    /// symbol, at any depth in the wrapper chain.
    pub fn has_restriction(&self) -> bool {
        !self.restrictions().is_empty()
    }

    /// Returns the display name of the symbol. Slot names in traces and error
    /// messages show a symbol by this name.
    pub fn display_name(&self, grammar: &Grammar) -> String {
        self.render(&|identifier| grammar.definition(identifier.resolve()).display_name())
    }

    /// Returns the text of the symbol, with each reference printed as `name`
    /// returns it.
    fn render(&self, name: &dyn Fn(&Identifier) -> String) -> String {
        match self {
            Symbol::Labeled { label, symbol } => format!("{label}:{}", symbol.render(name)),
            Symbol::Identifier(identifier) => name(identifier),
            Symbol::Literal(literal) => literal.to_string(),
            Symbol::Group(symbols) => {
                format!("({})", symbols.iter().map(|s| s.render(name)).join(" "))
            }
            Symbol::Opt(symbol) => format!("{}?", symbol.render(name)),
            // A Group symbol inside an Alt is a sequence and renders without
            // its own parentheses: (A B | C) rather than ((A B) | C). The
            // two variations are equivalent from the parsing perspective,
            // and the rendering uses the shorter one.
            Symbol::Alt(symbols) => {
                let rendered = symbols
                    .iter()
                    .map(|symbol| match symbol {
                        Symbol::Group(seq) => seq.iter().map(|s| s.render(name)).join(" "),
                        single => single.render(name),
                    })
                    .join(" | ");
                format!("({rendered})")
            }
            Symbol::Star(symbol, sep) => match sep {
                Some(sep) => format!("{{{} {}}}*", symbol.render(name), sep.render(name)),
                None => format!("{}*", symbol.render(name)),
            },
            Symbol::Plus(symbol, sep) => match sep {
                Some(sep) => format!("{{{} {}}}+", symbol.render(name), sep.render(name)),
                None => format!("{}+", symbol.render(name)),
            },
            Symbol::Call {
                name: callee,
                arguments,
            } => format!("{}({})", name(callee), arguments.iter().join(", ")),
            Symbol::Restricted {
                symbol,
                restrictions,
            } => {
                let (before, after) = display_restrictions(restrictions, name);
                format!("{before}{}{after}", symbol.render(name))
            }
            Symbol::Exclude { symbol, labels } => {
                let exclusions = labels.iter().map(|label| format!(" !{label}")).join("");
                format!("{}{exclusions}", symbol.render(name))
            }
            Symbol::Condition(expr) => format!("[{expr}]"),
            Symbol::Return(expr) => format!("return {expr}"),
            Symbol::Binding { pattern, symbol } => {
                format!("{pattern}={}", symbol.render(name))
            }
        }
    }
}

/// The textual representation of a symbol's restrictions, as a (before, after)
/// pair. Precede restrictions (`!<<`) go before the symbol. Except (`\`),
/// required match (`&`), and follow (`!>>` and `!>>>`) restrictions go after
/// the symbol, in that order. Within each restriction kind, the source order
/// is preserved. An operand that is a reference is printed as `name` returns
/// it.
fn display_restrictions(
    restrictions: &Restrictions,
    name: &dyn Fn(&Identifier) -> String,
) -> (String, String) {
    let operand = |operand: &RestrictionOperand| match operand {
        RestrictionOperand::Identifier(identifier) => name(identifier),
        RestrictionOperand::Literal(literal) => literal.to_string(),
    };
    let before = restrictions
        .precede
        .iter()
        .map(|p| format!("{} !<< ", operand(p)))
        .join("");
    let after = restrictions
        .excepts
        .iter()
        .map(|e| format!(" \\ {}", operand(e)))
        .chain(
            restrictions
                .required
                .iter()
                .map(|r| format!(" & {}", operand(r))),
        )
        .chain(
            restrictions
                .follow
                .iter()
                .map(|r| format!(" !>> {}", operand(r))),
        )
        .chain(
            restrictions
                .layout_aware_follow
                .iter()
                .map(|r| format!(" !>>> {}", operand(r))),
        )
        .join("");
    (before, after)
}

impl Display for Symbol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.render(&|identifier| identifier.name.clone()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DefinitionId(pub u16);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Identifier {
    pub name: String,
    pub definition: Option<DefinitionId>,
}

impl Identifier {
    pub fn resolve(&self) -> DefinitionId {
        self.definition
            .unwrap_or_else(|| panic!("unresolved identifier {}", self))
    }
}

impl Display for Identifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

/// A string literal of a grammar, such as `"else"` or `i"select"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Literal {
    text: String,
    ignore_case: bool,
}

impl Literal {
    /// Creates a literal that matches `text` exactly. It is written
    /// `s"text"`, or `"text"` in a grammar without `@IgnoreCase`.
    pub fn exact(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ignore_case: false,
        }
    }

    /// Creates a literal whose ASCII letters match in both cases. It is
    /// written `i"text"`, or `"text"` in a grammar with `@IgnoreCase`. The
    /// literal holds `text` in lowercase, so that `i"select"` and
    /// `i"SELECT"` are equal and refer to one terminal.
    pub fn ignore_case(text: &str) -> Self {
        Self {
            text: text.to_ascii_lowercase(),
            ignore_case: true,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn ignores_case(&self) -> bool {
        self.ignore_case
    }

    /// The terminal of the literal. Each literal in a syntax rule becomes a
    /// reference to this terminal. Its name is the literal as written, with
    /// special characters escaped: the name of the terminal of `"\n"` is the
    /// Rust string `"\"\\n\""`.
    pub fn terminal(&self) -> Terminal {
        let kind = if self.ignore_case {
            TerminalKind::IgnoreCaseLiteral
        } else {
            TerminalKind::Literal
        };
        Terminal {
            name: self.to_string(),
            kind,
        }
    }

    pub fn regex(&self) -> Regex {
        if self.ignore_case {
            Regex::ignore_case_literal(&self.text)
        } else {
            Regex::exact_literal(&self.text)
        }
    }
}

impl Display for Literal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let prefix = if self.ignore_case { "i" } else { "" };
        write!(f, "{prefix}\"{}\"", escape_literal(&self.text))
    }
}

/// The operand of a restriction in a syntax rule, such as `Else` in
/// `Statement !>>> Else` or `"+"` in `"+" !>> "+"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RestrictionOperand {
    Identifier(Identifier),
    Literal(Literal),
}

impl RestrictionOperand {
    /// The identifier of the operand. Panics on a literal, which
    /// `add_lexical_rules_for_literals` replaces with a reference to its
    /// terminal.
    pub fn identifier(&self) -> &Identifier {
        match self {
            RestrictionOperand::Identifier(identifier) => identifier,
            RestrictionOperand::Literal(literal) => {
                panic!("unexpected literal restriction operand {literal}")
            }
        }
    }
}

impl Display for RestrictionOperand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RestrictionOperand::Identifier(identifier) => write!(f, "{identifier}"),
            RestrictionOperand::Literal(literal) => write!(f, "{literal}"),
        }
    }
}

/// What a terminal is defined by.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TerminalKind {
    /// A lexical rule, such as `Identifier`.
    LexicalRule,
    /// A string literal in a syntax rule, such as `"else"`, or a character or
    /// string operand of a restriction in a lexical rule, such as `'+'` in
    /// `Name = [a-z]+ !>> '+'`.
    Literal,
    /// A string literal in a syntax rule whose ASCII letters match in both
    /// cases, such as `i"select"`.
    IgnoreCaseLiteral,
}

/// A terminal represents a lexical definition.
#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Terminal {
    pub name: String,
    pub kind: TerminalKind,
}

impl Terminal {
    /// The terminal of the lexical rule `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: TerminalKind::LexicalRule,
        }
    }

    pub fn is_literal(&self) -> bool {
        self.kind != TerminalKind::LexicalRule
    }

    /// The name of the terminal in error messages, traces, and
    /// `TokenKind::name`. It is the name of the terminal, except for the
    /// rule of a literal operand of `!>>>`, which is shown as the literal.
    /// The rule `"else"_kw_restriction` has the display name `"else"`.
    ///
    /// The display name is derived from the name for now. A rule of the
    /// grammar can have a name with this ending, but not with a quote before
    /// it, so only the rules that the keyword pass adds are shown
    /// differently. We will revisit this and store the display name in the
    /// terminal.
    pub fn display_name(&self) -> &str {
        match self.name.strip_suffix(Self::KEYWORD_OPERAND_SUFFIX) {
            Some(literal) if literal.ends_with('"') => literal,
            _ => &self.name,
        }
    }

    /// The ending of the name of the lexical rule that the keyword pass
    /// adds for a literal operand of `!>>>`, after the text of the literal.
    pub const KEYWORD_OPERAND_SUFFIX: &'static str = "_kw_restriction";
}

impl Display for Terminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

/// The `name` uniquely identifies the nonterminal in the grammar.
/// Origin tracks how the nonterminal is created, e.g., from EBNF to BNF conversion.
/// If origin is None, it's not a derived nonterminal
#[derive(Debug, Clone)]
pub struct Nonterminal {
    pub name: String,
    pub origin: Option<Symbol>,
    pub parameters: Vec<Parameter>,
}

#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    pub ty: ParamType,
}

impl Display for Parameter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name, self.ty)
    }
}

#[derive(Debug, Clone)]
pub enum ParamType {
    I32,
}

impl Display for ParamType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParamType::I32 => write!(f, "i32"),
        }
    }
}

impl ToTokens for ParamType {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        let quote = match self {
            ParamType::I32 => quote! { i32 },
        };
        tokens.extend(quote);
    }
}

impl Nonterminal {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            origin: None,
            parameters: vec![],
        }
    }

    pub fn with_params(name: impl Into<String>, parameters: Vec<Parameter>) -> Self {
        Self {
            name: name.into(),
            origin: None,
            parameters,
        }
    }

    pub fn with_origin(name: impl Into<String>, origin: Symbol) -> Self {
        Self {
            name: name.into(),
            origin: Some(origin),
            parameters: vec![],
        }
    }

    /// Returns true if the nonterminal was generated when converting from an EBNF Plus.
    pub fn is_plus(&self) -> bool {
        match &self.origin {
            Some(s) => matches!(s, Symbol::Plus(_, _)),
            None => false,
        }
    }

    /// Returns true if the nonterminal was generated when converting from an EBNF Star.
    pub fn is_star(&self) -> bool {
        match &self.origin {
            Some(s) => matches!(s, Symbol::Star(_, _)),
            None => false,
        }
    }

    /// Returns true if the nonterminal was generated when converting from an EBNF Group.
    pub fn is_group(&self) -> bool {
        match &self.origin {
            Some(s) => matches!(s, Symbol::Group(_)),
            None => false,
        }
    }

    /// The name shown to users, such as the parse tree label. A nonterminal
    /// the grammar defines shows its name. A derived nonterminal shows the
    /// symbol it was derived from, without its restrictions. For
    /// `S = A (B | C)+`, the derived `Plus_0` shows `(B | C)+`, and for
    /// `S = ("else" !>> X B)?`, the derived `Opt_0` shows `("else" B)?`.
    pub fn display_name(&self) -> String {
        match &self.origin {
            Some(symbol) => without_restrictions(symbol.clone()).to_string(),
            None => self.name.clone(),
        }
    }

    /// Returns true if the nonterminal was generated from an EBNF operator (Plus, Star, Opt, Group, Alt).
    pub fn is_ebnf(&self) -> bool {
        matches!(
            &self.origin,
            Some(
                Symbol::Plus(_, _)
                    | Symbol::Star(_, _)
                    | Symbol::Opt(_)
                    | Symbol::Group(_)
                    | Symbol::Alt(_)
            )
        )
    }

    /// Returns true if the nonterminal is derived, e.g., from the EBNF to BNF conversion.
    pub fn is_derived(&self) -> bool {
        self.origin.is_some()
    }
}

impl hash::Hash for Nonterminal {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.hash(state);
    }
}

impl PartialEq for Nonterminal {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Nonterminal {}

impl Display for Nonterminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.parameters.is_empty() {
            write!(f, "{}", self.name)
        } else {
            write!(f, "{}({})", self.name, self.parameters.iter().join(", "))
        }
    }
}

#[derive(Debug, Clone)]
pub struct Opt {
    symbol: Symbol,
}

impl Display for Opt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}?", self.symbol)
    }
}

/// Returns `symbol` with every restriction removed, at any depth.
fn without_restrictions(symbol: Symbol) -> Symbol {
    transform_symbol(symbol, &mut |symbol| match symbol {
        Symbol::Restricted { symbol, .. } => *symbol,
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bind, except, exclude, follow, group, id, labeled, opt, precede, restriction_ids};

    /// The rule that the keyword pass adds for a literal operand of `!>>>`
    /// is shown as the literal. `Foo_kw_restriction` is a rule of the
    /// grammar, which does not have a quote before the ending.
    #[test]
    fn display_name_of_a_terminal() {
        let display_name = |name: &str| Terminal::new(name).display_name().to_string();
        assert_eq!(display_name("\"else\"_kw_restriction"), "\"else\"");
        assert_eq!(display_name("i\"else\"_kw_restriction"), "i\"else\"");
        assert_eq!(display_name("Foo_kw_restriction"), "Foo_kw_restriction");
        assert_eq!(display_name("Identifier"), "Identifier");
        assert_eq!(Literal::exact("else").terminal().display_name(), "\"else\"");
    }

    #[test]
    fn a_literal_terminal_has_the_name_of_the_literal() {
        let terminal = Literal::exact("else").terminal();
        assert_eq!(terminal.name, "\"else\"");
        assert_eq!(terminal.kind, TerminalKind::Literal);
        assert!(terminal.is_literal());

        let terminal = Literal::ignore_case("select").terminal();
        assert_eq!(terminal.name, "i\"select\"");
        assert_eq!(terminal.kind, TerminalKind::IgnoreCaseLiteral);
        assert!(terminal.is_literal());

        assert_eq!(Literal::exact("\n").terminal().name, "\"\\n\"");
        assert!(!Terminal::new("Identifier").is_literal());
    }

    #[test]
    fn an_ignore_case_literal_is_in_lowercase() {
        let literal = Literal::ignore_case("SeLect_1");
        assert_eq!(literal, Literal::ignore_case("select_1"));
        assert_eq!(literal.to_string(), "i\"select_1\"");
        assert_ne!(literal, Literal::exact("select_1"));
    }

    #[test]
    fn test_display_name_leaves_out_restrictions() {
        let keyword = Symbol::restricted(
            id!("\"else\""),
            Restrictions {
                precede: restriction_ids!("[a-z]"),
                follow: restriction_ids!("X", "[a-z]"),
                ..Default::default()
            },
        );
        let origin = opt!(group!(keyword, id!("B")));
        let nonterminal = Nonterminal::with_origin("Opt_0", origin);
        assert_eq!(nonterminal.display_name(), "(\"else\" B)?");
    }

    fn names(operands: &[RestrictionOperand]) -> Vec<&str> {
        operands
            .iter()
            .map(|operand| operand.identifier().name.as_str())
            .collect()
    }

    /// `Display` and `display_name` differ only in how a reference is
    /// printed. `S = A+ !>> "x" B` refers to the derived nonterminal of
    /// `A+`, which `Display` prints by its name and `display_name` by its
    /// origin. `E` has two precedence levels, so its rules have calls and
    /// bindings after the desugaring. They refer to no derived nonterminal,
    /// and the two print every symbol of `E` the same.
    #[test]
    fn test_display_name_differs_from_display_only_in_references() {
        let source = r#"
            grammar G
            @NoLayout S = A+ !>> "x" B
            @NoLayout A = "a"
            @NoLayout B = "b"
            @NoLayout E = E "*" E > E "+" E | "n"
        "#;
        let grammar: Grammar = crate::iggy::parse_grammar(source)
            .unwrap()
            .try_into()
            .unwrap();
        let plus = grammar
            .nonterminals()
            .find(|nonterminal| matches!(nonterminal.origin, Some(Symbol::Plus(..))))
            .unwrap();
        let s = &grammar.alternatives(grammar.nonterminal("S").unwrap())[0];
        assert_eq!(s.symbols[0].to_string(), format!("{} !>> \"x\"", plus.name));
        assert_eq!(s.symbols[0].display_name(&grammar), "A+ !>> \"x\"");

        let e = grammar.nonterminal("E").unwrap();
        let symbols: Vec<_> = grammar
            .alternatives(e)
            .iter()
            .flat_map(|alternative| &alternative.symbols)
            .collect();
        assert!(symbols.iter().any(|s| matches!(s, Symbol::Call { .. })));
        assert!(symbols.iter().any(|s| matches!(s, Symbol::Binding { .. })));
        for symbol in symbols {
            assert_eq!(symbol.display_name(&grammar), symbol.to_string());
        }
    }

    #[test]
    fn test_bare_identifier_has_no_restrictions() {
        let symbol = id!("A");
        assert!(symbol.restrictions().is_empty());
        assert!(!symbol.has_restriction());
    }

    #[test]
    fn test_empty_restrictions_add_no_node() {
        assert_eq!(
            Symbol::restricted(id!("A"), Restrictions::default()),
            id!("A")
        );
    }

    #[test]
    fn test_label_over_follow_restriction() {
        let symbol = labeled!("x", follow!(id!("A"), "B"));
        let restrictions = symbol.restrictions();
        assert_eq!(names(&restrictions.follow), ["B"]);
        assert!(restrictions.excepts.is_empty());
        assert!(restrictions.has_post_conditions());
        assert!(symbol.has_restriction());
    }

    #[test]
    fn test_precede_alone_is_no_post_condition() {
        let symbol = precede!(id!("A"), "X");
        let restrictions = symbol.restrictions();
        assert!(!restrictions.has_post_conditions());
        assert!(!restrictions.is_empty());
    }

    #[test]
    fn test_layout_aware_and_plain_follow_are_kept_separate() {
        let symbol = Symbol::restricted(
            id!("X"),
            Restrictions {
                follow: restriction_ids!("B"),
                layout_aware_follow: restriction_ids!("A"),
                ..Default::default()
            },
        );
        let restrictions = symbol.restrictions();
        assert_eq!(names(&restrictions.layout_aware_follow), ["A"]);
        assert_eq!(names(&restrictions.follow), ["B"]);
    }

    #[test]
    fn test_binding_and_exclude_are_looked_through() {
        let symbol = bind!("n", exclude!(except!(id!("A"), "Kw"), "lbl"));
        let restrictions = symbol.restrictions();
        assert_eq!(names(&restrictions.excepts), ["Kw"]);
        assert!(symbol.has_restriction());
    }

    #[test]
    fn test_display_orders_the_restriction_kinds() {
        let symbol = Symbol::restricted(
            id!("Id"),
            Restrictions {
                precede: restriction_ids!("Digit"),
                excepts: restriction_ids!("Kw"),
                required: restriction_ids!("Lower"),
                follow: restriction_ids!("Eq"),
                layout_aware_follow: restriction_ids!("Else"),
            },
        );
        assert_eq!(
            symbol.to_string(),
            "Digit !<< Id \\ Kw & Lower !>> Eq !>>> Else"
        );
    }
}

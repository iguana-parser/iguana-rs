//! The highlighting rules of Iggy (`iguana_runtime::highlight`). The
//! generated `lib.rs` declares this file as the module `highlighting`.

use iguana_runtime::{
    highlight::{Highlight, HighlightGroup, backslash_escapes},
    input::{Input, Span},
};

use crate::parse_tree::{ParseTree, PostCondition, Symbol, Token, TokenKind};

/// The highlight groups of Iggy. The rules in this file use all of them
/// except three, which need name resolution. The language server assigns
/// those in a second pass: it highlights the name of a syntax rule as
/// `RuleSyntax`, the name of a lexical rule as `RuleLexical`, and a name that
/// does not resolve as `Unresolved`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Keyword,
    Operator,
    Comment,
    Decorator,
    String,
    StringEscape,
    Regexp,
    RegexpEscape,
    Label,
    Property,
    Rule,
    RuleSyntax,
    RuleLexical,
    Unresolved,
}

impl HighlightGroup for Group {
    fn name(self) -> &'static str {
        match self {
            Group::Keyword => "keyword",
            Group::Operator => "operator",
            Group::Comment => "comment",
            Group::Decorator => "decorator",
            Group::String => "string",
            Group::StringEscape => "string.escape",
            Group::Regexp => "regexp",
            Group::RegexpEscape => "regexp.escape",
            Group::Label => "label",
            Group::Property => "property",
            Group::Rule => "rule",
            Group::RuleSyntax => "rule.syntax",
            Group::RuleLexical => "rule.lexical",
            Group::Unresolved => "unresolved",
        }
    }
}

impl Group {
    pub const ALL: [Group; 14] = [
        Group::Keyword,
        Group::Operator,
        Group::Comment,
        Group::Decorator,
        Group::String,
        Group::StringEscape,
        Group::Regexp,
        Group::RegexpEscape,
        Group::Label,
        Group::Property,
        Group::Rule,
        Group::RuleSyntax,
        Group::RuleLexical,
        Group::Unresolved,
    ];
}

/// Pushes the highlights of `token` from its terminal alone, for
/// `lexical_highlight` and for each token in `rules`.
///
/// A token kind is the id of its terminal. The test
/// `the_token_kinds_are_the_terminals_of_the_rules` checks their names.
pub fn token_rules(token: Token, input: &Input, highlights: &mut Vec<Highlight<Group>>) {
    match token.kind {
        // "grammar", "left", "right", "none"
        TokenKind::T12 | TokenKind::T23 | TokenKind::T24 | TokenKind::T25 => {
            push(highlights, token, Group::Keyword)
        }
        // "=", ">", "|", "!<<", "\\", "!>>", "(", ")", "{", "}", "*", "+", "?", ":",
        // "&", "!>>>", "!", "[", "]", "-"
        TokenKind::T13
        | TokenKind::T14
        | TokenKind::T19
        | TokenKind::T20
        | TokenKind::T21
        | TokenKind::T22
        | TokenKind::T26
        | TokenKind::T27
        | TokenKind::T28
        | TokenKind::T29
        | TokenKind::T30
        | TokenKind::T31
        | TokenKind::T32
        | TokenKind::T33
        | TokenKind::T34
        | TokenKind::T35
        | TokenKind::T36
        | TokenKind::T39
        | TokenKind::T40
        | TokenKind::T41 => push(highlights, token, Group::Operator),
        // "@IgnoreCase", "@NoLayout", "@Layout", "@Identifier", "@Regex"
        TokenKind::T11 | TokenKind::T15 | TokenKind::T16 | TokenKind::T17 | TokenKind::T18 => {
            push(highlights, token, Group::Decorator)
        }
        // Identifier
        TokenKind::T2 => push(highlights, token, Group::Rule),
        // String, Char
        TokenKind::T3 | TokenKind::T4 => {
            let span = token.span();
            highlights.push(Highlight::new(span, Group::String));
            for escape in escapes(span, input.chars(span)) {
                highlights.push(Highlight::new(escape, Group::StringEscape));
            }
        }
        // "i" and "s", the prefixes of an `IgnoreCaseString` such as
        // `i"select"` and of an `ExactString` such as `s"0x"`
        TokenKind::T37 | TokenKind::T38 => push(highlights, token, Group::String),
        // Label
        TokenKind::T7 => push(highlights, token, Group::Label),
        // LineComment
        TokenKind::T10 => push(highlights, token, Group::Comment),
        _ => {}
    }
}

/// Pushes the highlights of `node` of a parse tree.
pub fn rules(node: ParseTree<'_>, input: &Input, highlights: &mut Vec<Highlight<Group>>) {
    match node {
        ParseTree::Token(token) => {
            token_rules(token, input, highlights);
            // RangeChar, a character of a character class, such as `a` in
            // `[a-z]`. Only the tree colors it, because it matches almost any
            // character and the scan would color stray characters.
            if let TokenKind::T6 = token.kind {
                push(highlights, token, range_char_group(token, input));
            }
        }
        // The field in `lhs:Expr`. The symbol's rule runs after the name's,
        // and overrides `Rule`.
        ParseTree::Symbol(Symbol::Labeled { label, .. }) => {
            push(highlights, *label, Group::Property)
        }
        // The label in the exclusion `Expr!Add`.
        ParseTree::PostCondition(PostCondition::Exclude { identifier, .. }) => {
            push(highlights, *identifier, Group::Label)
        }
        _ => {}
    }
}

/// The spans of the escapes in `text`, the characters at `span` of a `String`
/// or a `Char` token. An escape is a backslash and the character after it
/// (`backslash_escapes`), except that `\u{...}`, such as `\u{3C0}`, is one
/// escape up to its `}`.
fn escapes(span: Span, text: &[char]) -> Vec<Span> {
    let mut escapes = backslash_escapes(span, text);
    for escape in &mut escapes {
        let start = (escape.left_extent - span.left_extent) as usize;
        if text[start + 1..].starts_with(&['u', '{'])
            && let Some(close) = text[start..].iter().position(|&c| c == '}')
        {
            escape.right_extent = escape.left_extent + close as u32 + 1;
        }
    }
    escapes
}

fn push(highlights: &mut Vec<Highlight<Group>>, token: Token, group: Group) {
    highlights.push(Highlight::new(token.span(), group));
}

/// A `RangeChar` is one character or one escape, so a token that starts with a
/// backslash is an escape. The escape has a group of its own, because some
/// editor themes color an escape of a regular expression differently from an
/// escape of a string.
fn range_char_group(token: Token, input: &Input) -> Group {
    if input.chars(token.span()).first() == Some(&'\\') {
        Group::RegexpEscape
    } else {
        Group::Regexp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_kinds_are_the_terminals_of_the_rules() {
        let names = [
            (TokenKind::T2, "Identifier"),
            (TokenKind::T3, "String"),
            (TokenKind::T4, "Char"),
            (TokenKind::T6, "RangeChar"),
            (TokenKind::T7, "Label"),
            (TokenKind::T10, "LineComment"),
            (TokenKind::T11, r#""@IgnoreCase""#),
            (TokenKind::T12, r#""grammar""#),
            (TokenKind::T13, r#""=""#),
            (TokenKind::T14, r#"">""#),
            (TokenKind::T15, r#""@NoLayout""#),
            (TokenKind::T16, r#""@Layout""#),
            (TokenKind::T17, r#""@Identifier""#),
            (TokenKind::T18, r#""@Regex""#),
            (TokenKind::T19, r#""|""#),
            (TokenKind::T20, r#""!<<""#),
            (TokenKind::T21, r#""\\""#),
            (TokenKind::T22, r#""!>>""#),
            (TokenKind::T23, r#""left""#),
            (TokenKind::T24, r#""right""#),
            (TokenKind::T25, r#""none""#),
            (TokenKind::T26, r#""(""#),
            (TokenKind::T27, r#"")""#),
            (TokenKind::T28, r#""{""#),
            (TokenKind::T29, r#""}""#),
            (TokenKind::T30, r#""*""#),
            (TokenKind::T31, r#""+""#),
            (TokenKind::T32, r#""?""#),
            (TokenKind::T33, r#"":""#),
            (TokenKind::T34, r#""&""#),
            (TokenKind::T35, r#""!>>>""#),
            (TokenKind::T36, r#""!""#),
            (TokenKind::T37, r#""i""#),
            (TokenKind::T38, r#""s""#),
            (TokenKind::T39, r#""[""#),
            (TokenKind::T40, r#""]""#),
            (TokenKind::T41, r#""-""#),
        ];
        for (kind, name) in names {
            assert_eq!(kind.name(), name);
        }
    }

    // `ALL` lists each group once, at the position of its arm here. The match
    // has no wildcard, so a new group does not compile until it has an arm,
    // but the test does not check that `ALL` lists it.
    #[test]
    fn all_lists_each_group_once() {
        let position = |group| match group {
            Group::Keyword => 0,
            Group::Operator => 1,
            Group::Comment => 2,
            Group::Decorator => 3,
            Group::String => 4,
            Group::StringEscape => 5,
            Group::Regexp => 6,
            Group::RegexpEscape => 7,
            Group::Label => 8,
            Group::Property => 9,
            Group::Rule => 10,
            Group::RuleSyntax => 11,
            Group::RuleLexical => 12,
            Group::Unresolved => 13,
        };
        for (index, &group) in Group::ALL.iter().enumerate() {
            assert_eq!(position(group), index, "{group:?}");
        }
    }
}

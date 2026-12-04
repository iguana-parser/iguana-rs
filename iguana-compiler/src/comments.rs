// Helpers for locating comments in iggy's `Layout` parse-tree nodes, which
// hold the whitespace and comments between tokens.

use iggy::parse_tree::{Grammar, Layout, ParseTree, Start, Token};
use iguana_runtime::{input::Input, parse_tree::ParseTreeNode};

/// The comments of a grammar, in the order of the source.
pub fn all_comments(tree: &Start<&Grammar<'_>, &Layout<'_>>) -> Vec<Token> {
    let mut comments: Vec<Token> = tree.before.line_comments().collect();
    collect_comments(tree.node.as_parse_tree(), &mut comments);
    comments.extend(tree.after.line_comments());
    comments.sort_by_key(|comment| comment.span().left_extent);
    comments
}

fn collect_comments<'a>(tree: ParseTree<'a>, comments: &mut Vec<Token>) {
    match tree {
        ParseTree::Layout(layout) => comments.extend(layout.line_comments()),
        _ => {
            for child in tree.children() {
                collect_comments(child, comments);
            }
        }
    }
}

/// True if `a` and `b` (input byte indices) lie on the same line.
pub fn is_same_line(input: &Input, a: u32, b: u32) -> bool {
    let (la, _) = input.line_column(a);
    let (lb, _) = input.line_column(b);
    la == lb
}

/// Return the comment in `layout` that sits on the same line as `prev_end`,
/// if any. Used to attach a trailing `// ...` to the preceding token.
pub fn trailing_comment(layout: &Layout, input: &Input, prev_end: u32) -> Option<Token> {
    layout
        .line_comments()
        .next()
        .filter(|c| is_same_line(input, c.span().left_extent, prev_end))
}

/// Return the consecutive comments at the end of `layout` whose last line
/// sits immediately above `next_start` (no blank line in between). These are
/// the "doc comments" that belong to the next construct.
///
/// Returns the leading-block as a `Vec` (in source order). Empty if there is
/// no eligible block.
pub fn leading_comments(layout: &Layout, input: &Input, next_start: u32) -> Vec<Token> {
    let comments: Vec<Token> = layout.line_comments().collect();
    if comments.is_empty() {
        return Vec::new();
    }

    // Walk backwards from the end, accepting each comment whose line is
    // exactly one less than the next eligible line. Start with `next_start`'s
    // line; each accepted comment shifts the expected line up by one.
    let mut block: Vec<Token> = Vec::new();
    let (mut expected_line, _) = input.line_column(next_start);
    for c in comments.iter().rev() {
        let (cl, _) = input.line_column(c.span().left_extent);
        if cl + 1 == expected_line {
            block.push(*c);
            expected_line = cl;
        } else {
            break;
        }
    }
    block.reverse();
    block
}

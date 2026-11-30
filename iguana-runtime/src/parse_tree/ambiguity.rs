//! The ambiguities of a parse tree (`ParseTreeNode::ambiguities`).

use rustc_hash::FxHashSet;

use super::{NodeKind, ParseTreeNode, TreeVisitor, Visit, resolve_cycle, walk};
use crate::input::Span;

pub(super) fn ambiguities<N: ParseTreeNode>(root: N) -> Vec<Span> {
    let mut collector = AmbiguityCollector {
        spans: Vec::new(),
        visited: FxHashSet::default(),
    };
    walk(resolve_cycle(root), &mut collector);
    collector.spans
}

struct AmbiguityCollector {
    spans: Vec<Span>,
    visited: FxHashSet<usize>,
}

impl<N: ParseTreeNode> TreeVisitor<N> for AmbiguityCollector {
    fn enter(&mut self, node: N) -> Visit {
        if let Some(id) = node.node_id()
            && !self.visited.insert(id)
        {
            return Visit::Skip;
        }
        if node.kind() != NodeKind::Amb {
            return Visit::Children;
        }
        self.spans.push(node.span());
        // The Amb nodes under an Amb node are not reported.
        Visit::Skip
    }

    fn children(&self, node: N) -> Vec<N> {
        node.children().into_iter().map(resolve_cycle).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::tests::{amb, leaf, nonterminal},
        *,
    };

    #[test]
    fn reports_the_outermost_amb_nodes() {
        let x = [leaf("x", usize::MAX)];
        let inner_alternatives = [nonterminal("C", 1, &x), nonterminal("C", 2, &x)];
        let inner = [amb(3, &inner_alternatives)];
        let alternatives = [nonterminal("B", 4, &inner), nonterminal("B", 5, &x)];
        let kids = [amb(6, &alternatives), leaf("y", usize::MAX)];
        let root = nonterminal("S", 0, &kids);
        // The Amb node with id 6, and not the one with id 3 under it.
        assert_eq!(root.ambiguities(), [Span::new(0, 0)]);
        assert_eq!(leaf("y", usize::MAX).ambiguities(), []);
    }
}

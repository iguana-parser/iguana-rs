//! The rendering of a parse tree as an s-expression
//! (`ParseTreeNode::to_sexpr_with`).

use std::fmt::Write;

use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    DisplayOptions, ParseTreeNode, TreeVisitor, Visit, display_children, display_root, walk,
};

pub(super) fn to_sexpr_with<N: ParseTreeNode>(
    root: N,
    layout_name: Option<&str>,
    options: DisplayOptions,
) -> String {
    let root = display_root(root, layout_name, options);

    let mut counter = IndegreeCounter {
        layout_name,
        options,
        indegree: FxHashMap::default(),
        visited: FxHashSet::default(),
    };
    walk(root, &mut counter);

    let mut printer = SexprPrinter {
        layout_name,
        options,
        indegree: counter.indegree,
        labels: FxHashMap::default(),
        next_label: 1,
        out: String::new(),
        indent: 0,
        wrote_root: false,
    };
    walk(root, &mut printer);
    printer.out.push('\n');
    printer.out
}

struct IndegreeCounter<'n> {
    layout_name: Option<&'n str>,
    options: DisplayOptions,
    indegree: FxHashMap<usize, u32>,
    visited: FxHashSet<usize>,
}

impl<N: ParseTreeNode> TreeVisitor<N> for IndegreeCounter<'_> {
    fn enter(&mut self, node: N) -> Visit {
        if let Some(id) = node.node_id() {
            *self.indegree.entry(id).or_insert(0) += 1;
            // Count every parent's reference, but expand the subtree only once.
            if !self.visited.insert(id) {
                return Visit::Skip;
            }
        }
        Visit::Children
    }

    fn children(&self, node: N) -> Vec<N> {
        display_children(node, self.layout_name, self.options)
    }
}

struct SexprPrinter<'n> {
    layout_name: Option<&'n str>,
    options: DisplayOptions,
    indegree: FxHashMap<usize, u32>,
    labels: FxHashMap<usize, u32>,
    next_label: u32,
    out: String,
    indent: usize,
    wrote_root: bool,
}

impl SexprPrinter<'_> {
    /// Writes a `#N#` back-reference (returning `true`) for a shared node already
    /// seen, or a `#N=` label prefix (returning `false`) the first time a shared
    /// node is written. An unshared node writes nothing and returns `false`.
    fn write_label<N: ParseTreeNode>(&mut self, node: N) -> bool {
        if let Some(id) = node.node_id() {
            if self.indegree.get(&id).copied().unwrap_or(0) > 1 {
                if let Some(&label) = self.labels.get(&id) {
                    let _ = write!(self.out, "#{label}#");
                    return true;
                }
                let label = self.next_label;
                self.next_label += 1;
                self.labels.insert(id, label);
                let _ = write!(self.out, "#{label}=");
            }
        }
        false
    }
}

impl<N: ParseTreeNode> TreeVisitor<N> for SexprPrinter<'_> {
    fn enter(&mut self, node: N) -> Visit {
        // Every node but the root sits on its own indented line. Leaf and
        // one-line nodes are written by their parent, so a node reaches here
        // only as the root or a block child.
        if self.wrote_root {
            let _ = write!(self.out, "\n{:indent$}", "", indent = self.indent);
        } else {
            self.wrote_root = true;
        }
        if self.write_label(node) {
            return Visit::Skip;
        }
        let children = display_children(node, self.layout_name, self.options);
        if children.is_empty() {
            let _ = write!(self.out, "{}", node.display_name());
            Visit::Skip
        } else if children
            .iter()
            .all(|c| display_children(*c, self.layout_name, self.options).is_empty())
        {
            // Every child is a leaf, so the node fits on one line.
            let _ = write!(self.out, "({}", node.display_name());
            for child in children {
                let _ = write!(self.out, " ");
                if !self.write_label(child) {
                    let _ = write!(self.out, "{}", child.display_name());
                }
            }
            let _ = write!(self.out, ")");
            Visit::Skip
        } else {
            let _ = write!(self.out, "({}", node.display_name());
            self.indent += 2;
            Visit::Children
        }
    }

    fn exit(&mut self, _node: N) {
        self.indent -= 2;
        let _ = write!(self.out, ")");
    }

    fn children(&self, node: N) -> Vec<N> {
        display_children(node, self.layout_name, self.options)
    }
}

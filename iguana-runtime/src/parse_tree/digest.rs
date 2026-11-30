//! The digest of a parse tree (`ParseTreeNode::digest`).

use rustc_hash::FxHashMap;

use super::{
    DisplayOptions, ParseTreeNode, TreeVisitor, Visit, display_children, display_root, walk,
};

/// The 64-bit FNV offset basis, the value FNV-1a starts from.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// The 64-bit FNV prime, 2^40 + 2^8 + 0xb3.
const FNV_PRIME: u64 = 0x100_0000_01b3;

/// Continues the FNV-1a hash `hash` with `bytes`.
pub(super) fn fnv1a(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, byte| {
        (hash ^ *byte as u64).wrapping_mul(FNV_PRIME)
    })
}

pub(super) fn digest<N: ParseTreeNode>(root: N) -> u64 {
    let root = display_root(root, None, DisplayOptions::default());
    let mut digest = TreeDigest {
        hash: FNV_OFFSET_BASIS,
        node_ids: FxHashMap::default(),
        next_id: 0,
    };
    walk(root, &mut digest);
    digest.hash
}

/// Folds a tree into a digest.
struct TreeDigest {
    /// The hash value: FNV-1a over the name and the span of every node in
    /// the tree. Because the constants in FNV-1a are fixed and the numbers
    /// are written as little-endian bytes, the same tree produces the same
    /// hash in every build. This makes it possible to compare parse trees
    /// across any machine.
    hash: u64,
    /// A map that associates a node's id (`node_id()`, a pointer value in a
    /// generated parser) to an incremented id to uniquely identify the node.
    /// This map is also used to avoid visiting a node for a second time.
    node_ids: FxHashMap<usize, u32>,
    /// The calculated id for the next node. This is used instead of the `node_id`
    /// so that the digests are repeatable between runs.
    next_id: u32,
}

impl TreeDigest {
    fn write(&mut self, bytes: &[u8]) {
        self.hash = fnv1a(self.hash, bytes);
    }
}

impl<N: ParseTreeNode> TreeVisitor<N> for TreeDigest {
    fn enter(&mut self, node: N) -> Visit {
        if let Some(key) = node.node_id() {
            if let Some(id) = self.node_ids.get(&key).copied() {
                // A second parent of a shared node, or a cycle back to it.
                self.write(b"#");
                self.write(&id.to_le_bytes());
                return Visit::Skip;
            }
            self.node_ids.insert(key, self.next_id);
        }
        // Counted for every node, not only for the ones with an identity.
        // This allows creating distinguishable digests when there are
        // ambiguities or cycles, and nodes are shared in the tree.
        // Numbering only the nodes with an identity gives the same id to the
        // first sharable node of two trees that share different nodes, which
        // then cannot be told apart. See the test case
        // `digest_separates_trees_that_share_different_nodes`.
        self.next_id += 1;
        // The write format is as follows:
        // ( name_length name_bytes left_extent right_extent children )
        // The length allows the name to hold any characters, including '('
        // and ')'. The parens maintain the shape of the tree. Without them,
        // we cannot distinguish between a child and a sibling node, and as a
        // result, two different trees can give the same digest.
        self.write(b"(");
        let name = node.display_name().as_bytes();
        self.write(&(name.len() as u32).to_le_bytes());
        self.write(name);
        let span = node.span();
        self.write(&span.left_extent.to_le_bytes());
        self.write(&span.right_extent.to_le_bytes());
        Visit::Children
    }

    // Without a marker for the end of a node, a child and a sibling would fold
    // in the same bytes: (A (B (C))) would match (A (B) (C)).
    fn exit(&mut self, _node: N) {
        self.write(b")");
    }

    fn children(&self, node: N) -> Vec<N> {
        display_children(node, None, DisplayOptions::default())
    }
}

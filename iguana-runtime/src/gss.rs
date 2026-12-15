use std::slice;

use crate::{
    arena::{Arena, ArenaVec},
    ids::{EnvId, GssNodeId, NonterminalId, SPPFNodeId, SlotId},
    utils::{id_vec::Placeholder, inline_map::InlineMap},
};

/// Key for the per-GSS popped-elements map. Two pops at the same
/// `(right_extent, return_value)` produce the same nonterminal SPPF node;
/// different parameter contexts live in different GSS nodes and therefore
/// in different maps.
pub type PoppedElementKey = (u32, Option<i32>);

#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct GSSNode<'arena> {
    pub nonterminal_id: NonterminalId,
    pub index: u32,
    #[cfg_attr(feature = "serde", serde(skip))]
    edges: Edges<'arena>,
    #[cfg_attr(feature = "serde", serde(skip))]
    popped_elements: InlineMap<'arena, PoppedElementKey, SPPFNodeId>,
}

impl<'arena> GSSNode<'arena> {
    pub fn new(nonterminal_id: NonterminalId, index: u32) -> Self {
        Self {
            nonterminal_id,
            index,
            edges: Edges::Empty,
            popped_elements: InlineMap::default(),
        }
    }

    /// Appends `gss_edge`. Allocates the vector of edges from `arena` for the
    /// second edge.
    pub fn add_edge(&mut self, gss_edge: GSSEdge, arena: &'arena Arena) {
        match &mut self.edges {
            Edges::Empty => self.edges = Edges::Single(gss_edge),
            Edges::Single(first) => {
                let mut edges = arena.vec_with_capacity(MULTIPLE_EDGES_CAPACITY);
                edges.push(*first);
                edges.push(gss_edge);
                self.edges = Edges::Multiple(arena.alloc(edges));
            }
            Edges::Multiple(edges) => edges.push(gss_edge),
        }
    }

    pub fn insert_popped_element(
        &mut self,
        right_extent: u32,
        return_value: Option<i32>,
        nonterminal_node_id: SPPFNodeId,
        arena: &'arena Arena,
    ) {
        self.popped_elements
            .insert((right_extent, return_value), nonterminal_node_id, arena);
    }

    pub fn find_popped_element(
        &self,
        right_extent: u32,
        return_value: Option<i32>,
    ) -> Option<SPPFNodeId> {
        self.popped_elements
            .get(&(right_extent, return_value))
            .copied()
    }

    pub fn contains_popped_element(&self, right_extent: u32, return_value: Option<i32>) -> bool {
        self.find_popped_element(right_extent, return_value)
            .is_some()
    }

    pub fn popped_elements(&self) -> &InlineMap<'arena, PoppedElementKey, SPPFNodeId> {
        &self.popped_elements
    }

    pub fn popped_elements_mut(&mut self) -> &mut InlineMap<'arena, PoppedElementKey, SPPFNodeId> {
        &mut self.popped_elements
    }

    /// The edges in insertion order.
    pub fn edges(&self) -> &[GSSEdge] {
        match &self.edges {
            Edges::Empty => &[],
            Edges::Single(edge) => slice::from_ref(edge),
            Edges::Multiple(edges) => edges.as_slice(),
        }
    }
}

impl Placeholder for GSSNode<'_> {
    fn placeholder() -> Self {
        GSSNode::new(NonterminalId(0), 0)
    }
}

/// The initial capacity of the vector in `Edges::Multiple`.
const MULTIPLE_EDGES_CAPACITY: usize = 4;

/// The edges of a GSS node, in insertion order. One edge is stored in the
/// node, and two or more in a vector in the arena. Most GSS nodes have one
/// edge, and the pointer to the vector keeps the node small.
#[derive(Debug)]
enum Edges<'arena> {
    Empty,
    Single(GSSEdge),
    Multiple(&'arena mut ArenaVec<'arena, GSSEdge>),
}

#[derive(Clone, Copy, Debug)]
pub struct GSSEdge {
    pub sppf_node_id: Option<SPPFNodeId>,
    pub return_slot: SlotId,
    pub dest_id: GssNodeId,
    // The caller's env at the time of the call, saved during `create`.
    // During `pop`, when iterating over edges, this env is restored and
    // extended with the callee's return value (if a binding is present).
    pub env_id: Option<EnvId>,
}

impl GSSEdge {
    #[inline]
    pub fn new(
        sppf_node_id: Option<SPPFNodeId>,
        return_slot: SlotId,
        dest_id: GssNodeId,
        env_id: Option<EnvId>,
    ) -> Self {
        Self {
            sppf_node_id,
            return_slot,
            dest_id,
            env_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::Id;

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn gss_node_is_48_bytes() {
        assert_eq!(size_of::<GSSNode>(), 48);
    }

    #[test]
    fn edges_keep_insertion_order() {
        let arena = Arena::new();
        let mut node = GSSNode::new(NonterminalId(0), 0);
        assert!(node.edges().is_empty());
        for dest in 1..=10 {
            let edge = GSSEdge::new(None, SlotId(0), GssNodeId::from_index(dest), None);
            node.add_edge(edge, &arena);
            let dests: Vec<usize> = node
                .edges()
                .iter()
                .map(|edge| edge.dest_id.index())
                .collect();
            assert_eq!(dests, (1..=dest).collect::<Vec<_>>());
        }
    }
}

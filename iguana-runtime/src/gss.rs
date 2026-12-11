use crate::{
    arena::Arena,
    ids::{EnvId, GssNodeId, NonterminalId, SPPFNodeId, SlotId},
    utils::{id_vec::Placeholder, inline_map::InlineMap, inline_vec::InlineVec},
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
    edges: InlineVec<'arena, GSSEdge, 16>,
    #[cfg_attr(feature = "serde", serde(skip))]
    popped_elements: InlineMap<'arena, PoppedElementKey, SPPFNodeId>,
}

impl<'arena> GSSNode<'arena> {
    pub fn new(nonterminal_id: NonterminalId, index: u32) -> Self {
        Self {
            nonterminal_id,
            index,
            edges: InlineVec::default(),
            popped_elements: InlineMap::default(),
        }
    }

    pub fn add_edge(&mut self, gss_edge: GSSEdge, arena: &'arena Arena) {
        self.edges.push(gss_edge, arena);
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

    pub fn edges(&self) -> &InlineVec<'arena, GSSEdge, 16> {
        &self.edges
    }
}

impl Placeholder for GSSNode<'_> {
    fn placeholder() -> Self {
        GSSNode::new(NonterminalId(0), 0)
    }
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

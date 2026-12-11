use std::io::{self, Write};

use crate::{
    grammar::Grammar,
    ids::GssNodeId,
    parser::Parser,
    visualization::dot::{ToDot, escape_label},
};

#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GSS {
    pub nodes: Vec<GSSDotNode>,
    pub edges: Vec<GSSDotEdge>,
}

#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GSSDotNode {
    pub id: GssNodeId,
    pub label: String,
}

#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GSSDotEdge {
    pub src: GssNodeId,
    pub dest: GssNodeId,
    pub label: String,
}

impl ToDot for GSS {
    fn write_dot<W: Write>(&self, w: &mut W) -> io::Result<()> {
        writeln!(w, "digraph gss {{")?;
        writeln!(w, "    rankdir=BT;")?;
        for n in &self.nodes {
            writeln!(w, "    N{}[label=\"{}\"];", n.id, escape_label(&n.label))?;
        }
        for e in &self.edges {
            writeln!(
                w,
                "    N{} -> N{}[label=\"{}\"];",
                e.src,
                e.dest,
                escape_label(&e.label)
            )?;
        }
        writeln!(w, "}}")
    }
}

pub fn build_gss_dot_graph<'i, 'arena, P: Parser<'i, 'arena>>(parser: &P) -> GSS {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    for (id, gss_node) in parser.gss_nodes() {
        nodes.push(GSSDotNode {
            id,
            label: parser.gss_to_string(id),
        });
        for gss_edge in gss_node.edges() {
            edges.push(GSSDotEdge {
                src: id,
                dest: gss_edge.dest_id,
                label: P::Grammar::slot_name(gss_edge.return_slot),
            });
        }
    }
    GSS { nodes, edges }
}

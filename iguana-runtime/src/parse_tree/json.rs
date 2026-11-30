//! The rendering of a parse tree as JSON (`ParseTreeNode::to_json`).

use rustc_hash::FxHashMap;
use serde::Serialize;

use super::{
    DisplayOptions, NodeKind, Origin, ParseTreeNode, display_root, is_empty_opt_or_list,
    is_hidden_layout, is_wrapper, resolve_cycle,
};

/// The JSON of a parse tree: its nodes with the root first, and its edges.
/// The edges of one node are next to each other, in the order of its children
/// in the tree.
#[derive(Serialize)]
struct JsonGraph<'a> {
    layout_name: Option<&'a str>,
    nodes: Vec<JsonNode>,
    edges: Vec<JsonEdge>,
}

/// A node of the JSON. Its id is its index in the nodes.
#[derive(Serialize)]
struct JsonNode {
    id: u32,
    kind: &'static str,
    label: &'static str,
    start: u32,
    end: u32,
    origin: Option<&'static str>,
}

/// An edge of the JSON, from a node to one of its children.
#[derive(Serialize)]
struct JsonEdge {
    src: u32,
    dest: u32,
}

pub(super) fn to_json<N: ParseTreeNode>(
    root: N,
    layout_name: Option<&str>,
    options: DisplayOptions,
) -> String {
    let mut graph = JsonGraph {
        layout_name,
        nodes: Vec::new(),
        edges: Vec::new(),
    };
    let mut ids: FxHashMap<Identity, u32> = FxHashMap::default();
    let root = display_root(root, layout_name, options);
    // A node to write, its identity, and the edge from its parent, which gets
    // the node's id as its target. The root does not have an edge to it.
    let mut stack = vec![(root, root.node_id().map(Identity::Node), None::<usize>)];
    while let Some((node, identity, edge)) = stack.pop() {
        // A node already written (shared in an ambiguity DAG, or the target of
        // a cycle) keeps its id and is linked but not written again.
        let seen = identity.and_then(|identity| ids.get(&identity).copied());
        let id = seen.unwrap_or(graph.nodes.len() as u32);
        if let Some(edge) = edge {
            graph.edges[edge].dest = id;
        }
        if seen.is_some() {
            continue;
        }
        if let Some(identity) = identity {
            ids.insert(identity, id);
        }
        let span = node.span();
        graph.nodes.push(JsonNode {
            id,
            kind: match node.kind() {
                NodeKind::Token => "Token",
                NodeKind::Nonterminal => "Nonterminal",
                NodeKind::Amb => "Amb",
                NodeKind::Cycle => unreachable!("cycle references are resolved before rendering"),
            },
            label: node.display_name(),
            start: span.left_extent,
            end: span.right_extent,
            origin: origin_name(node.origin()),
        });
        let mut children = Vec::new();
        identified_children(node, layout_name, options, None, &mut children);
        // An edge to each child, with a target that the child fills in when it
        // gets its id.
        let first_edge = graph.edges.len();
        for _ in &children {
            graph.edges.push(JsonEdge { src: id, dest: 0 });
        }
        // The children are pushed in reverse to pop in their order in the
        // tree, which gives the nodes their ids in preorder.
        for (i, (child, identity)) in children.into_iter().enumerate().rev() {
            stack.push((child, identity, Some(first_edge + i)));
        }
    }
    serde_json::to_string(&graph).expect("the graph of a parse tree is valid JSON")
}

fn origin_name(origin: Option<Origin>) -> Option<&'static str> {
    origin.map(|o| match o {
        Origin::Start => "Start",
        Origin::Opt => "Opt",
        Origin::Star | Origin::Plus => "List",
        Origin::Group => "Group",
        Origin::Alt => "Alt",
    })
}

/// What makes two children the same node in the JSON. A node that is written
/// for one parent is not written again for another parent.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Identity {
    /// The node's own id (`node_id`).
    Node(usize),
    /// A node without an id, such as a token, that takes the place of a
    /// spliced wrapper: the id of the wrapper, and the position of the node
    /// among the nodes that take the wrapper's place. Two parents that share
    /// the wrapper share these nodes.
    Promoted { wrapper: usize, position: u32 },
}

/// Appends the display children of `node` (`display_children`) to `children`,
/// each with its identity. `wrapper` is the id of the spliced wrapper whose
/// place `children` takes, if there is one.
fn identified_children<N: ParseTreeNode>(
    node: N,
    layout_name: Option<&str>,
    options: DisplayOptions,
    wrapper: Option<usize>,
    children: &mut Vec<(N, Option<Identity>)>,
) {
    for child in node.children() {
        let child = resolve_cycle(child);
        if is_hidden_layout(child, layout_name, options) {
            continue;
        }
        let empty = is_empty_opt_or_list(child);
        if empty && !options.show_empty {
            continue;
        }
        if !empty && !options.show_wrappers && is_wrapper(child.origin()) {
            match child.node_id() {
                // The positions of the nodes that take the place of a wrapper
                // with an id count from that wrapper.
                Some(id) => {
                    let mut promoted = Vec::new();
                    identified_children(child, layout_name, options, Some(id), &mut promoted);
                    children.append(&mut promoted);
                }
                None => identified_children(child, layout_name, options, wrapper, children),
            }
            continue;
        }
        let position = children.len() as u32;
        let identity = child
            .node_id()
            .map(Identity::Node)
            .or(wrapper.map(|wrapper| Identity::Promoted { wrapper, position }));
        children.push((child, identity));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{
        super::tests::{amb, derived, leaf, nonterminal},
        *,
    };

    fn graph(json: &str) -> Value {
        serde_json::from_str(json).unwrap()
    }

    /// The labels of the nodes, in the order of their ids.
    fn labels(graph: &Value) -> Vec<&str> {
        let nodes = graph["nodes"].as_array().unwrap();
        nodes
            .iter()
            .map(|node| node["label"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn writes_the_nodes_and_the_edges() {
        let kids = [leaf("a", 1), leaf("b", 2)];
        let root = nonterminal("S", 0, &kids);
        assert_eq!(
            graph(&root.to_json(Some("Layout"), DisplayOptions::default())),
            json!({
                "layout_name": "Layout",
                "nodes": [
                    { "id": 0, "kind": "Nonterminal", "label": "S", "start": 0, "end": 0, "origin": null },
                    { "id": 1, "kind": "Token", "label": "a", "start": 0, "end": 0, "origin": null },
                    { "id": 2, "kind": "Token", "label": "b", "start": 0, "end": 0, "origin": null },
                ],
                "edges": [{ "src": 0, "dest": 1 }, { "src": 0, "dest": 2 }],
            })
        );
    }

    #[test]
    fn filters_the_tree_with_the_display_options() {
        let items = [leaf("a", 1)];
        let group = [derived("(a)", 2, Origin::Group, &items)];
        let space = [leaf(" ", 3)];
        let kids = [
            derived("(a)?", 4, Origin::Opt, &group),
            nonterminal("Layout", 5, &space),
            derived("b*", 6, Origin::Star, &[]),
            leaf("c", 7),
        ];
        let root = nonterminal("S", 0, &kids);
        let full = graph(&root.to_json(Some("Layout"), DisplayOptions::default()));
        assert_eq!(
            labels(&full),
            ["S", "(a)?", "(a)", "a", "Layout", " ", "b*", "c"]
        );
        // A derived repetition has its origin, which tells the empty list
        // `b*` from a token.
        assert_eq!(full["nodes"][6]["origin"], "List");
        let simplified = graph(&root.to_json(Some("Layout"), DisplayOptions::simplified()));
        assert_eq!(labels(&simplified), ["S", "a", "c"]);
        assert_eq!(
            simplified["edges"],
            json!([{ "src": 0, "dest": 1 }, { "src": 0, "dest": 2 }])
        );
    }

    #[test]
    fn writes_a_shared_node_once() {
        let shared = [leaf("x", usize::MAX)];
        let e = [nonterminal("E", 1, &shared)];
        let alternatives = [nonterminal("A", 2, &e), nonterminal("B", 3, &e)];
        let root = amb(0, &alternatives);
        let graph = graph(&root.to_json(None, DisplayOptions::default()));
        assert_eq!(labels(&graph), ["Amb", "A", "E", "x", "B"]);
        assert_eq!(graph["nodes"][0]["kind"], "Amb");
        // The edges from A and from B have the same target, E.
        assert_eq!(graph["edges"][2], json!({ "src": 1, "dest": 2 }));
        assert_eq!(graph["edges"][4], json!({ "src": 4, "dest": 2 }));
    }

    #[test]
    fn shares_the_token_of_a_spliced_shared_wrapper() {
        // Two derivations share the optional `x?`. Without wrappers, its token
        // takes its place under both of them, and it stays one node.
        let x = [leaf("x", usize::MAX)];
        let optional = [derived("x?", 1, Origin::Opt, &x)];
        let alternatives = [
            nonterminal("A", 2, &optional),
            nonterminal("B", 3, &optional),
        ];
        let root = amb(0, &alternatives);
        let graph = graph(&root.to_json(None, DisplayOptions::simplified()));
        assert_eq!(labels(&graph), ["Amb", "A", "x", "B"]);
        assert_eq!(
            graph["edges"],
            json!([
                { "src": 0, "dest": 1 },
                { "src": 0, "dest": 3 },
                { "src": 1, "dest": 2 },
                { "src": 3, "dest": 2 },
            ])
        );
    }
}

//! The rendering of a parse tree as JSON (`ParseTreeNode::to_json`).

use rustc_hash::FxHashMap;
use serde::Serialize;

use super::{
    DisplayOptions, NodeKind, Origin, ParseTreeNode, digest::fnv1a, is_empty_opt_or_list,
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

/// A node of the JSON. Its id is its index in the nodes. `path_key` is the key
/// of the node's place in the whole tree (the function `path_key`). A viewer
/// uses it to find the node in the tree of a later parse.
///
/// A node that several parents share is written once, with the key of the
/// first path to it in preorder. When the display options hide that path, the
/// node has the key of another path.
#[derive(Serialize)]
struct JsonNode {
    id: u32,
    kind: &'static str,
    label: &'static str,
    /// The label of the alternative that the node was built from
    /// (`ParseTreeNode::alternative_label`). A node without a label does not
    /// have the field.
    #[serde(skip_serializing_if = "Option::is_none")]
    alternative_label: Option<&'static str>,
    start: u32,
    end: u32,
    origin: Option<&'static str>,
    path_key: u64,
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
    let root = keyed_root(root, layout_name, options);
    // A node to write, and the edge from its parent, which gets the node's id
    // as its target. The root does not have an edge to it.
    let mut stack = vec![(root, None::<usize>)];
    while let Some((child, edge)) = stack.pop() {
        // A node already written (shared in an ambiguity DAG, or the target of
        // a cycle) keeps its id and is linked but not written again.
        let seen = child
            .identity
            .and_then(|identity| ids.get(&identity).copied());
        let id = seen.unwrap_or(graph.nodes.len() as u32);
        if let Some(edge) = edge {
            graph.edges[edge].dest = id;
        }
        if seen.is_some() {
            continue;
        }
        if let Some(identity) = child.identity {
            ids.insert(identity, id);
        }
        let span = child.node.span();
        graph.nodes.push(JsonNode {
            id,
            kind: match child.node.kind() {
                NodeKind::Token => "Token",
                NodeKind::Nonterminal => "Nonterminal",
                NodeKind::Amb => "Amb",
                NodeKind::Cycle => unreachable!("cycle references are resolved before rendering"),
            },
            label: child.node.display_name(),
            alternative_label: child.node.alternative_label(),
            start: span.left_extent,
            end: span.right_extent,
            origin: origin_name(child.node.origin()),
            path_key: child.path_key,
        });
        let mut children = Vec::new();
        identified_children(&child, layout_name, options, None, &mut children);
        // An edge to each child, with a target that the child fills in when it
        // gets its id.
        let first_edge = graph.edges.len();
        let edges = children.iter().map(|_| JsonEdge { src: id, dest: 0 });
        graph.edges.extend(edges);
        // The children are pushed in reverse to pop in their order in the
        // tree, which gives the nodes their ids in preorder.
        for (i, child) in children.into_iter().enumerate().rev() {
            stack.push((child, Some(first_edge + i)));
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

/// A node to write, with its identity and its key (`path_key`).
struct KeyedNode<N> {
    node: N,
    identity: Option<Identity>,
    path_key: u64,
}

/// The key of a node: an FNV-1a hash of its label and its position among the
/// children of its parent with the same label, continued from the key of the
/// parent (0 for the root). The position counts every child in the whole
/// tree, including the layout, empty, and wrapper nodes that the display
/// options hide or splice. A key therefore does not depend on the display
/// options, and the node at the same place in the tree of another parse has
/// the same key. A new sibling with the same label before a node changes the
/// position of that node, and with it the keys of the node and of the nodes
/// under it.
///
/// The key has 53 bits, which a JavaScript number holds exactly.
fn path_key(parent: u64, label: &str, position: u32) -> u64 {
    fnv1a(fnv1a(parent, label.as_bytes()), &position.to_le_bytes()) >> 11
}

/// The root that `display_root` returns, with its key.
fn keyed_root<N: ParseTreeNode>(
    root: N,
    layout_name: Option<&str>,
    options: DisplayOptions,
) -> KeyedNode<N> {
    let node = resolve_cycle(root);
    let mut root = KeyedNode {
        node,
        identity: None,
        path_key: path_key(0, node.display_name(), 0),
    };
    // The loop of `display_root`, repeated here because the key of the root
    // is computed through the wrappers above it.
    while !options.show_wrappers && is_wrapper(root.node.origin()) {
        let mut children = Vec::new();
        identified_children(&root, layout_name, options, None, &mut children);
        match <[KeyedNode<N>; 1]>::try_from(children) {
            Ok([only]) => root = only,
            Err(_) => break,
        }
    }
    root.identity = root.node.node_id().map(Identity::Node);
    root
}

/// Appends the display children of `parent` (`display_children`) to
/// `children`, each with its identity and its key. `wrapper` is the id of the
/// spliced wrapper whose place `children` takes, if there is one.
fn identified_children<N: ParseTreeNode>(
    parent: &KeyedNode<N>,
    layout_name: Option<&str>,
    options: DisplayOptions,
    wrapper: Option<usize>,
    children: &mut Vec<KeyedNode<N>>,
) {
    let nodes = parent.node.children();
    // The number of children so far with each label. An only child does not
    // use the map, which saves its allocation.
    let mut counts: FxHashMap<&'static str, u32> = FxHashMap::default();
    for node in &nodes {
        let node = resolve_cycle(*node);
        let mut label_position = 0;
        if nodes.len() > 1 {
            let count = counts.entry(node.display_name()).or_default();
            label_position = *count;
            *count += 1;
        }
        if is_hidden_layout(node, layout_name, options) {
            continue;
        }
        let empty = is_empty_opt_or_list(node);
        if empty && !options.show_empty {
            continue;
        }
        let mut child = KeyedNode {
            node,
            identity: node.node_id().map(Identity::Node),
            path_key: path_key(parent.path_key, node.display_name(), label_position),
        };
        if !empty && !options.show_wrappers && is_wrapper(node.origin()) {
            match node.node_id() {
                // The positions of the nodes that take the place of a wrapper
                // with an id count from that wrapper.
                Some(id) => {
                    let mut promoted = Vec::new();
                    identified_children(&child, layout_name, options, Some(id), &mut promoted);
                    children.append(&mut promoted);
                }
                None => identified_children(&child, layout_name, options, wrapper, children),
            }
            continue;
        }
        let position = children.len() as u32;
        child.identity = child
            .identity
            .or(wrapper.map(|wrapper| Identity::Promoted { wrapper, position }));
        children.push(child);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{
        super::{
            display_root,
            tests::{amb, derived, leaf, nonterminal},
        },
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
    fn to_json_emits_nodes_and_edges() {
        let items = [leaf("a", 1)];
        let plus = [derived("A+", 4, Origin::Plus, &items)];
        let list = derived("A*", 2, Origin::Star, &plus);
        let kids = [list, leaf("b", 3)];
        let root = nonterminal("S", 0, &kids);
        let json = root.to_json(Some("Layout"), DisplayOptions::default());
        assert!(json.contains("\"label\":\"S\""));
        assert!(json.contains("\"label\":\"a\""));
        assert!(json.contains("\"kind\":\"Token\""));
        assert!(json.contains("\"layout_name\":\"Layout\""));
        // A user nonterminal and a token report no origin; a derived repetition
        // carries its own, so the frontend can simplify per node.
        assert!(json.contains("\"origin\":null"));
        assert!(json.contains("\"origin\":\"List\""));
    }

    #[test]
    fn writes_the_nodes_and_the_edges() {
        let kids = [leaf("a", 1), leaf("b", 2)];
        let root = nonterminal("S", 0, &kids);
        let s = path_key(0, "S", 0);
        let (a, b) = (path_key(s, "a", 0), path_key(s, "b", 0));
        assert_eq!(
            graph(&root.to_json(Some("Layout"), DisplayOptions::default())),
            json!({
                "layout_name": "Layout",
                "nodes": [
                    { "id": 0, "kind": "Nonterminal", "label": "S", "start": 0, "end": 0, "origin": null, "path_key": s },
                    { "id": 1, "kind": "Token", "label": "a", "start": 0, "end": 0, "origin": null, "path_key": a },
                    { "id": 2, "kind": "Token", "label": "b", "start": 0, "end": 0, "origin": null, "path_key": b },
                ],
                "edges": [{ "src": 0, "dest": 1 }, { "src": 0, "dest": 2 }],
            })
        );
    }

    /// The keys of the nodes, by their labels.
    fn keys(graph: &Value) -> Vec<(&str, u64)> {
        let nodes = graph["nodes"].as_array().unwrap();
        let key = |node: &'_ Value| node["path_key"].as_u64().unwrap();
        nodes
            .iter()
            .map(|node| (node["label"].as_str().unwrap(), key(node)))
            .collect()
    }

    #[test]
    fn a_node_has_the_label_of_its_alternative() {
        let kids = [leaf("a", 1)];
        let root = nonterminal("E", 0, &kids).labeled("Add");
        let nodes = &graph(&root.to_json(None, DisplayOptions::default()))["nodes"];
        assert_eq!(nodes[0]["alternative_label"], "Add");
        // A node without a label does not have the field.
        assert!(nodes[1].get("alternative_label").is_none());
    }

    #[test]
    fn the_key_of_a_node_does_not_depend_on_the_display_options() {
        // S under the start wrapper, with a token inside a group, and layout.
        let items = [leaf("a", 1), leaf("a", 2)];
        let space = [leaf(" ", 3)];
        let kids = [
            nonterminal("Layout", 4, &space),
            derived("(a a)", 5, Origin::Group, &items),
            leaf("c", 6),
        ];
        let s = [nonterminal("S", 0, &kids)];
        let root = derived("Start", 7, Origin::Start, &s);
        let full = graph(&root.to_json(Some("Layout"), DisplayOptions::default()));
        let simplified = graph(&root.to_json(Some("Layout"), DisplayOptions::simplified()));
        let (full, simplified) = (keys(&full), keys(&simplified));
        assert_eq!(
            simplified
                .iter()
                .map(|(label, _)| *label)
                .collect::<Vec<_>>(),
            ["S", "a", "a", "c"]
        );
        // Each node of the simplified tree has its key of the full tree, and
        // the two `a` tokens have different keys.
        assert!(simplified.iter().all(|node| full.contains(node)));
        assert_ne!(simplified[1].1, simplified[2].1);
        assert!(simplified.iter().all(|(_, key)| *key < 1 << 53));
    }

    #[test]
    fn the_root_is_the_display_root_for_every_display_option() {
        let space = [leaf(" ", 1)];
        let s = [leaf("a", 2)];
        let kids = [nonterminal("Layout", 3, &space), nonterminal("S", 4, &s)];
        let root = derived("Start", 0, Origin::Start, &kids);
        for bits in 0..8 {
            let options = DisplayOptions {
                show_layout: bits & 1 != 0,
                show_empty: bits & 2 != 0,
                show_wrappers: bits & 4 != 0,
            };
            let graph = graph(&root.to_json(Some("Layout"), options));
            let expected = display_root(root, Some("Layout"), options);
            assert_eq!(
                graph["nodes"][0]["label"],
                expected.display_name(),
                "{bits}"
            );
        }
    }

    #[test]
    fn the_derivations_of_an_ambiguity_have_different_keys() {
        let (a, b) = ([leaf("a", 1)], [leaf("b", 2)]);
        let alternatives = [nonterminal("E", 3, &a), nonterminal("E", 4, &b)];
        let root = amb(0, &alternatives);
        let graph = graph(&root.to_json(None, DisplayOptions::default()));
        let keys = keys(&graph);
        assert_eq!((keys[1].0, keys[3].0), ("E", "E"));
        assert_ne!(keys[1].1, keys[3].1);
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

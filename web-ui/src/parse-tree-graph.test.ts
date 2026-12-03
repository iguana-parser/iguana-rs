import cytoscape from "cytoscape";
import { describe, expect, it } from "vitest";
import {
  buildDisplayGraph,
  buildParseTreeElements,
  GraphCollapseManager,
  tokenAt,
  type ParseTreeData,
} from "./parse-tree-graph";

describe("cyclic parse trees", () => {
  const graph: ParseTreeData = {
    nodes: [
      { id: 0, kind: "Nonterminal", label: "Start", start: 0, end: 1, origin: "Start" },
      { id: 1, kind: "Amb", label: "Amb", start: 0, end: 1 },
      { id: 2, kind: "Nonterminal", label: "C", start: 0, end: 1 },
      { id: 4, kind: "Nonterminal", label: "C", start: 0, end: 1 },
      { id: 5, kind: "Token", label: "b", start: 0, end: 1 },
    ],
    edges: [
      { src: 0, dest: 1 }, { src: 1, dest: 2 }, { src: 2, dest: 1 },
      { src: 1, dest: 4 }, { src: 4, dest: 5 },
    ],
  };

  it("preserves a back-reference while removing the start wrapper", () => {
    const display = buildDisplayGraph(graph, { showWhitespace: false, showComments: false, showEmpty: false, showWrappers: false }, "");
    expect(display.nodes.map(n => n.id)).toEqual([1, 2, 4, 5]);
    expect(display.edges).toEqual(graph.edges.slice(1));
  });

  it("renders a cyclic root even when every node has an incoming edge", () => {
    const inner = { nodes: graph.nodes.slice(1), edges: graph.edges.slice(1) };
    const display = buildDisplayGraph(inner, { showWhitespace: true, showComments: true, showEmpty: true, showWrappers: true }, "");
    expect(display.nodes).toEqual(inner.nodes);
    expect(display.edges).toEqual(inner.edges);
  });

  it("draws the back-edge directly to its target", () => {
    const display = buildDisplayGraph(graph, { showWhitespace: false, showComments: false, showEmpty: false, showWrappers: false }, "");
    const elements = buildParseTreeElements(display, false);
    const nodes = elements.filter(e => !e.data.source);
    const edges = elements.filter(e => e.data.source);
    expect(nodes.map(n => n.data.id)).toEqual(["n1", "n2", "n4", "n5"]);
    expect(edges.map(e => [e.data.source, e.data.target])).toEqual([
      ["n1", "n2"], ["n2", "n1"], ["n1", "n4"], ["n4", "n5"],
    ]);
  });

  it("reveals a node whose ancestor chain cycles back to the root", () => {
    const display = buildDisplayGraph(graph, { showWhitespace: false, showComments: false, showEmpty: false, showWrappers: false }, "");
    const cy = cytoscape({
      headless: true,
      styleEnabled: true,
      elements: buildParseTreeElements(display, false),
    });
    try {
      const manager = new GraphCollapseManager();
      manager.setCy(cy);
      manager.toggleCollapse("n1");
      manager.toggleCollapse("n2");
      expect(cy.getElementById("n5").style("display")).toBe("none");

      manager.expandAncestors("n5");

      expect(manager.isCollapsed("n1")).toBe(false);
      expect(manager.isCollapsed("n2")).toBe(false);
      expect(cy.getElementById("n5").style("display")).toBe("element");
    } finally {
      cy.destroy();
    }
  });

  it("preserves multiple references to the same target", () => {
    const shared = { nodes: graph.nodes, edges: [...graph.edges, { src: 4, dest: 1 }] };
    const elements = buildParseTreeElements(shared, false);
    const edges = elements.filter(e => e.data.target === "n1");
    expect(edges.map(e => e.data.source)).toEqual(["n0", "n2", "n4"]);
    expect(elements.some(e => e.data.id === "n3" || e.data.target === "n3")).toBe(false);
  });

  it("splices wrappers on a cycle while preserving its ambiguity", () => {
    const wrappedTarget: ParseTreeData = {
      nodes: [
        { id: 0, kind: "Nonterminal", label: "C?", origin: "Opt", start: 0, end: 0 },
        { id: 1, kind: "Amb", label: "Amb", start: 0, end: 0 },
        { id: 2, kind: "Nonterminal", label: "C?", origin: "Opt", start: 0, end: 0 },
        { id: 3, kind: "Nonterminal", label: "Empty", start: 0, end: 0 },
      ],
      edges: [{ src: 0, dest: 1 }, { src: 1, dest: 2 }, { src: 2, dest: 0 }, { src: 1, dest: 3 }],
    };
    const display = buildDisplayGraph(wrappedTarget, { showWhitespace: false, showComments: false, showEmpty: false, showWrappers: false }, "");
    expect(display.nodes.map(n => n.id)).toEqual([1, 3]);
    expect(display.edges).toEqual([{ src: 1, dest: 1 }, { src: 1, dest: 3 }]);
  });
});

describe("whitespace and comments of the layout", () => {
  const text = "a /*c*/ b";
  // `a`, a layout with a space, a comment, and a space, and `b`.
  const tree: ParseTreeData = {
    layout_name: "Layout",
    nodes: [
      { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 9 },
      { id: 1, kind: "Token", label: "a", start: 0, end: 1 },
      { id: 2, kind: "Nonterminal", label: "Layout", start: 1, end: 8 },
      { id: 3, kind: "Nonterminal", label: "(WS | Comment)*", start: 1, end: 8, origin: "List" },
      { id: 4, kind: "Token", label: "WS", start: 1, end: 2 },
      { id: 5, kind: "Token", label: "Comment", start: 2, end: 7 },
      { id: 6, kind: "Token", label: "WS", start: 7, end: 8 },
      { id: 7, kind: "Token", label: "b", start: 8, end: 9 },
    ],
    edges: [
      { src: 0, dest: 1 }, { src: 0, dest: 2 }, { src: 2, dest: 3 }, { src: 3, dest: 4 },
      { src: 3, dest: 5 }, { src: 3, dest: 6 }, { src: 0, dest: 7 },
    ],
  };
  const shown = (data: ParseTreeData, showWhitespace: boolean, showComments: boolean) =>
    buildDisplayGraph(data, { showWhitespace, showComments, showEmpty: false, showWrappers: false }, text);

  it("shows the whole layout with both options", () => {
    expect(shown(tree, true, true).nodes.map((n) => n.id)).toEqual([0, 1, 2, 3, 4, 5, 6, 7]);
  });

  it("hides the layout without the options", () => {
    expect(shown(tree, false, false).nodes.map((n) => n.id)).toEqual([0, 1, 7]);
  });

  it("shows the comments directly under the layout node", () => {
    const display = shown(tree, false, true);
    expect(display.nodes.map((n) => n.id)).toEqual([0, 1, 2, 5, 7]);
    expect(display.edges).toEqual([
      { src: 0, dest: 1 }, { src: 0, dest: 2 }, { src: 2, dest: 5 }, { src: 0, dest: 7 },
    ]);
  });

  it("shows the whitespace directly under the layout node", () => {
    expect(shown(tree, true, false).nodes.map((n) => n.id)).toEqual([0, 1, 2, 4, 6, 7]);
  });

  it("drops a layout node without a token of the shown kind", () => {
    const spaces = { ...tree, nodes: tree.nodes.filter((n) => n.id !== 5), edges: tree.edges.filter((e) => e.dest !== 5) };
    expect(buildDisplayGraph(
      spaces,
      { showWhitespace: false, showComments: true, showEmpty: false, showWrappers: false },
      "a       b",
    ).nodes.map((n) => n.id)).toEqual([0, 1, 7]);
  });

  it("shows a comment that is a nonterminal with everything under it", () => {
    // `a /*c*/ b`, where the comment is the nonterminal Comment with three tokens.
    const nested: ParseTreeData = {
      layout_name: "Layout",
      nodes: [
        { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 9 },
        { id: 1, kind: "Nonterminal", label: "Layout", start: 1, end: 8 },
        { id: 2, kind: "Token", label: "WS", start: 1, end: 2 },
        { id: 3, kind: "Nonterminal", label: "Comment", start: 2, end: 7 },
        { id: 4, kind: "Token", label: "/*", start: 2, end: 4 },
        { id: 5, kind: "Token", label: "Body", start: 4, end: 5 },
        { id: 6, kind: "Token", label: "*/", start: 5, end: 7 },
      ],
      edges: [
        { src: 0, dest: 1 }, { src: 1, dest: 2 }, { src: 1, dest: 3 },
        { src: 3, dest: 4 }, { src: 3, dest: 5 }, { src: 3, dest: 6 },
      ],
    };
    expect(shown(nested, false, true).nodes.map((n) => n.id)).toEqual([0, 1, 3, 4, 5, 6]);
    expect(shown(nested, true, false).nodes.map((n) => n.id)).toEqual([0, 1, 2]);
  });

  it("keeps the derivations of an ambiguity in the layout under their Amb node", () => {
    const ambiguous: ParseTreeData = {
      layout_name: "Layout",
      nodes: [
        { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 9 },
        { id: 1, kind: "Nonterminal", label: "Layout", start: 2, end: 7 },
        { id: 2, kind: "Amb", label: "Amb", start: 2, end: 7 },
        { id: 3, kind: "Token", label: "Comment", start: 2, end: 7 },
        { id: 4, kind: "Token", label: "Other", start: 2, end: 7 },
      ],
      edges: [{ src: 0, dest: 1 }, { src: 1, dest: 2 }, { src: 2, dest: 3 }, { src: 2, dest: 4 }],
    };
    const display = shown(ambiguous, false, true);
    expect(display.edges).toEqual([
      { src: 0, dest: 1 }, { src: 1, dest: 2 }, { src: 2, dest: 3 }, { src: 2, dest: 4 },
    ]);
  });

  it("shows a layout with a cycle", () => {
    const cyclic: ParseTreeData = {
      layout_name: "Layout",
      nodes: [
        { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 9 },
        { id: 1, kind: "Nonterminal", label: "Layout", start: 2, end: 7 },
        { id: 2, kind: "Nonterminal", label: "(Comment)*", start: 2, end: 7, origin: "List" },
        { id: 3, kind: "Token", label: "Comment", start: 2, end: 7 },
      ],
      edges: [{ src: 0, dest: 1 }, { src: 1, dest: 2 }, { src: 2, dest: 3 }, { src: 2, dest: 2 }],
    };
    expect(shown(cyclic, false, true).nodes.map((n) => n.id)).toEqual([0, 1, 3]);
  });

  it("shows a layout node with more comments than a call takes arguments", () => {
    const count = 200_000;
    const many: ParseTreeData = {
      layout_name: "Layout",
      nodes: [
        { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 9 },
        { id: 1, kind: "Nonterminal", label: "Layout", start: 2, end: 7 },
        { id: 2, kind: "Nonterminal", label: "(Comment)*", start: 2, end: 7, origin: "List" },
        ...Array.from({ length: count }, (_, i) => (
          { id: 3 + i, kind: "Token" as const, label: "Comment", start: 2, end: 7 }
        )),
      ],
      edges: [
        { src: 0, dest: 1 }, { src: 1, dest: 2 },
        ...Array.from({ length: count }, (_, i) => ({ src: 2, dest: 3 + i })),
      ],
    };
    expect(shown(many, false, true).nodes.length).toBe(count + 2);
  });

  it("shows a tree that is deeper than the call stack", () => {
    const depth = 100_000;
    const deep: ParseTreeData = {
      layout_name: "Layout",
      nodes: Array.from({ length: depth }, (_, id) => (
        { id, kind: "Nonterminal" as const, label: "S", start: 0, end: 1 }
      )),
      edges: Array.from({ length: depth - 1 }, (_, id) => ({ src: id, dest: id + 1 })),
    };
    expect(shown(deep, false, true).nodes.length).toBe(depth);
  });

  it("shows an element without characters only with whitespace and empty nodes", () => {
    const empty: ParseTreeData = {
      layout_name: "Layout",
      nodes: [
        { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 1 },
        { id: 1, kind: "Nonterminal", label: "Layout", start: 1, end: 1 },
        { id: 2, kind: "Token", label: "WS", start: 1, end: 1 },
      ],
      edges: [{ src: 0, dest: 1 }, { src: 1, dest: 2 }],
    };
    const ids = (showComments: boolean, showEmpty: boolean) =>
      buildDisplayGraph(
        empty,
        { showWhitespace: !showComments, showComments, showEmpty, showWrappers: false },
        "a",
      ).nodes.map((n) => n.id);
    expect(ids(false, true)).toEqual([0, 1, 2]);
    expect(ids(false, false)).toEqual([0]);
    expect(ids(true, true)).toEqual([0]);
  });

  it("keeps the childless nodes and the wrappers of a resolved tree", () => {
    const resolvedTree: ParseTreeData = {
      layout_name: "Layout",
      nodes: [
        { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 1 },
        { id: 1, kind: "Nonterminal", label: "A?", start: 0, end: 0, origin: "Opt" },
      ],
      edges: [{ src: 0, dest: 1 }],
    };
    const options = { showWhitespace: false, showComments: true, showEmpty: false, showWrappers: false };
    expect(buildDisplayGraph(resolvedTree, options, "a", true).nodes.map((n) => n.id)).toEqual([0, 1]);
  });

  it("unwraps the Start root of a resolved tree that has one child left", () => {
    // `a\n`: the layout after the start symbol has only whitespace.
    const start: ParseTreeData = {
      layout_name: "Layout",
      nodes: [
        { id: 0, kind: "Nonterminal", label: "Start", start: 0, end: 2, origin: "Start" },
        { id: 1, kind: "Nonterminal", label: "S", start: 0, end: 1 },
        { id: 2, kind: "Nonterminal", label: "Layout", start: 1, end: 2 },
        { id: 3, kind: "Token", label: "WS", start: 1, end: 2 },
      ],
      edges: [{ src: 0, dest: 1 }, { src: 0, dest: 2 }, { src: 2, dest: 3 }],
    };
    const options = { showWhitespace: false, showComments: true, showEmpty: false, showWrappers: false };
    expect(buildDisplayGraph(start, options, "a\n", true).nodes.map((n) => n.id)).toEqual([1]);
    expect(buildDisplayGraph(start, { ...options, showWrappers: true }, "a\n", true).nodes[0].id).toBe(0);
  });

  it("shows a layout that is one token only with both options", () => {
    const lexical: ParseTreeData = {
      layout_name: "Layout",
      nodes: [tree.nodes[0], tree.nodes[1], { id: 2, kind: "Token", label: "Layout", start: 1, end: 8 }, tree.nodes[7]],
      edges: [{ src: 0, dest: 1 }, { src: 0, dest: 2 }, { src: 0, dest: 7 }],
    };
    expect(shown(lexical, false, true).nodes.map((n) => n.id)).toEqual([0, 1, 7]);
    // The tree without the layout token still tells the kind of the layout.
    expect(shown(lexical, false, true).layout_lexical).toBe(true);
    expect(shown(tree, false, true).layout_lexical).toBe(false);
    expect(shown(lexical, true, true).nodes.map((n) => n.id)).toEqual([0, 1, 2, 7]);
  });

  it("reads the characters of a token after a character outside the BMP", () => {
    const astral: ParseTreeData = {
      layout_name: "Layout",
      nodes: [
        { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 3 },
        { id: 1, kind: "Token", label: "a", start: 0, end: 1 },
        { id: 2, kind: "Nonterminal", label: "Layout", start: 1, end: 2 },
        { id: 3, kind: "Token", label: "WS", start: 1, end: 2 },
        { id: 4, kind: "Token", label: "b", start: 2, end: 3 },
      ],
      edges: [{ src: 0, dest: 1 }, { src: 0, dest: 2 }, { src: 2, dest: 3 }, { src: 0, dest: 4 }],
    };
    const options = { showWhitespace: false, showComments: true, showEmpty: false, showWrappers: false };
    expect(buildDisplayGraph(astral, options, "\u{1F600} b").nodes.map((n) => n.id)).toEqual([0, 1, 4]);
  });
});

describe("the token that a caret in the input selects", () => {
  // The tree of `a + bc` with the layout hidden.
  const tree: ParseTreeData = {
    nodes: [
      { id: 0, kind: "Nonterminal", label: "E", start: 0, end: 6 },
      { id: 1, kind: "Nonterminal", label: "E", start: 0, end: 1 },
      { id: 2, kind: "Token", label: "a", start: 0, end: 1 },
      { id: 3, kind: "Token", label: "+", start: 2, end: 3 },
      { id: 4, kind: "Nonterminal", label: "E", start: 4, end: 6 },
      { id: 5, kind: "Token", label: "bc", start: 4, end: 6 },
    ],
    edges: [
      { src: 0, dest: 1 }, { src: 1, dest: 2 }, { src: 0, dest: 3 },
      { src: 0, dest: 4 }, { src: 4, dest: 5 },
    ],
  };

  it("selects the token that has the caret inside it", () => {
    expect(tokenAt(tree, 0)?.id).toBe(2);
    expect(tokenAt(tree, 5)?.id).toBe(5);
  });

  it("selects the token that ends at the caret", () => {
    expect(tokenAt(tree, 1)?.id).toBe(2);
    expect(tokenAt(tree, 6)?.id).toBe(5);
  });

  it("selects the token that starts at the caret, not the token that ends there", () => {
    const adjacent: ParseTreeData = {
      nodes: [
        { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 2 },
        { id: 1, kind: "Token", label: "a", start: 0, end: 1 },
        { id: 2, kind: "Token", label: "b", start: 1, end: 2 },
      ],
      edges: [{ src: 0, dest: 1 }, { src: 0, dest: 2 }],
    };
    expect(tokenAt(adjacent, 1)?.id).toBe(2);
  });

  it("selects the token of the first derivation of an ambiguity", () => {
    const ambiguous: ParseTreeData = {
      nodes: [
        { id: 0, kind: "Amb", label: "Amb", start: 0, end: 2 },
        { id: 1, kind: "Nonterminal", label: "A", start: 0, end: 2 },
        { id: 2, kind: "Nonterminal", label: "B", start: 0, end: 1 },
        { id: 3, kind: "Token", label: "(", start: 0, end: 1 },
        { id: 4, kind: "Token", label: "x", start: 1, end: 2 },
        { id: 5, kind: "Nonterminal", label: "A", start: 0, end: 2 },
        { id: 6, kind: "Token", label: "(", start: 0, end: 1 },
        { id: 7, kind: "Token", label: "x", start: 1, end: 2 },
      ],
      edges: [
        { src: 0, dest: 1 }, { src: 1, dest: 2 }, { src: 2, dest: 3 }, { src: 1, dest: 4 },
        { src: 0, dest: 5 }, { src: 5, dest: 6 }, { src: 5, dest: 7 },
      ],
    };
    expect(tokenAt(ambiguous, 0)?.id).toBe(3);
  });

  it("does not select a token for a caret between two tokens", () => {
    const wide: ParseTreeData = {
      nodes: [
        { id: 0, kind: "Nonterminal", label: "S", start: 0, end: 4 },
        { id: 1, kind: "Token", label: "a", start: 0, end: 1 },
        { id: 2, kind: "Token", label: "b", start: 3, end: 4 },
      ],
      edges: [{ src: 0, dest: 1 }, { src: 0, dest: 2 }],
    };
    expect(tokenAt(wide, 2)).toBeNull();
  });
});

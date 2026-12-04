import type cytoscape from "cytoscape";
import { CODE_FONT } from "./theme";

// Use any for stylesheet types since cytoscape doesn't export them correctly
type Stylesheet = any;
type ElementDefinition = any;
type Core = cytoscape.Core;

// Label truncation constants
export const LABEL_MAX_LENGTH = 20;           // Default for terminals/nonterminals
export const INTERMEDIATE_MAX_LENGTH = 30;    // Longer for intermediate nodes (grammar slots)

export function truncateLabel(label: string, maxLen: number = LABEL_MAX_LENGTH): string {
  if (label.length <= maxLen) return label;
  return label.substring(0, maxLen - 3) + "...";
}

// Tooltip management for graph nodes
export function setupGraphTooltip(
  cy: Core,
  container: HTMLElement
): () => void {
  // Create tooltip element
  const tooltip = document.createElement("div");
  tooltip.className = "graph-tooltip";
  tooltip.style.cssText = `
    position: fixed;
    background: var(--iguana-bg-raised, #252526);
    border: 1px solid var(--iguana-border, #454545);
    border-radius: 4px;
    padding: 6px 10px;
    font-size: 11px;
    font-family: var(--iguana-font-mono, ${CODE_FONT});
    color: var(--iguana-text, #d4d4d4);
    pointer-events: none;
    z-index: 10000;
    display: none;
    max-width: 400px;
    word-wrap: break-word;
    white-space: pre-wrap;
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.3);
  `;
  document.body.appendChild(tooltip);

  const showTooltip = (event: cytoscape.EventObject) => {
    const node = event.target;
    const fullLabel = node.data("fullLabel");
    const label = node.data("label");

    // Only show tooltip if label was truncated
    if (!fullLabel || fullLabel === label) return;

    tooltip.textContent = fullLabel;
    tooltip.style.display = "block";

    // Position near cursor
    const renderedPos = event.renderedPosition || event.position;
    const containerRect = container.getBoundingClientRect();
    tooltip.style.left = `${containerRect.left + renderedPos.x + 15}px`;
    tooltip.style.top = `${containerRect.top + renderedPos.y + 15}px`;
  };

  const hideTooltip = () => {
    tooltip.style.display = "none";
  };

  const moveTooltip = (event: cytoscape.EventObject) => {
    if (tooltip.style.display === "none") return;
    const renderedPos = event.renderedPosition || event.position;
    const containerRect = container.getBoundingClientRect();
    tooltip.style.left = `${containerRect.left + renderedPos.x + 15}px`;
    tooltip.style.top = `${containerRect.top + renderedPos.y + 15}px`;
  };

  cy.on("mouseover", "node", showTooltip);
  cy.on("mouseout", "node", hideTooltip);
  cy.on("mousemove", "node", moveTooltip);

  // Return cleanup function
  return () => {
    cy.off("mouseover", "node", showTooltip);
    cy.off("mouseout", "node", hideTooltip);
    cy.off("mousemove", "node", moveTooltip);
    tooltip.remove();
  };
}

// Base styles shared by all graph nodes
const baseNodeStyle = {
  label: "data(label)",
  "text-valign": "center",
  "text-halign": "center",
  "font-size": "9px",
  color: "#d4d4d4",
  "border-width": 1,
  width: "label",
  shape: "round-rectangle",
};

// Base styles shared by all graph edges
const baseEdgeStyle = {
  width: 1,
  "line-color": "#555",
  "target-arrow-color": "#555",
  "target-arrow-shape": "triangle",
  "curve-style": "bezier",
  "arrow-scale": 0.8,
};

// Color definitions for node types. In the parse tree, `lexical` is a token of
// a lexical rule and `terminal` is a token of a literal, in the colors that
// syntax-theme.json gives a lexical rule and a string in the dark theme.
const nodeColors = {
  nonterminal: { bg: "#2d4a3d", border: "#4ec9b0", selectedBg: "#3a5f50", selectedBorder: "#7fffaa" },
  intermediate: { bg: "#2d3a4d", border: "#569cd6", selectedBg: "#3a4d60", selectedBorder: "#7eb8ff" },
  terminal: { bg: "#4d3a2d", border: "#ce9178", selectedBg: "#5f4a3a", selectedBorder: "#ffb07a" },
  lexical: { bg: "#503e51", border: "#c58ac9", selectedBg: "#624d63", selectedBorder: "#eab4ee" },
  packed: { bg: "#666", selectedBg: "#888", selectedBorder: "#aaa" },
  ambiguous: { bg: "#4d2d2d", border: "#e05050", selectedBg: "#5f3a3a", selectedBorder: "#ff7a7a" },
};

// Disable the default "active" state indicator (black overlay on click)
const disableActiveStyles: Stylesheet[] = [
  {
    selector: "node:active",
    style: { "overlay-opacity": 0 },
  },
  {
    selector: "edge:active",
    style: { "overlay-opacity": 0 },
  },
  {
    selector: "core",
    style: { "active-bg-opacity": 0 },
  },
];

// SPPF node styles by type
export const sppfNodeStyles: Stylesheet[] = [
  ...disableActiveStyles,
  {
    selector: "node",
    style: {
      ...baseNodeStyle,
      "text-wrap": "wrap",  // Needed for \n to create line breaks
      "background-color": "#3c3c3c",
      "border-color": "#555",
      height: "label",
      "padding-left": "9px",
      "padding-right": "9px",
      "padding-top": "5px",
      "padding-bottom": "5px",
    },
  },
  {
    selector: "node.nonterminal, node[kind='Nonterminal']",
    style: {
      "background-color": nodeColors.nonterminal.bg,
      "border-color": nodeColors.nonterminal.border,
    },
  },
  {
    selector: "node.intermediate, node[kind='Intermediate']",
    style: {
      "background-color": nodeColors.intermediate.bg,
      "border-color": nodeColors.intermediate.border,
      shape: "rectangle",
    },
  },
  {
    selector: "node.terminal, node[kind='Terminal']",
    style: {
      "background-color": nodeColors.terminal.bg,
      "border-color": nodeColors.terminal.border,
    },
  },
  {
    selector: "node.token, node[kind='Token']",
    style: {
      "background-color": nodeColors.lexical.bg,
      "border-color": nodeColors.lexical.border,
    },
  },
  {
    selector: "node.token.literal",
    style: {
      "background-color": nodeColors.terminal.bg,
      "border-color": nodeColors.terminal.border,
    },
  },
  {
    selector: "node.packed",
    style: {
      width: 12,
      height: 12,
      "background-color": "#666",
      "border-width": 0,
      label: "",
    },
  },
  {
    selector: "node.collapsed",
    style: {
      // Use dashed border instead of double - keeps same width so arrows don't move
      "border-style": "dashed",
    },
  },
  // Selected nodes: a thicker double-line border on top of the per-kind
  // color shift below. Strong enough to spot at any zoom level.
  {
    selector: "node.selected",
    style: {
      "border-width": 3,
      "border-style": "double",
    },
  },
  {
    selector: "node.nonterminal.selected, node[kind='Nonterminal'].selected",
    style: {
      "background-color": nodeColors.nonterminal.selectedBg,
      "border-color": nodeColors.nonterminal.selectedBorder,
    },
  },
  {
    selector: "node.intermediate.selected, node[kind='Intermediate'].selected",
    style: {
      "background-color": nodeColors.intermediate.selectedBg,
      "border-color": nodeColors.intermediate.selectedBorder,
    },
  },
  {
    selector: "node.terminal.selected, node[kind='Terminal'].selected",
    style: {
      "background-color": nodeColors.terminal.selectedBg,
      "border-color": nodeColors.terminal.selectedBorder,
    },
  },
  {
    selector: "node.token.selected, node[kind='Token'].selected",
    style: {
      "background-color": nodeColors.lexical.selectedBg,
      "border-color": nodeColors.lexical.selectedBorder,
    },
  },
  {
    selector: "node.token.literal.selected",
    style: {
      "background-color": nodeColors.terminal.selectedBg,
      "border-color": nodeColors.terminal.selectedBorder,
    },
  },
  {
    selector: "node.packed.selected, node[kind='Packed'].selected",
    style: {
      "background-color": nodeColors.packed.selectedBg,
      "border-width": 2,
      "border-color": nodeColors.packed.selectedBorder,
    },
  },
  // Ambiguous node styles (override the base colors with red). Covers both the
  // SPPF `.ambiguous` flag on Nonterminal/Intermediate nodes and the parse-tree
  // `.amb` kind (Amb wrappers around alternative derivations).
  {
    selector: "node.ambiguous, node.amb",
    style: {
      "background-color": nodeColors.ambiguous.bg,
      "border-color": nodeColors.ambiguous.border,
    },
  },
  {
    selector: "node.ambiguous.selected, node.amb.selected",
    style: {
      "background-color": nodeColors.ambiguous.selectedBg,
      "border-color": nodeColors.ambiguous.selectedBorder,
    },
  },
  // Shared span styles (nodes with same span as another node - orange-red border)
  {
    selector: "node.shared-span",
    style: {
      "border-color": "#e07030",
      "border-width": 2,
    },
  },
  {
    selector: "node.shared-span.selected",
    style: {
      "border-color": "#ff9050",
    },
  },
];

// GSS node styles
export const gssNodeStyles: Stylesheet[] = [
  ...disableActiveStyles,
  {
    selector: "node",
    style: {
      ...baseNodeStyle,
      "background-color": nodeColors.nonterminal.bg,
      "border-color": nodeColors.nonterminal.border,
      height: 22,
      "padding-left": "8px",
      "padding-right": "8px",
    },
  },
  {
    selector: "node.current",
    style: {
      "border-width": 3,
      "border-color": nodeColors.nonterminal.border,
      "background-color": "#3d5a4d",
    },
  },
];

// SPPF edge styles (no labels)
export const edgeStyles: Stylesheet[] = [
  {
    selector: "edge",
    style: { ...baseEdgeStyle },
  },
  // Edges into a shared node (a node with several parents in the DAG), in
  // the pink of the s-expression's #N=/#N# sharing marks, so sharing reads
  // the same in both views. The selection styles below override it.
  {
    selector: "edge.shared",
    style: {
      "line-color": "#c586c0",
      "target-arrow-color": "#c586c0",
    },
  },
  {
    selector: "edge.edge-selected-nonterminal",
    style: {
      "line-color": nodeColors.nonterminal.selectedBorder,
      "target-arrow-color": nodeColors.nonterminal.selectedBorder,
    },
  },
  {
    selector: "edge.edge-selected-intermediate",
    style: {
      "line-color": nodeColors.intermediate.selectedBorder,
      "target-arrow-color": nodeColors.intermediate.selectedBorder,
    },
  },
  {
    selector: "edge.edge-selected-terminal",
    style: {
      "line-color": nodeColors.terminal.selectedBorder,
      "target-arrow-color": nodeColors.terminal.selectedBorder,
    },
  },
  {
    selector: "edge.edge-selected-lexical",
    style: {
      "line-color": nodeColors.lexical.selectedBorder,
      "target-arrow-color": nodeColors.lexical.selectedBorder,
    },
  },
  {
    selector: "edge.edge-selected-packed",
    style: {
      "line-color": nodeColors.packed.selectedBorder,
      "target-arrow-color": nodeColors.packed.selectedBorder,
    },
  },
  {
    selector: "edge.edge-clicked",
    style: {
      "line-color": "#999",
      "target-arrow-color": "#999",
    },
  },
  {
    selector: "edge.edge-selected-ambiguous",
    style: {
      "line-color": nodeColors.ambiguous.selectedBorder,
      "target-arrow-color": nodeColors.ambiguous.selectedBorder,
    },
  },
  // Edges from ambiguous nodes (shown in red)
  {
    selector: "edge.edge-ambiguous",
    style: {
      "line-color": nodeColors.ambiguous.border,
      "target-arrow-color": nodeColors.ambiguous.border,
    },
  },
];

// GSS edge styles (with labels)
export const gssEdgeStyles: Stylesheet = {
  selector: "edge",
  style: {
    ...baseEdgeStyle,
    label: "data(label)",
    "font-size": "9px",
    color: "#888",
    "text-rotation": "autorotate",
    "text-margin-y": -10,
  },
};

// Viewport state for preserving zoom/pan across re-renders
export interface Viewport {
  zoom: number;
  pan: { x: number; y: number };
}

// Graph creation options
export interface GraphOptions {
  container: HTMLElement;
  elements: ElementDefinition[];
  styles: Stylesheet[];
  // "sppf"/"gss" use dagre (general DAG layout). "tree" uses the cytoscape-tidytree
  // extension (van der Ploeg's linear-time Reingold-Tilford), far cheaper than
  // dagre on the near-tree-shaped parse-tree graph.
  layout?: "sppf" | "gss" | "tree";
  viewport?: Viewport;  // If provided, restore this viewport instead of auto-fitting
}

// Layout config for the parse-tree graph, shared by the initial build and the
// in-place reload (toggles) so a relayout matches the first layout. `fit` is
// overridden per call: the reload preserves the viewport on a toggle.
export const PARSE_TREE_LAYOUT = {
  name: "tidytree",
  direction: "TB",
  horizontalSpacing: 16,
  verticalSpacing: 30,
  nodeDimensionsIncludeLabels: true,  // nodes are label-sized
  fit: true,
  padding: 30,
};

// Node count past which the parse-tree graph switches from Canvas2D to the
// WebGL renderer. Canvas2D keeps text crisp but redraws on the CPU each frame,
// so a large tree pans more smoothly on the GPU even with softer atlas text.
export const PARSE_TREE_WEBGL_NODE_THRESHOLD = 1000;

// Node count past which the parse-tree graph is not drawn, and the view shows
// a message in its place. Building and laying out the graph blocks the page,
// and a host that parses on every edit builds it for every result. One build
// of a graph of this size was measured at about 100 ms in headless Chrome. The
// value is also PARSE_TREE_WEBGL_NODE_THRESHOLD, so a host that applies this
// limit draws the graph on Canvas2D, and the WebGL renderer serves the hosts
// that draw a graph of any size.
export const PARSE_TREE_GRAPH_MAX_NODES = 1000;

// Clamp the post-fit zoom to a readable band. Above the max, a tiny graph would
// blow up into huge nodes; below the min, a large graph would shrink into an
// unreadable speck. So a small graph fills the pane (up to the max), and a large
// one holds at the readable min and pans/scrolls instead. The max puts the 9px
// node labels at about 14px, the size of code text around the graph, so a small
// tree reads at the same size as a large one that just fits.
export const MAX_FIT_ZOOM = 1.6;
export const MIN_FIT_ZOOM = 0.5;
// Gap kept between the graph and the pane edges on fit, so nodes never touch the
// border. Small, since a short pane amplifies padding into a much smaller graph.
const FIT_PADDING = 12;

export function capZoom(cyInstance: Core) {
  const zoom = cyInstance.zoom();
  if (zoom > MAX_FIT_ZOOM) {
    cyInstance.zoom(MAX_FIT_ZOOM);
    cyInstance.center();
  } else if (zoom < MIN_FIT_ZOOM) {
    // The graph is bigger than the pane at a readable zoom: hold the floor and
    // show its top (the root), letting the rest pan into view.
    cyInstance.zoom(MIN_FIT_ZOOM);
    const bb = cyInstance.elements().boundingBox();
    cyInstance.pan({
      x: (cyInstance.width() - bb.w * MIN_FIT_ZOOM) / 2 - bb.x1 * MIN_FIT_ZOOM,
      y: FIT_PADDING - bb.y1 * MIN_FIT_ZOOM,
    });
  }
}

// Multiply a graph's zoom by a factor (zoom in/out controls)
export function adjustZoomGraph(graph: Core | null, factor: number) {
  if (graph) {
    graph.zoom(graph.zoom() * factor);
  }
}

// Fit a graph to its contents, then cap the zoom so small graphs don't over-zoom
export function resetViewGraph(graph: Core | null) {
  if (graph) {
    graph.fit(graph.elements(), FIT_PADDING);
    capZoom(graph);
  }
}

// The lowest zoom a parse tree opens at: one zoom-out step (1.2) below 1, which
// puts the 9px node labels at about 7.5px. Below it a tree is too small to
// read, so a tree that only fits the pane at a lower zoom opens at this one and
// pans instead.
export const READABLE_ZOOM = 1 / 1.2;

// The opening view of a parse tree: the whole tree when it fits at a readable
// zoom (capped above as in capZoom), otherwise READABLE_ZOOM with the top of the
// tree in view. A tree wider than the pane centers on its root.
export function openViewGraph(graph: Core | null) {
  if (!graph) return;
  graph.fit(graph.elements(), FIT_PADDING);
  const zoom = graph.zoom();
  if (zoom > MAX_FIT_ZOOM) {
    graph.zoom(MAX_FIT_ZOOM);
    graph.center();
  } else if (zoom < READABLE_ZOOM) {
    graph.zoom(READABLE_ZOOM);
    const bb = graph.elements().boundingBox();
    const root = graph.nodes().roots().first();
    const x = bb.w * READABLE_ZOOM > graph.width() && root.nonempty()
      ? root.position("x")
      : (bb.x1 + bb.x2) / 2;
    graph.pan({
      x: graph.width() / 2 - x * READABLE_ZOOM,
      y: FIT_PADDING - bb.y1 * READABLE_ZOOM,
    });
  }
}

// The Fit view control: the whole graph however small, since the reader asked
// for the overview. Only a tiny graph is held at MAX_FIT_ZOOM.
export function fitViewGraph(graph: Core | null) {
  if (!graph) return;
  graph.fit(graph.elements(), FIT_PADDING);
  if (graph.zoom() > MAX_FIT_ZOOM) {
    graph.zoom(MAX_FIT_ZOOM);
    graph.center();
  }
}

// The height a pane needs to show the whole graph at the zoom openViewGraph
// picks for the pane's current width. A host with a fixed-height pane can
// shrink it to a small graph instead of framing the graph with empty space.
export function fitHeightGraph(graph: Core): number {
  const bb = graph.elements().boundingBox();
  const widthZoom = (graph.width() - 2 * FIT_PADDING) / bb.w;
  const zoom = Math.max(READABLE_ZOOM, Math.min(MAX_FIT_ZOOM, widthZoom));
  return Math.ceil(bb.h * zoom + 2 * FIT_PADDING);
}

// Get current viewport from a graph instance
export function getViewport(cyInstance: Core): Viewport {
  return {
    zoom: cyInstance.zoom(),
    pan: cyInstance.pan(),
  };
}

// Edge selection class names
const EDGE_SELECTED_CLASSES = ['edge-selected-nonterminal', 'edge-selected-intermediate', 'edge-selected-terminal', 'edge-selected-lexical', 'edge-selected-packed', 'edge-selected-ambiguous', 'edge-clicked'];

// Get the appropriate edge selection class based on node type
function getEdgeClassForNode(node: cytoscape.NodeSingular): string {
  // Ambiguous nodes take priority for edge coloring
  if (node.data('ambiguous') || node.hasClass('ambiguous')) {
    return 'edge-selected-ambiguous';
  }
  const kind = node.data('kind');
  if (kind === 'Packed' || node.hasClass('packed')) {
    return 'edge-selected-packed';
  } else if (kind === 'Nonterminal' || node.hasClass('nonterminal')) {
    return 'edge-selected-nonterminal';
  } else if (kind === 'Intermediate' || node.hasClass('intermediate')) {
    return 'edge-selected-intermediate';
  } else if (kind === 'Terminal' || node.hasClass('terminal') || node.hasClass('literal')) {
    return 'edge-selected-terminal';
  } else if (kind === 'Token' || node.hasClass('token')) {
    return 'edge-selected-lexical';
  }
  return 'edge-selected-nonterminal'; // default
}

// Highlight outgoing edges of a selected node
export function highlightOutgoingEdges(cy: Core, nodeId: string) {
  const node = cy.getElementById(nodeId);
  if (node.empty()) return;

  const edgeClass = getEdgeClassForNode(node);
  highlightEdges(cy, node.outgoers('edge'), edgeClass);
}

// The scratch key of the ids of the edges that have a selection class. The
// functions below are the only code that adds these classes, so clearing them
// takes time in the number of highlighted edges and not in the size of the
// graph. A host clears the highlights on every edit of the input. The ids are
// kept and not the edges, because a host that rebuilds the graph replaces an
// edge with a new one of the same id.
const HIGHLIGHTED_EDGES = "_highlightedEdges";

function highlightEdges(cy: Core, edges: cytoscape.EdgeCollection, edgeClass: string) {
  edges.addClass(edgeClass);
  let highlighted: Set<string> | undefined = cy.scratch(HIGHLIGHTED_EDGES);
  if (!highlighted) {
    highlighted = new Set();
    cy.scratch(HIGHLIGHTED_EDGES, highlighted);
  }
  for (const edge of edges) highlighted.add(edge.id());
}

// Clear all edge selection highlighting
export function clearEdgeHighlights(cy: Core) {
  const highlighted: Set<string> | undefined = cy.scratch(HIGHLIGHTED_EDGES);
  if (!highlighted) return;
  for (const id of highlighted) cy.getElementById(id).removeClass(EDGE_SELECTED_CLASSES);
  cy.removeScratch(HIGHLIGHTED_EDGES);
}

// Highlight a single clicked edge
export function highlightClickedEdge(cy: Core, edgeId: string) {
  clearEdgeHighlights(cy);
  highlightEdges(cy, cy.getElementById(edgeId), 'edge-clicked');
}

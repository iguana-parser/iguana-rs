<script module lang="ts">
  // The CodeMirror editor loads on demand. ParseView loads it when it mounts,
  // and a host calls preloadEditor to start the download sooner.
  const loadCodeMirror = () => import("./CodeMirrorEditor.svelte");

  export function preloadEditor() {
    void loadCodeMirror();
  }
</script>

<script lang="ts">
  import type { Highlight, ParseError, ParserBackend, Span } from "./backend";
  import type * as monaco from "monaco-editor";
  import { tick, untrack, type Snippet } from "svelte";
  import { ChevronDown, ChevronRight, CornerRightUp, FoldVertical, UnfoldVertical, SlidersHorizontal, Copy, ClipboardCheck, Play } from "lucide-svelte";
  import type { Core } from "cytoscape";
  import {
    sppfNodeStyles,
    edgeStyles,
    adjustZoomGraph,
    openViewGraph,
    fitViewGraph,
    setupGraphTooltip,
    highlightOutgoingEdges,
    clearEdgeHighlights,
    highlightClickedEdge,
    PARSE_TREE_LAYOUT,
    PARSE_TREE_WEBGL_NODE_THRESHOLD,
    PARSE_TREE_GRAPH_MAX_NODES,
  } from "./graph-styles";
  import { createGraphControls } from "./graph-controls";
  import { type OpenRows, openRows, rowsToOpen } from "./tree-expansion";
  import { LatestQueue } from "./latest-queue";
  import {
    GraphCollapseManager,
    buildParseTreeElements,
    buildDisplayGraph,
    layoutIsLexical,
    tokenAt,
    type DisplayOptions,
    type ParseTreeData as ParseTree,
    type ParseTreeNodeData as ParseTreeNode,
  } from "./parse-tree-graph";
  import { downloadPng } from "./png";
  import { TextPositions } from "./text-positions";
  import { onThemeChange, themeGraphStyles } from "./theme";
  import NonterminalPicker from "./NonterminalPicker.svelte";
  import "./graph.css";
  import "./parse-view.css";

  // ParseTree / ParseTreeNode (the DAG to_json emits) and the display transform
  // are shared with the graph and web viewer, so they live in parse-tree-graph.

  // Hierarchical tree node for tree view
  interface TreeNode {
    id: number;
    label: string;
    // The label of the node's alternative, without its `#`.
    alternativeLabel?: string;
    kind: "Nonterminal" | "Token" | "Amb";
    start: number;
    end: number;
    // The key of the node's place in the tree (tree-expansion.ts).
    pathKey: number;
    children: TreeNode[];
    // A reference to a node already shown in full elsewhere (the parse tree is a
    // DAG: an ambiguous sub-forest can be shared between parents). Reference nodes
    // carry no children and link back to the definition instead of re-expanding it.
    ref?: boolean;
    // Unique per row. The definition uses `n${id}`; each reference gets its own
    // `ref-${id}-${n}`, so selecting a reference highlights only that row, not the
    // definition that shares its node id.
    key: string;
  }

  // A node of the interactive s-expression, mirroring to_sexpr's structure. A node
  // shared in the ambiguity DAG carries `shareLabel` at its first occurrence (printed
  // `#N=`) and becomes a `ref` (printed `#N#`) at later occurrences.
  interface SexprNode {
    id: number;
    label: string;
    kind: ParseTreeNode["kind"];
    start: number;
    end: number;
    children: SexprNode[];
    shareLabel?: number;
    ref?: number;
  }

  interface Props {
    backend: ParserBackend | null;
    parserName: string | null;
    buildStatus: "none" | "success" | "error";
    nonterminals: string[];
    startNonterminal: string | null;
    inputText: string;
    leftPanelWidth: number;
    // Split orientation. "horizontal" (default) places the input panel left of the
    // result and sizes it by width; "vertical" stacks input over result and sizes
    // it by height. leftPanelWidth is the input panel's size along the split axis
    // in both cases.
    orientation?: "horizontal" | "vertical";
    // Which result views to expose as tabs, in order; a single view hides the tab
    // bar. Defaults to all three.
    views?: Array<"tree" | "graph" | "sexpr">;
    // The input editor: the CodeMirror editor by default, or the Monaco editor
    // (InputEditor) that a host passes. ParseView does not import Monaco, so a
    // host without this prop does not bundle it.
    inputEditor?: typeof import("./InputEditor.svelte").default;
    // How a parse starts. "button" (default) parses when the user presses ▶.
    // "auto" parses once the parser is ready and again after each edit, and
    // hides ▶. An edit made while a parse runs is parsed when that parse
    // finishes, so "auto" suits a backend whose parse does not block the page.
    parseTrigger?: "button" | "auto";
    // Flash the tree row that a click or selection in the input reveals. True by
    // default; the web viewer sets it false and keeps only the jump.
    flashOnReveal?: boolean;
    // Show the "Export as PNG" control in the graph toolbar. True by default;
    // the web viewer sets it false.
    exportable?: boolean;
    // The largest parse tree, in nodes, that the Graph tab draws while
    // parseTrigger is "auto". A larger tree gets a message in place of the
    // graph. With "button" a parse is asked for, and its graph is drawn at any
    // size. Defaults to PARSE_TREE_GRAPH_MAX_NODES.
    graphMaxNodes?: number;
    // Host controls at the right end of the result tabs (the standalone web
    // viewer's theme toggle). Shown only while the tabs are, so with more than
    // one view.
    tabActions?: Snippet;
    isProfiling?: boolean;
    // Host-specific hooks. Terrarium passes these; the web viewer omits them, so the
    // corresponding chrome (status bar, output log, profiling, graph pop-out) is dropped.
    onStatus?: (message: string, type?: "info" | "error" | "success", tooltip?: string) => void;
    // Fired at the start of each parse, before the result is known, so the host
    // can clear transient per-parse UI (Terrarium clears the unexpected-error banner).
    onParseStart?: () => void;
    onLogCommand?: (cmd: string) => void;
    onLogOutput?: (text: string) => void;
    onLogError?: (text: string) => void;
    // Fired when the parser crashed rather than failing to parse, so the host can
    // surface an unexpected-error notice (Terrarium shows a banner with a way to
    // save the log). The web viewer omits it and falls back to the status hook.
    onUnexpectedError?: (detail: string) => void;
    onProfile?: () => void;
    onPopOut?: () => void;
    // Exports the parse-tree graph as a PNG. Defaults to a browser download;
    // Terrarium injects a native save dialog.
    onExportPng?: (graph: Core | null, defaultName: string) => void;
    // Fired when the visible parse tree changes, so a host that popped the graph
    // out into its own window can re-send the data.
    onParseTreeChange?: () => void;
    // Fired once, when the input editor and the first result are on screen, or
    // the editor alone when parseTrigger is "button" or there is no start
    // nonterminal, since nothing is parsed then. A host can keep the view
    // hidden until then and show it in one step rather than as its parts load.
    onReady?: () => void;
    startVerticalDrag?: (e: MouseEvent) => void;
    // Cursor, scroll, and selection of the input editor, threaded through so the
    // host can preserve it across mode switches that remount this component.
    initialInputViewState?: monaco.editor.ICodeEditorViewState | null;
    onInputViewState?: (state: monaco.editor.ICodeEditorViewState | null) => void;
  }

  let {
    backend,
    parserName,
    buildStatus,
    nonterminals,
    startNonterminal = $bindable(null),
    inputText = $bindable(""),
    leftPanelWidth,
    orientation = "horizontal",
    views = ["tree", "graph", "sexpr"],
    inputEditor,
    parseTrigger = "button",
    flashOnReveal = true,
    exportable = true,
    graphMaxNodes = PARSE_TREE_GRAPH_MAX_NODES,
    tabActions,
    isProfiling = false,
    onStatus,
    onParseStart,
    onLogCommand,
    onLogOutput,
    onLogError,
    onUnexpectedError,
    onReady,
    onProfile,
    onPopOut,
    onExportPng,
    onParseTreeChange,
    startVerticalDrag,
    initialInputViewState,
    onInputViewState,
  }: Props = $props();

  // Convert the (already display-transformed) flat DAG to a hierarchical tree.
  // Returns the root plus a parent map: each node's parent in the tree as
  // actually rendered, so the reveal walk expands exactly the chain that leads
  // to where a node is shown in full.
  function buildTree(parseTree: ParseTree): { root: TreeNode | null; parentMap: Map<number, number> } {
    const parentMap = new Map<number, number>();
    if (parseTree.nodes.length === 0) return { root: null, parentMap };

    // Build adjacency list from edges
    const childrenMap = new Map<number, number[]>();

    for (const edge of parseTree.edges) {
      if (!childrenMap.has(edge.src)) childrenMap.set(edge.src, []);
      childrenMap.get(edge.src)!.push(edge.dest);
    }

    const rootNode = parseTree.nodes[0];
    if (!rootNode) return { root: null, parentMap };

    // Build node lookup for efficient access
    const nodeMap = new Map(parseTree.nodes.map(n => [n.id, n]));

    // A node reachable from several parents (shared in the ambiguity DAG) is shown
    // in full at its first occurrence; later occurrences become reference nodes so
    // the shared sub-forest is not re-expanded into a tree.
    const seen = new Set<number>();
    let refCounter = 0;

    // Build tree recursively. `parentId` is the node this subtree hangs under,
    // or null at the root.
    function buildSubtree(nodeId: number, parentId: number | null): TreeNode {
      const node = nodeMap.get(nodeId)!;
      // A tree without keys uses the node ids as keys. An id identifies a row
      // only while the same tree is filtered again (setDisplayOptions).
      const pathKey = node.path_key ?? node.id;
      if (seen.has(nodeId)) {
        return { id: node.id, label: node.label, alternativeLabel: node.alternative_label, kind: node.kind, start: node.start, end: node.end, pathKey, children: [], ref: true, key: `ref-${nodeId}-${refCounter++}` };
      }
      seen.add(nodeId);
      if (parentId !== null) parentMap.set(node.id, parentId);
      const childIds = childrenMap.get(nodeId) || [];
      return {
        id: node.id,
        label: node.label,
        alternativeLabel: node.alternative_label,
        kind: node.kind,
        start: node.start,
        end: node.end,
        pathKey,
        children: childIds.map(childId => buildSubtree(childId, nodeId)),
        key: `n${node.id}`,
      };
    }

    return { root: buildSubtree(rootNode.id, null), parentMap };
  }

  // Outermost Amb spans. An Amb is outermost when no enclosing parse-tree
  // node is also an Amb. Used to drive Monaco warning markers without
  // doubling up for nested ambiguities under the same span.
  function collectOutermostAmbs(parseTree: ParseTree): Span[] {
    if (parseTree.nodes.length === 0) return [];
    const childrenMap = new Map<number, number[]>();
    for (const edge of parseTree.edges) {
      if (!childrenMap.has(edge.src)) childrenMap.set(edge.src, []);
      childrenMap.get(edge.src)!.push(edge.dest);
    }
    const nodeMap = new Map(parseTree.nodes.map(n => [n.id, n]));
    const root = parseTree.nodes[0];
    if (!root) return [];
    const out: Span[] = [];
    const visited = new Set<number>();
    function visit(id: number) {
      if (visited.has(id)) return;
      visited.add(id);
      const node = nodeMap.get(id)!;
      if (node.kind === "Amb") {
        out.push({ left_extent: node.start, right_extent: node.end });
        return;
      }
      for (const childId of childrenMap.get(id) ?? []) visit(childId);
    }
    visit(root.id);
    return out;
  }

  // Tabs: the tree view, the graph view, and the interactive s-expression.
  // Initial view only; `views` is fixed for the component's life (set from the
  // host once), so capture it without making activeTab track it.
  let activeTab = $state<"tree" | "graph" | "sexpr">(untrack(() => views[0] ?? "tree"));

  // Show spans on tree rows and in graph labels. False by default, driven by the
  // "Spans" checkbox in the Show menu. Label-only, so unlike the structural
  // toggles below it does not pass through buildDisplayGraph.
  let showSpans = $state(false);

  // Show the label of a node's alternative on the tree rows, such as #Add
  // after Expr. True by default, driven by the "Labels" checkbox in the Show
  // menu. It changes only the tree rows, so the menu has the checkbox only in
  // the Tree tab.
  let showLabels = $state(true);

  // Whether the Show menu (the parse tree display toggles) is open.
  let viewMenuOpen = $state(false);

  // Presentation toggles. Whitespace, empties, and wrappers are hidden, as
  // with the runtime's `DisplayOptions::simplified`, and comments are shown.
  let displayOptions = $state<DisplayOptions>({
    showWhitespace: false,
    showComments: true,
    showEmpty: false,
    showWrappers: false,
  });

  // Whether the layout of the grammar is a lexical rule (`layoutIsLexical`),
  // as the last tree that tells it says. The Show menu then has one Layout
  // checkbox in place of Whitespace and Comments.
  let lexicalLayout = $state(false);

  // The display options that the tree is shown with. A lexical layout is
  // shown only with both of its options, so that a backend is not asked for
  // layout tokens that are then left out.
  let shownOptions = $derived.by(() => {
    if (!lexicalLayout) return displayOptions;
    const showLayout = displayOptions.showWhitespace && displayOptions.showComments;
    return { ...displayOptions, showWhitespace: showLayout, showComments: showLayout };
  });

  // The input of the parse that the views show.
  let parsedInput = $state<string | null>(null);

  // Parse Tree data: the DAG of the backend, and the display DAG the three
  // tabs render (layout/empties/wrappers resolved). A backend gives either the
  // raw DAG from to_json or the display DAG itself (parseTreeIsDisplayTree).
  // For the raw DAG, shownOptions drives the transform here, and a toggle
  // does not parse again. For the display DAG, a toggle parses again.
  let parseTree = $state.raw<ParseTree | null>(null);
  // The input that parseTree is the tree of. It is not parsedInput, which
  // changes before the tree does.
  let parseTreeText = "";
  let parseTreeIsDisplayTree = $state(false);
  let displayTree = $derived(
    !parseTree || parseTreeIsDisplayTree
      ? parseTree
      : buildDisplayGraph(parseTree, shownOptions, parseTreeText),
  );
  // The ambiguities of the whole tree from the backend that gave the display
  // DAG. For the raw DAG they are collected here.
  let parseTreeAmbiguities = $state.raw<Span[] | null>(null);
  // The ambiguous spans as the input editor marks them. The tree shows what
  // the derivations of an ambiguity are.
  let ambiguityWarnings = $derived(
    !parseTree
      ? []
      : (parseTreeAmbiguities ?? collectOutermostAmbs(parseTree)).map((span) => ({
          start: span.left_extent,
          end: span.right_extent,
          message: "Ambiguous",
        })),
  );
  // While every edit parses, the graph of a tree past graphMaxNodes is not
  // drawn. The nodes are counted before any of the graph is built.
  let graphTooLarge = $derived(
    parseTrigger === "auto" && (displayTree?.nodes.length ?? 0) > graphMaxNodes,
  );
  // svelte-ignore non_reactive_update
  let parseTreeContainer: HTMLDivElement;
  let parseTreeCy: Core | null = null;
  const parseTreeCollapseManager = new GraphCollapseManager();
  // The Cytoscape instance is kept alive across tab switches and reused on most
  // parses. `graphDirty` marks its elements stale (new parse or a view-options/
  // span toggle), so the next time the graph tab is shown it reloads instead of
  // just resizing. A plain flag, not reactive: the graph $effect reacts to activeTab.
  let graphDirty = true;

  // Signature of what the graph last rendered (node/edge set + labels + showSpans).
  // A Show toggle only rebuilds when this changes, so a no-op toggle — e.g. hiding
  // empty nodes when there are none — doesn't redraw and flicker. Set on every build.
  let lastGraphSig: string | null = null;

  // The renderer the live parse-tree graph was built with (`{ webgl }`), read off
  // the instance for the WebGL badge. Null until the graph is first built.
  let graphRenderer = $state<{ webgl: boolean } | null>(null);

  // Parse tree node selection (for highlighting span in input)
  let parseTreeSelectedSpan = $state<{ start: number; end: number } | null>(null);
  let parseTreeSelectedNodeId = $state<string | null>(null);
  // The selected tree row, keyed per row (TreeNode.key) so a reference and its
  // definition (which share a node id) highlight independently. Cross-view
  // highlighting (input span, graph node) still keys on parseTreeSelectedNodeId.
  let selectedTreeRowKey = $state<string | null>(null);

  // The tree view plus its parent map, rebuilt whenever the display tree changes.
  // The reveal walk reads the parent map (also from the s-expr and graph tabs),
  // so it travels with the tree rather than living in a side-effect-filled map.
  let treeBuild = $derived(displayTree ? buildTree(displayTree) : null);
  let treeRoot = $derived(treeBuild?.root ?? null);
  let expandedNodes = $state(new Set<number>());
  // The largest tree, in display nodes, that a new parse opens fully.
  const TREE_EXPAND_ALL_MAX_NODES = 200;
  // svelte-ignore non_reactive_update
  let treeContainerEl: HTMLDivElement;
  // svelte-ignore non_reactive_update
  let inputEditorRef: { focus: () => void; collapseSelection: () => void } | undefined;

  let CodeMirrorEditorComp = $state<typeof import("./CodeMirrorEditor.svelte").default | null>(null);
  // Set when the editor's module could not be loaded, so the view still counts
  // as ready (onReady) and shows the rest.
  let editorLoadFailed = $state(false);
  $effect(() => {
    if (!inputEditor && !CodeMirrorEditorComp && !editorLoadFailed) {
      loadCodeMirror().then(
        (m) => (CodeMirrorEditorComp = m.default),
        (e) => {
          console.error("[iguana] failed to load the editor:", e);
          editorLoadFailed = true;
        },
      );
    }
  });

  // Interactive s-expression, derived from the same display tree as the other tabs.
  let sexprRoot = $derived(displayTree ? buildSexprModel(displayTree) : null);
  // The node whose subtree was last copied, cleared on a timer to flash the icon.
  let copiedSexprKey = $state<number | null>(null);
  // The s-expression node currently under the pointer. Only its row mounts the
  // copy button, so we never instantiate one lucide icon per node.
  let hoveredSexprId = $state<number | null>(null);
  // Collapsed s-expression nodes (empty = fully expanded), with the ids of the
  // tree's rows. A new parse opens the s-expression as far as it opens the tree.
  let sexprCollapsed = $state(new Set<number>());
  // svelte-ignore non_reactive_update
  let sexprContainerEl: HTMLDivElement;

  // Parse error for input editor markers
  let parseError = $state<ParseError | null>(null);
  // The highlighting of the last parsed text. `$state.raw`, because a parse
  // replaces it whole, and a deep proxy over every highlight costs memory and
  // time on a large input.
  let inputSyntax = $state.raw<{ text: string; highlights: Highlight[] } | null>(null);
  // An unexpected error (the parser crashed or could not run), shown under the
  // input for hosts without a status bar (onStatus). A parse failure needs no
  // such line: the editor shows its message at the failing line.
  let failureText = $state<string | null>(null);

  let parseTreeTooltipCleanup: (() => void) | null = null;

  function buildGraphElements() {
    return buildParseTreeElements(displayTree!, showSpans);
  }

  // A cheap fingerprint of what the graph renders: the node set (id/kind/label),
  // the edge set, and showSpans (which changes labels). Two toggles that leave all
  // of these equal produce the same drawing, so we can skip the rebuild.
  function graphSignature(): string {
    if (!displayTree) return "";
    const nodes = displayTree.nodes
      .map((n) => `${n.id}:${n.kind}:${n.label}`)
      .join(",");
    const edges = displayTree.edges.map((e) => `${e.src}>${e.dest}`).join(",");
    return `${showSpans ? 1 : 0}|${nodes}|${edges}`;
  }

  // Shared by every Show toggle: rebuild and re-fit the graph only when the toggle
  // actually changes what it draws. A no-op toggle (e.g. hiding empty nodes when
  // there are none) leaves the signature unchanged, so nothing redraws or flickers.
  function refreshGraphAfterToggle() {
    if (!parseTree || graphTooLarge || graphSignature() === lastGraphSig) return;
    if (activeTab === "graph") rebuildAndFitGraph();
    else graphDirty = true; // rebuild lazily when the graph tab is next shown
  }


  function graphStyles() {
    return themeGraphStyles([...sppfNodeStyles, ...edgeStyles]);
  }

  // The graph is drawn on a canvas, so it does not follow the host's CSS on its
  // own; restyle it when the theme changes.
  $effect(() => onThemeChange(() => parseTreeCy?.style(graphStyles())));

  // Cytoscape and its tidytree layout load the first time the Graph tab is
  // shown, so a host that opens on another tab does not download them at
  // startup. A host that registers tidytree itself is unaffected, because
  // registering a layout again replaces the earlier registration.
  let createGraph = $state.raw<typeof import("./create-graph").createGraph | null>(null);
  let graphLibraryRequested = false;
  async function loadGraphLibrary() {
    if (graphLibraryRequested) return;
    graphLibraryRequested = true;
    try {
      const [{ default: cytoscape }, { default: tidytree }, graph] = await Promise.all([
        import("cytoscape"),
        import("cytoscape-tidytree"),
        import("./create-graph"),
      ]);
      cytoscape.use(tidytree);
      createGraph = graph.createGraph;
    } catch (e) {
      // The next visit to the Graph tab retries.
      graphLibraryRequested = false;
      console.error("[iguana] failed to load the graph library:", e);
    }
  }

  // Create the Cytoscape instance once and wire its event handlers. The handlers
  // are delegated on the instance (by 'node'/'edge' selector), so they keep
  // working across the element swaps reloadGraph does — no need to re-bind.
  function buildGraph() {
    if (!parseTree || !parseTreeContainer || !createGraph) return;
    parseTreeCollapseManager.reset();

    parseTreeCy = createGraph({
      container: parseTreeContainer,
      elements: buildGraphElements(),
      styles: graphStyles(),  // SPPF styles (nonterminal/token), in the host's colors
      layout: 'tree',  // cytoscape-tidytree (see PARSE_TREE_LAYOUT)
    });
    graphRenderer = parseTreeCy.scratch("_renderer");

    parseTreeCollapseManager.setCy(parseTreeCy);
    parseTreeTooltipCleanup = setupGraphTooltip(parseTreeCy, parseTreeContainer);

    // Double-click: collapse/expand
    parseTreeCy.on('dbltap', 'node', (event) => {
      parseTreeCollapseManager.toggleCollapse(event.target.id());
    });

    // Click a node: select it, highlight its span and outgoing edges
    parseTreeCy.on('tap', 'node', (event) => {
      const node = event.target;
      const start = node.data('start');
      const end = node.data('end');
      if (start !== undefined && end !== undefined) {
        parseTreeSelectedSpan = { start, end };
        inputEditorRef?.collapseSelection();
      }
      if (parseTreeSelectedNodeId) {
        parseTreeCy?.getElementById(parseTreeSelectedNodeId).removeClass('selected');
      }
      if (parseTreeCy) {
        clearEdgeHighlights(parseTreeCy);
        parseTreeSelectedNodeId = node.id();
        node.addClass('selected');
        highlightOutgoingEdges(parseTreeCy, node.id());
      }
    });

    // Click the background: clear selection
    parseTreeCy.on('tap', (event) => {
      if (event.target === parseTreeCy) {
        parseTreeSelectedSpan = null;
        if (parseTreeSelectedNodeId && parseTreeCy) {
          parseTreeCy.getElementById(parseTreeSelectedNodeId).removeClass('selected');
          parseTreeSelectedNodeId = null;
        }
        if (parseTreeCy) clearEdgeHighlights(parseTreeCy);
      }
    });

    // Click an edge: highlight it
    parseTreeCy.on('tap', 'edge', (event) => {
      const edge = event.target;
      if (parseTreeSelectedNodeId && parseTreeCy) {
        parseTreeCy.getElementById(parseTreeSelectedNodeId).removeClass('selected');
        parseTreeSelectedNodeId = null;
      }
      parseTreeSelectedSpan = null;
      if (parseTreeCy) highlightClickedEdge(parseTreeCy, edge.id());
    });

    graphDirty = false;
  }

  // Swap fresh elements onto the existing instance and relayout, reusing the same
  // Cytoscape instance — no teardown, so repeated toggles don't churn it. The
  // caller frames the view (rebuildAndFitGraph fits to the panel); here we only
  // rebuild, re-apply the current selection, and force a redraw.
  function reloadGraph() {
    if (!parseTreeCy || !parseTree) return;
    parseTreeCollapseManager.reset();

    parseTreeCy.elements().remove();
    parseTreeCy.add(buildGraphElements());
    parseTreeCy.layout({ ...PARSE_TREE_LAYOUT, fit: true } as any).run();

    // Re-apply the cross-view selection to the matching node, if it survived.
    if (parseTreeSelectedNodeId) {
      const node = parseTreeCy.getElementById(parseTreeSelectedNodeId);
      if (node.length > 0) {
        node.addClass('selected');
        highlightOutgoingEdges(parseTreeCy, parseTreeSelectedNodeId);
      }
    }
    // On the WebGL path (a large tree, see PARSE_TREE_WEBGL_NODE_THRESHOLD) a
    // relayout doesn't repaint edge buffers until the next viewport change, so
    // the edges vanish until you pan or select. resize() forces a full redraw and
    // brings them back immediately. Harmless on the Canvas2D path.
    parseTreeCy.resize();
    graphDirty = false;
  }

  // Destroy the parse-tree graph instance and its container wheel listener (which
  // cy.destroy() does not remove). Called on a parse that crosses the renderer
  // threshold so the next build re-picks Canvas2D vs WebGL; toggles and tab
  // switches reuse the instance instead.
  function teardownParseTreeGraph() {
    if (!parseTreeCy) return;
    parseTreeCy.scratch("_disposeWheel")?.();
    parseTreeTooltipCleanup?.();
    parseTreeTooltipCleanup = null;
    parseTreeCy.destroy();
    parseTreeCy = null;
    graphRenderer = null;
  }

  // Build the instance the first time, reload it afterwards.
  function loadGraph() {
    if (parseTreeCy) reloadGraph();
    else buildGraph();
  }

  // Rebuild the graph's elements for the current view and fit the whole tree to
  // the panel. This is the fresh-parse framing, shared by the graph $effect and
  // every Show toggle so a toggle reframes exactly like a new parse. The rAF
  // re-fit is needed because a just-unhidden flex pane hasn't reached its final
  // size on the first tick, so the initial fit would land on a too-small box.
  function rebuildAndFitGraph() {
    loadGraph();
    lastGraphSig = graphSignature();
    requestAnimationFrame(() => {
      if (parseTreeCy && activeTab === "graph") {
        parseTreeCy.resize();
        openViewGraph(parseTreeCy);
      }
    });
  }

  // The graph view stays mounted across tab switches, so the instance is built
  // once per parse rather than rebuilt on every visit. When the graph tab is
  // shown: reload if its elements are stale, otherwise just resize (the container
  // was display:none while hidden, so Cytoscape needs to re-read its size).
  $effect(() => {
    if (activeTab === "graph" && parseTree) {
      if (graphTooLarge) {
        untrack(teardownParseTreeGraph);
        return;
      }
      if (!createGraph) {
        loadGraphLibrary();
        return;
      }
      afterPaint(() => {
        if (!parseTreeContainer || activeTab !== "graph" || !parseTree || graphTooLarge) return;
        // Stale elements (new parse or a view toggle) rebuild and re-fit to the
        // panel; revisiting the tab with fresh elements only resizes, keeping the
        // user's zoom/pan.
        if (graphDirty || !parseTreeCy) rebuildAndFitGraph();
        else parseTreeCy.resize();
      });
    }
  });

  // Runs `work` after the browser has painted the current state. A new result
  // is shown in steps this way: the colors of the input, then the tree, then
  // the graph, so a step that blocks the page does not delay the steps before
  // it.
  function afterPaint(work: () => void) {
    requestAnimationFrame(() => setTimeout(work, 0));
  }

  // The shared control strip (createGraphControls) renders into the graph
  // container while a tree is shown, so the buttons match the tree widget
  // and any other host. Pop out appears only when the host provides the hook.
  $effect(() => {
    if (!parseTree || !parseTreeContainer || graphTooLarge) return;
    return createGraphControls(parseTreeContainer, {
      zoomIn,
      zoomOut,
      fit: fitGraph,
      exportPng: exportable ? exportGraph : undefined,
      popOut: onPopOut,
    });
  });

  // A request to parse an input. It holds the backend, the input, and the
  // start symbol of the moment it was made, because it can wait for a running
  // parse while the user edits the input.
  interface ParseRequest {
    seq: number;
    backend: ParserBackend;
    text: string;
    startNonterminal: string;
    options: DisplayOptions;
  }

  // The number of the newest parse request. The result of an older request is
  // discarded, because the views would otherwise show a tree for input that the
  // user has already edited.
  let parseSeq = 0;

  // One parse runs at a time. Of the requests made while it runs, only the
  // newest is parsed next.
  const parseQueue = new LatestQueue<ParseRequest>(runParse);

  let autoParse = $derived(parseTrigger === "auto");

  // Reported to onReady once.
  let readyReported = false;
  $effect(() => {
    const editorShown = inputEditor != null || CodeMirrorEditorComp != null || editorLoadFailed;
    const resultShown = parseTrigger === "button" || !startNonterminal || parsedInput !== null;
    if (readyReported || !onReady || !editorShown || !resultShown) return;
    readyReported = true;
    tick().then(onReady);
  });

  // A parse failure, laid out for the result pane the way the runtime's
  // ParseError::render prints it: the position, the failing line with a caret
  // under the span, and the message. Positions come from the input the parse
  // ran on, not the current one, which may have changed since. The line is
  // sliced at columns in UTF-16, because a JavaScript string is UTF-16, and the
  // reported column and the caret are in characters, as the runtime's are.
  let errorReport = $derived.by(() => {
    if (!parseError || parsedInput == null) return null;
    const text = parsedInput;
    const positions = new TextPositions(text);
    const [startLine, startColumn] = positions.position(parseError.span.left_extent);
    const [endLine, endColumn] = positions.position(parseError.span.right_extent);
    positions.free();
    const source = text.split("\n")[startLine] ?? "";
    const line = startLine + 1;
    const before = Array.from(source.slice(0, startColumn));
    // A span past the end of its line is cut at the line end.
    const spanEnd = endLine === startLine ? endColumn : source.length;
    const spanned = Array.from(source.slice(startColumn, spanEnd)).length;
    return {
      line,
      column: before.length + 1,
      source,
      // Tabs stay tabs so the caret lines up under them.
      pad: before.map((c) => (c === "\t" ? "\t" : " ")).join(""),
      // An empty span still draws one caret; a span past the line end stops there.
      caret: "^".repeat(Math.max(1, spanned)),
      gutter: " ".repeat(String(line).length),
      message: parseError.message,
    };
  });

  // Exported so the page-level Cmd+P keybinding can fire the same parse via bind:this.
  export function parse() {
    requestParse(false);
  }

  // An auto-parse keeps the current tree and error until the result arrives, so
  // the result replaces them without a blank frame. A manual parse clears them
  // first.
  function requestParse(auto: boolean) {
    if (!backend || buildStatus !== "success" || !startNonterminal) return;
    // The tree of the first parse after the input was emptied opens as a
    // first tree (openTreeRows).
    if (inputEmptied) {
      inputEmptied = false;
      savedOpenRows = null;
    } else if (!auto) {
      saveOpenRows();
    }
    if (!auto) {
      parseTree = null;
      parseTreeSelectedSpan = null;
      parseError = null;
      failureText = null;
    }
    const options = { ...shownOptions };
    lastRequest = { seq: ++parseSeq, backend, text: inputText, startNonterminal, options };
    parseQueue.submit(lastRequest);
  }

  // The newest request, which a change of the display options parses again.
  let lastRequest: ParseRequest | null = null;

  // Parses the input of the newest request again with the current display
  // options, for a backend that applies them. The input is the one that was
  // parsed, and not the text of the editor, which the user may have changed
  // without asking for a parse.
  function parseAgainWithDisplayOptions() {
    if (!lastRequest) return;
    lastRequest = { ...lastRequest, seq: ++parseSeq, options: { ...shownOptions } };
    parseQueue.submit(lastRequest);
  }

  async function runParse(request: ParseRequest) {
    const { seq, text } = request;
    onStatus?.("Parsing...", "info");
    onParseStart?.();
    onLogCommand?.(`${parserName} <input> --start ${request.startNonterminal}`);

    const result = await request.backend.parse(text, request.startNonterminal, request.options);
    // A newer request was made while this parse ran, and its result owns the views.
    if (seq !== parseSeq) return;

    // A result with a tree replaces the previous result when the tree is
    // loaded, which is after a paint. Clearing the previous error before that
    // would leave the pane empty in between.
    const loadsTree =
      !("error" in result) &&
      result.summary != null &&
      (result.treeJson != null || result.displayTree != null);
    if (!loadsTree) resetParseResult(text, null);

    if ("error" in result) {
      // The parser could not be run at all (missing binary, spawn failure): an
      // unexpected error, surfaced like a crash rather than a parse failure.
      reportUnexpectedError(result.error);
      clearParseTree();
      inputSyntax = null;
      return;
    }

    const { summary, unexpected_error, treeJson, highlights } = result;
    const { displayTree: resultDisplayTree, ambiguities } = result;
    if (highlights) inputSyntax = { text, highlights };
    if (summary == null) {
      // The parser crashed or produced no result; not a parse failure. Surface it
      // honestly and let the host offer to save the log.
      reportUnexpectedError(unexpected_error ?? "An unexpected error occurred.");
    } else if (summary.error == null) {
      const totalMs = (summary.parse_ms ?? 0) + (summary.tree_construction_ms ?? 0);
      const durationStr = summary.parse_ms != null ? ` (${totalMs}ms)` : "";
      onLogOutput?.(`Parse successful${durationStr}`);
      const tooltip = summary.parse_ms != null
        ? `Parse: ${summary.parse_ms}ms\nTree construction: ${summary.tree_construction_ms ?? '?'}ms`
        : undefined;
      onStatus?.(`Parse successful${durationStr}`, "success", tooltip);
    } else {
      // Expected parse failure: the input does not match the grammar. The input
      // editor places the marker; the log line states the span offsets.
      if (!loadsTree) parseError = summary.error;
      const { span, message } = summary.error;
      onLogError?.(`Parse error at ${span.left_extent}..${span.right_extent}: ${message}`);
      onStatus?.("Parse failed", "error");
    }

    // An unexpected error means the parser crashed, so any partial tree it wrote
    // is unreliable; do not render it.
    if (loadsTree) {
      // The colors of the input are painted before the tree is loaded, since
      // loading a large tree blocks the page.
      const error = summary?.error ?? null;
      afterPaint(() => {
        if (seq !== parseSeq) return;
        resetParseResult(text, error);
        if (resultDisplayTree) {
          loadParseTree({ displayTree: resultDisplayTree, ambiguities: ambiguities ?? [] }, text);
        } else if (treeJson != null) {
          loadParseTree({ treeJson }, text);
        }
      });
    } else {
      // No tree to show (parse failure or crash): clear any tree left from a prior
      // parse so every tab matches the error state instead of showing stale data.
      clearParseTree();
    }
  }

  // Replaces the selection, the error, and the failure of the previous result
  // with those of the result for `text`. The error report shows `error` against
  // `text`, so the two are set together.
  function resetParseResult(text: string, error: ParseError | null) {
    parseTreeSelectedSpan = null;
    parseError = error;
    failureText = null;
    parsedInput = text;
  }

  function clearParseTree() {
    saveOpenRows();
    parseTree = null;
    teardownParseTreeGraph();
  }

  // The open rows of one view of a tree (tree-expansion.ts), and whether every
  // row was open.
  interface ViewRows {
    rows: OpenRows;
    allOpen: boolean;
  }

  // The open rows of the tree view and of the s-expression.
  interface SavedRows {
    tree: ViewRows;
    sexpr: ViewRows;
  }

  // The open rows of the last tree. openTreeRows opens the same rows in the
  // next tree. They are kept while no tree is shown, such as while the input
  // does not parse.
  let savedOpenRows: SavedRows | null = null;

  // Whether the input was emptied since the last request to parse it
  // (requestParse). Parsing the last input again for a change of the display
  // options (parseAgainWithDisplayOptions) is not such a request.
  let inputEmptied = false;
  $effect(() => {
    if (inputText === "") inputEmptied = true;
  });

  // The open rows of the tree that is shown, or null for a tree without rows
  // to open.
  function shownOpenRows(): SavedRows | null {
    const expandable = expandableTreeNodes;
    if (!treeRoot || expandable.size === 0) return null;
    const sexprOpen = new Set([...expandable].filter((id) => !sexprCollapsed.has(id)));
    return {
      tree: { rows: openRows(treeRoot, expandedNodes), allOpen: treeAllExpanded },
      sexpr: {
        rows: openRows(treeRoot, sexprOpen),
        allOpen: sexprOpen.size === expandable.size,
      },
    };
  }

  // Whether the nodes of `tree` have keys (`path_key`).
  const hasKeys = (tree: ParseTree | null) => tree?.nodes[0]?.path_key !== undefined;

  // Remembers the open rows of the tree that is shown, before it is replaced
  // or removed. A tree without keys is not remembered, because its ids do not
  // identify rows in another tree. A tree without rows to open keeps the rows
  // saved before it.
  function saveOpenRows() {
    if (!parseTree) return;
    savedOpenRows = hasKeys(parseTree) ? (shownOpenRows() ?? savedOpenRows) : null;
  }

  // Opens the rows of both views of the tree that is shown, given the open
  // rows of the tree before it.
  function openTreeRows(saved: SavedRows | null) {
    if (!treeRoot) return;
    const root = treeRoot;
    const expandable = expandableTreeNodes;
    const small = (displayTree?.nodes.length ?? 0) <= TREE_EXPAND_ALL_MAX_NODES;
    const reopen = (view: ViewRows | undefined) => {
      // A first tree, one without saved rows, opens fully when it is small,
      // and at its root when it is large, so that its rows do not run to
      // thousands.
      if (!view) return small ? new Set(expandable) : new Set([root.id]);
      // A small tree whose rows were all open before opens fully too, so that
      // the rows that an edit adds are open.
      if (small && view.allOpen) return new Set(expandable);
      // Any other tree opens the rows that were open before it. When no row
      // was open, no row opens. When none of the open rows is found, the tree
      // opens at its root.
      if (view.rows.open.size === 0) return new Set<number>();
      const ids = rowsToOpen(root, view.rows);
      return ids.size > 0 ? ids : new Set([root.id]);
    };
    expandedNodes = reopen(saved?.tree);
    const sexprOpen = reopen(saved?.sexpr);
    sexprCollapsed = new Set([...expandable].filter((id) => !sexprOpen.has(id)));
  }

  // Clears the result for an emptied input. The result of a parse still running
  // is discarded, and a request waiting behind it is not parsed.
  function clearAutoParse() {
    parseSeq++;
    parseQueue.clear();
    lastRequest = null;
    // The open rows are forgotten, so clearParseTree, which saves them first,
    // is not called.
    parseTree = null;
    teardownParseTreeGraph();
    savedOpenRows = null;
    parseError = null;
    failureText = null;
    inputSyntax = null;
    parsedInput = inputText;
  }

  // Auto-parse: once when the parser is ready, then after each edit.
  // Reading inputText and startNonterminal makes an edit to either rerun this.
  // An empty input is not parsed: a grammar that accepts it would show a tree of
  // empty nodes before the user has typed anything. The result pane then shows
  // a hint, and a later edit parses again.
  $effect(() => {
    if (!autoParse || !backend || buildStatus !== "success" || !startNonterminal) return;
    if (inputText === "") {
      untrack(clearAutoParse);
      return;
    }
    untrack(() => requestParse(true));
  });

  // An error that is not the input failing to match the grammar: the parser
  // crashed, could not be run, or produced output the view cannot read. The host
  // shows a banner offering the log, and no editor markers are set, since there
  // is no position in the input to point at.
  function reportUnexpectedError(detail: string) {
    onLogError?.(detail);
    if (!onStatus) failureText = detail;
    onStatus?.("An unexpected error occurred", "error");
    onUnexpectedError?.(detail);
  }

  // The tree of a result, in one of the two forms that a backend gives:
  // - the JSON of the tree with every node, which is filtered here,
  // - the tree with the display options applied, and the ambiguities that the
  //   backend found in the whole tree.
  type TreeSource = { treeJson: string } | { displayTree: ParseTree; ambiguities: Span[] };

  // Shows the tree of `source`.
  function loadParseTree(source: TreeSource, text: string) {
    try {
      saveOpenRows();
      const filtered = "displayTree" in source;
      parseTreeIsDisplayTree = filtered;
      parseTreeAmbiguities = filtered ? source.ambiguities : null;
      const tree = filtered ? source.displayTree : (JSON.parse(source.treeJson) as ParseTree);
      parseTreeText = text;
      parseTree = tree;
      lexicalLayout = layoutIsLexical(parseTree) ?? lexicalLayout;
      // treeRoot / displayTree recompute reactively off parseTree. New tree:
      // drop any stale selection and mark the graph for reload. The graph
      // $effect rebuilds it when the graph tab is (or becomes) active.
      clearParseModeInputSelection();
      // Re-pick the graph renderer for this parse. It flips only when the node
      // count crosses the threshold, and a live instance can't switch renderer,
      // so tear it down only then; otherwise reloadGraph reuses it. Toggles keep
      // the renderer because they don't run through here.
      const wantWebgl = (displayTree?.nodes.length ?? 0) >= PARSE_TREE_WEBGL_NODE_THRESHOLD;
      if (parseTreeCy && parseTreeCy.scratch("_renderer")?.webgl !== wantWebgl) {
        teardownParseTreeGraph();
      }
      graphDirty = true;
      // A tree without keys opens as a first tree (saveOpenRows).
      openTreeRows(hasKeys(parseTree) ? savedOpenRows : null);
      onParseTreeChange?.();
    } catch (e) {
      // The parser reported success, so a tree it wrote that will not parse is an
      // internal error, not a bad input.
      reportUnexpectedError(`Could not read the parse tree the parser wrote: ${e}`);
      parseTree = null;
      teardownParseTreeGraph();
    }
  }

  // Graph controls (parse-tree graph)
  function zoomIn() {
    adjustZoomGraph(parseTreeCy, 1.2);
  }

  function zoomOut() {
    adjustZoomGraph(parseTreeCy, 1 / 1.2);
  }

  // The graph's fit button: reopen double-click collapses, then show the whole
  // graph.
  function fitGraph() {
    parseTreeCollapseManager.expandAll();
    fitViewGraph(parseTreeCy);
  }

  function exportGraph() {
    (onExportPng ?? downloadPng)(parseTreeCy, "parse-tree");
  }

  // Changes presentation toggles. The tree and s-expression recompute reactively
  // off displayTree; the imperative graph is reloaded here.
  function setDisplayOptions(changes: Partial<DisplayOptions>) {
    // The backend applies the options to the tree, so the input is parsed
    // again, and the result replaces the tree.
    if (parseTreeIsDisplayTree) {
      displayOptions = { ...displayOptions, ...changes };
      parseAgainWithDisplayOptions();
      return;
    }
    // The tree is filtered here, and both views open the rows that were open,
    // as they do for a new tree.
    const rows = shownOpenRows();
    displayOptions = { ...displayOptions, ...changes };
    openTreeRows(rows);
    clearParseModeInputSelection();
    // A toggle that changes the node set reframes the graph the same way a fresh
    // parse does (rebuild + fit to the panel); a toggle that changes nothing is a
    // no-op. refreshGraphAfterToggle decides which by comparing the drawing.
    if (parseTree) tick().then(refreshGraphAfterToggle);
    onParseTreeChange?.();
  }

  // The display tree (transformed under the current view options), for the graph
  // pop-out. Exported so a host can feed it to a separate graph window via bind:this.
  export function getParseTreeForPopup(): ParseTree | null {
    return displayTree;
  }

  // Exported so a host can focus the input editor, e.g. on a mode switch.
  export function focusInput() {
    inputEditorRef?.focus();
  }

  // Show or hide spans on tree rows and in graph labels. The tree reflects
  // showSpans reactively; the imperative graph rebuilds and re-fits to the panel
  // through refreshGraphAfterToggle, the same fresh-parse framing every other View
  // toggle uses (and it skips the rebuild when the drawing is unchanged).
  function setShowSpans(show: boolean) {
    showSpans = show;
    if (parseTree) tick().then(refreshGraphAfterToggle);
  }

  // Tree view functions
  function toggleTreeNode(nodeId: number) {
    if (expandedNodes.has(nodeId)) {
      expandedNodes.delete(nodeId);
    } else {
      expandedNodes.add(nodeId);
    }
    expandedNodes = new Set(expandedNodes); // Trigger reactivity
  }

  // The ids of the tree rows that have children, which "Expand All" opens.
  let expandableTreeNodes = $derived.by(() => {
    const ids = new Set<number>();
    function collect(node: TreeNode) {
      if (node.children.length > 0) {
        ids.add(node.id);
        node.children.forEach(collect);
      }
    }
    if (treeRoot) collect(treeRoot);
    return ids;
  });

  // One button toggles the whole tree: it collapses once every row is open and
  // expands otherwise. The S-expression view does the same with sexprCollapsed.
  let treeAllExpanded = $derived(
    [...expandableTreeNodes].every((id) => expandedNodes.has(id)),
  );

  function expandAllTreeNodes() {
    expandedNodes = new Set(expandableTreeNodes);
  }

  function collapseAllTreeNodes() {
    expandedNodes = new Set();
  }

  function selectTreeNode(node: TreeNode) {
    parseTreeSelectedSpan = { start: node.start, end: node.end };
    inputEditorRef?.collapseSelection();
    parseTreeSelectedNodeId = `n${node.id}`;
    selectedTreeRowKey = node.key;
    // Scroll selected node into view
    tick().then(() => scrollToSelectedTreeRow());
  }

  // A single click selects a node, a double click toggles its collapse. The
  // dblclick event and e.detail are both unreliable in the WKWebView Tauri runs
  // in, so detect the double click here: a second click on the same node within
  // the threshold toggles. Tracking resets after a toggle, so a click that
  // follows a double click selects rather than re-toggling.
  const DOUBLE_CLICK_MS = 300;
  let lastTreeClick: { id: number; time: number } | null = null;

  function clickTreeNode(node: TreeNode) {
    const now = performance.now();
    if (lastTreeClick && lastTreeClick.id === node.id && now - lastTreeClick.time < DOUBLE_CLICK_MS) {
      lastTreeClick = null;
      if (node.children.length > 0) toggleTreeNode(node.id);
    } else {
      lastTreeClick = { id: node.id, time: now };
      selectTreeNode(node);
    }
  }

  function parseTreeAncestorsOf(nodeId: number): number[] {
    const parentMap = treeBuild?.parentMap;
    if (!parentMap) return [];
    const ancestors: number[] = [];
    let cur = parentMap.get(nodeId);
    while (cur !== undefined) {
      ancestors.push(cur);
      cur = parentMap.get(cur);
    }
    return ancestors;
  }

  // Briefly flash a tree row. Used on reveal so the jump lands visibly even when
  // the target row was already selected.
  function flashTreeRow(el: Element) {
    el.classList.remove('flash');
    // Force a reflow so the animation restarts on a repeated reveal of the same row.
    void (el as HTMLElement).offsetWidth;
    el.classList.add('flash');
    el.addEventListener('animationend', () => el.classList.remove('flash'), { once: true });
  }

  // The height of about three rows of the tree view.
  const CENTER_MARGIN = 60;

  // Scrolls `container` by the least amount that brings `el` into its visible
  // area, like scrollIntoView with "nearest". scrollIntoView also scrolls every
  // scrollable ancestor, so in an iframe it scrolls the host page too.
  // With `center`, an `el` that is above or below the visible area, or within
  // CENTER_MARGIN of its top or bottom edge, is scrolled to its middle, or as
  // near to it as the content allows, so the rows around `el` show too. An `el`
  // taller than the area is scrolled by the least amount.
  // `elLeft` is the left edge to bring into view, when it is not the one of `el`.
  function scrollIntoContainer(container: HTMLElement, el: Element, center = false, elLeft?: number) {
    const view = container.getBoundingClientRect();
    const row = el.getBoundingClientRect();
    const rowLeft = elLeft ?? row.left;
    const top = view.top + container.clientTop;
    const bottom = top + container.clientHeight;
    const nearEdge = row.top < top + CENTER_MARGIN || row.bottom > bottom - CENTER_MARGIN;
    if (center && row.height <= bottom - top && nearEdge) {
      container.scrollTop += (row.top + row.bottom - top - bottom) / 2;
    } else if (row.top < top) container.scrollTop -= top - row.top;
    else if (row.bottom > bottom) container.scrollTop += Math.min(row.bottom - bottom, row.top - top);
    const left = view.left + container.clientLeft;
    const right = left + container.clientWidth;
    if (rowLeft < left) container.scrollLeft -= left - rowLeft;
    else if (row.right > right) container.scrollLeft += Math.min(row.right - right, rowLeft - left);
  }

  // The indentation of the three levels above a row, which stay in view with it
  // when the view has the room.
  const TREE_ROW_CONTEXT = 48;

  // Scrolls the tree view to its selected row. A row is at least as wide as the
  // view and its content is indented by its depth, so the content from the
  // expand icon to the end of the label is what has to be in view.
  function scrollToSelectedTreeRow(center = false): Element | null {
    const row = treeContainerEl?.querySelector('.tree-item.selected');
    const label = row?.querySelector('.tree-label');
    if (!treeContainerEl || !row?.firstElementChild || !label) return null;
    const contentLeft = row.firstElementChild.getBoundingClientRect().left;
    const contentWidth = label.getBoundingClientRect().right - contentLeft;
    const room = Math.max(0, treeContainerEl.clientWidth - contentWidth);
    scrollIntoContainer(treeContainerEl, label, center, contentLeft - Math.min(TREE_ROW_CONTEXT, room));
    return row;
  }

  // Reveal the given parse tree node in both views: expand collapsed ancestors,
  // set selection, scroll the tree row into view, pan the graph node into view.
  function revealParseTreeNode(node: ParseTreeNode) {
    const ancestors = parseTreeAncestorsOf(node.id);

    // Tree view: ensure every ancestor is expanded so the row is visible.
    if (ancestors.length > 0) {
      const next = new Set(expandedNodes);
      for (const id of ancestors) next.add(id);
      expandedNodes = next;
    }

    // S-expression view: un-collapse every ancestor so the node is shown.
    if (ancestors.length > 0) {
      const next = new Set(sexprCollapsed);
      for (const id of ancestors) next.delete(id);
      sexprCollapsed = next;
    }

    const cyNodeId = `n${node.id}`;
    if (parseTreeCy && parseTreeSelectedNodeId) {
      parseTreeCy.getElementById(parseTreeSelectedNodeId).removeClass('selected');
    }
    parseTreeSelectedSpan = { start: node.start, end: node.end };
    parseTreeSelectedNodeId = cyNodeId;
    // Reveal targets the node itself, which is rendered at its definition row.
    selectedTreeRowKey = cyNodeId;

    // Scroll the tree row into view once the expanded-state update has rendered,
    // then flash it if the host asks for it. The flash is the only cue when the
    // target was already selected, since the selection highlight does not change
    // in that case.
    tick().then(() => {
      const selectedEl = scrollToSelectedTreeRow(true);
      if (selectedEl && flashOnReveal) flashTreeRow(selectedEl);
      if (sexprContainerEl) {
        const el = sexprContainerEl.querySelector('.sexpr-node.selected');
        if (el) {
          scrollIntoContainer(sexprContainerEl, el, true);
          if (flashOnReveal) flashTreeRow(el);
        }
      }
    });

    // Graph view: only when it's the active tab. The instance now persists while
    // hidden, but its container is display:none (zero size), so the fit math
    // below would divide by zero. Centering applies when the graph is visible.
    if (parseTreeCy && activeTab === "graph") {
      parseTreeCollapseManager.expandAncestors(cyNodeId);
      clearEdgeHighlights(parseTreeCy);
      const cyNode = parseTreeCy.getElementById(cyNodeId);
      if (cyNode.length > 0) {
        cyNode.addClass('selected');
        highlightOutgoingEdges(parseTreeCy, cyNodeId);
        // Always center on the selected node; pick the zoom from a
        // hypothetical fit on the node plus a few ancestors, then clamp to
        // a comfortable range. This keeps the node in the viewport center
        // while letting the zoom level adapt to the local context size.
        const ANCESTOR_COUNT = 4;
        const MIN_ZOOM = 0.6;
        const MAX_ZOOM = 2.0;
        const padding = 80;
        const focusEles = cyNode.union(
          cyNode.predecessors('node').slice(0, ANCESTOR_COUNT),
        );
        const bb = focusEles.boundingBox();
        const containerW = parseTreeContainer.clientWidth;
        const containerH = parseTreeContainer.clientHeight;
        const fitZoom = Math.min(
          (containerW - 2 * padding) / bb.w,
          (containerH - 2 * padding) / bb.h,
        );
        const targetZoom = Math.max(MIN_ZOOM, Math.min(fitZoom, MAX_ZOOM));
        // Cytoscape queues animations. A caret that the keyboard moves through
        // the input reveals one node after another, and each node would wait
        // for the animations of the nodes before it.
        parseTreeCy.stop(true);
        parseTreeCy.animate(
          { zoom: targetZoom, center: { eles: cyNode } },
          { duration: 300 },
        );
      }
    }
  }

  // The token that the selection of the input editor selects (`tokenAt`).
  // - A selection of characters does not select a token. The highlight of a
  //   token has the color of the selection and would look like a part of it.
  // - A caret in an input that was edited after the parse does not select a
  //   token, because the spans of the tree are those of the parsed input.
  function inputSelectionToken(start: number, end: number): ParseTreeNode | null {
    if (!displayTree || start !== end || parsedInput !== inputText) return null;
    return tokenAt(displayTree, start);
  }

  // A click in the input reveals the token at the caret, and clears the
  // selection of the views when the click does not select a token.
  function onParseInputClick(start: number, end: number) {
    const token = inputSelectionToken(start, end);
    if (token) revealParseTreeNode(token);
    else clearParseModeInputSelection();
  }

  // A caret that the keyboard moves in the input reveals its token, as a
  // click does, and a selection of characters clears the selection of the
  // views. The editor reports every change of the selection, and a change
  // that selects the token that is selected already does not reveal it again.
  function onParseInputSelect(start: number, end: number) {
    const token = inputSelectionToken(start, end);
    if (!token) clearParseModeInputSelection();
    else if (`n${token.id}` !== parseTreeSelectedNodeId) revealParseTreeNode(token);
  }

  // Drop any input-side highlight driven by a tree or graph selection. Triggered
  // when the user edits the input or presses Esc, so stale highlights do not
  // linger across content changes.
  function clearParseModeInputSelection() {
    if (parseTreeSelectedNodeId && parseTreeCy) {
      parseTreeCy.getElementById(parseTreeSelectedNodeId).removeClass('selected');
    }
    parseTreeSelectedSpan = null;
    parseTreeSelectedNodeId = null;
    selectedTreeRowKey = null;
    if (parseTreeCy) clearEdgeHighlights(parseTreeCy);
  }

  // Escape clears the node selection (and the input highlight it drives) wherever
  // focus sits — the tree, the s-expression, the graph, or the editor. The editor's
  // own onescape covers the in-editor case; this covers selections made elsewhere.
  function handleParseViewKeydown(e: KeyboardEvent) {
    if (e.key === "Escape" && viewMenuOpen) {
      viewMenuOpen = false;
      return;
    }
    if (e.key === "Escape" && (parseTreeSelectedNodeId || parseTreeSelectedSpan || selectedTreeRowKey)) {
      clearParseModeInputSelection();
    }
  }

  // Get visible nodes in display order (for keyboard navigation)
  function getVisibleTreeNodes(): TreeNode[] {
    if (!treeRoot) return [];
    const visible: TreeNode[] = [];
    function collect(node: TreeNode) {
      visible.push(node);
      if (expandedNodes.has(node.id)) {
        node.children.forEach(collect);
      }
    }
    collect(treeRoot);
    return visible;
  }

  // Find a TreeNode by ID
  function findTreeNodeById(nodeId: number): TreeNode | null {
    if (!treeRoot) return null;
    function find(node: TreeNode): TreeNode | null {
      if (node.id === nodeId) return node;
      for (const child of node.children) {
        const found = find(child);
        if (found) return found;
      }
      return null;
    }
    return find(treeRoot);
  }

  // Handle keyboard navigation in tree view
  function handleTreeKeydown(e: KeyboardEvent) {
    if (!treeRoot) return;

    const visibleNodes = getVisibleTreeNodes();
    if (visibleNodes.length === 0) return;

    // Get currently selected node ID (strip 'n' prefix)
    const currentId = parseTreeSelectedNodeId ? parseInt(parseTreeSelectedNodeId.slice(1)) : null;
    const currentIndex = currentId !== null
      ? visibleNodes.findIndex(n => n.id === currentId)
      : -1;

    if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (currentIndex < visibleNodes.length - 1) {
        selectTreeNode(visibleNodes[currentIndex + 1]);
      } else if (currentIndex === -1 && visibleNodes.length > 0) {
        selectTreeNode(visibleNodes[0]);
      }
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (currentIndex > 0) {
        selectTreeNode(visibleNodes[currentIndex - 1]);
      } else if (currentIndex === -1 && visibleNodes.length > 0) {
        selectTreeNode(visibleNodes[visibleNodes.length - 1]);
      }
    } else if (e.key === 'ArrowRight') {
      e.preventDefault();
      if (currentId !== null) {
        const node = findTreeNodeById(currentId);
        if (node && node.children.length > 0 && !expandedNodes.has(node.id)) {
          toggleTreeNode(node.id);
        }
      }
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault();
      if (currentId !== null) {
        const node = findTreeNodeById(currentId);
        if (node && node.children.length > 0 && expandedNodes.has(node.id)) {
          toggleTreeNode(node.id);
        }
      }
    }
  }

  // Build the interactive s-expression model from the (already transformed)
  // display tree, mirroring the runtime's to_sexpr: a node reachable from several
  // parents (indegree > 1 in the rendered DAG) is written once with a `#N=` label,
  // and later occurrences become `#N#` refs.
  function buildSexprModel(parseTree: ParseTree): SexprNode | null {
    const childrenMap = new Map<number, number[]>();
    const indegree = new Map<number, number>();
    for (const edge of parseTree.edges) {
      if (!childrenMap.has(edge.src)) childrenMap.set(edge.src, []);
      childrenMap.get(edge.src)!.push(edge.dest);
      indegree.set(edge.dest, (indegree.get(edge.dest) ?? 0) + 1);
    }
    const root = parseTree.nodes[0];
    if (!root) return null;
    // Entering the root is a reference too; a cycle back to it needs a label.
    indegree.set(root.id, (indegree.get(root.id) ?? 0) + 1);
    const nodeMap = new Map(parseTree.nodes.map(n => [n.id, n]));

    const labels = new Map<number, number>();
    let nextLabel = 1;
    const expanded = new Set<number>();

    function build(id: number): SexprNode {
      const node = nodeMap.get(id)!;
      const shared = (indegree.get(id) ?? 0) > 1;
      if (shared && expanded.has(id)) {
        return { id, label: node.label, kind: node.kind, start: node.start, end: node.end, children: [], ref: labels.get(id) };
      }
      let shareLabel: number | undefined;
      if (shared) {
        shareLabel = nextLabel++;
        labels.set(id, shareLabel);
        expanded.add(id);
      }
      const childIds = childrenMap.get(id) ?? [];
      return { id, label: node.label, kind: node.kind, start: node.start, end: node.end, children: childIds.map(build), shareLabel };
    }

    return build(root.id);
  }

  // Serialize an s-expression node to text, matching the runtime's to_sexpr:
  // the closing paren hugs the last child, an all-leaf node prints on one line,
  // and a node shared in the ambiguity DAG carries a `#N=` / `#N#` datum label.
  function sexprToText(node: SexprNode): string {
    return sexprContent(node, 0) + "\n";
  }

  // The node's text with no leading indent and no trailing newline; nested lines
  // carry their own indent. A ref points at a node that has children, so it never
  // counts as a leaf and always forces its parent to break.
  function sexprContent(node: SexprNode, indent: number): string {
    if (node.ref !== undefined) return `#${node.ref}#`;
    const prefix = node.shareLabel !== undefined ? `#${node.shareLabel}=` : "";
    if (node.children.length === 0) return `${prefix}${node.label}`;
    if (node.children.every((c) => c.children.length === 0 && c.ref === undefined)) {
      const parts = node.children.map((c) => sexprContent(c, indent));
      return `${prefix}(${node.label} ${parts.join(" ")})`;
    }
    const pad = " ".repeat(indent + 2);
    let s = `${prefix}(${node.label}`;
    for (const child of node.children) s += `\n${pad}${sexprContent(child, indent + 2)}`;
    return s + ")";
  }

  function selectSexprNode(node: SexprNode) {
    if (node.ref !== undefined) return;
    parseTreeSelectedSpan = { start: node.start, end: node.end };
    inputEditorRef?.collapseSelection();
    parseTreeSelectedNodeId = `n${node.id}`;
    selectedTreeRowKey = `n${node.id}`;
  }

  // Single click selects, double click toggles collapse; see clickTreeNode for
  // why the double click is detected here instead of via dblclick / e.detail.
  let lastSexprClick: { id: number; time: number } | null = null;

  function clickSexprNode(node: SexprNode) {
    const now = performance.now();
    const internal = node.ref === undefined && node.children.length > 0;
    if (lastSexprClick && lastSexprClick.id === node.id && now - lastSexprClick.time < DOUBLE_CLICK_MS) {
      lastSexprClick = null;
      if (internal) toggleSexprNode(node.id);
    } else {
      lastSexprClick = { id: node.id, time: now };
      selectSexprNode(node);
    }
  }

  function toggleSexprNode(id: number) {
    if (sexprCollapsed.has(id)) {
      sexprCollapsed.delete(id);
    } else {
      sexprCollapsed.add(id);
    }
    sexprCollapsed = new Set(sexprCollapsed); // Trigger reactivity
  }

  function expandAllSexprNodes() {
    sexprCollapsed = new Set();
  }

  function collapseAllSexprNodes() {
    const collapsed = new Set<number>();
    function collect(node: SexprNode) {
      if (node.ref === undefined && node.children.length > 0) {
        collapsed.add(node.id);
        node.children.forEach(collect);
      }
    }
    if (sexprRoot) collect(sexprRoot);
    sexprCollapsed = collapsed;
  }

  async function copySexprNode(node: SexprNode) {
    await navigator.clipboard.writeText(sexprToText(node).trimEnd());
    copiedSexprKey = node.id;
    setTimeout(() => {
      if (copiedSexprKey === node.id) copiedSexprKey = null;
    }, 1200);
  }
</script>

<svelte:window onkeydown={handleParseViewKeydown} onclick={() => viewMenuOpen = false} />

<div class="main-content" class:vertical={orientation === "vertical"}>
  <!-- Left Panel -->
  <div class="left-panel" style={orientation === "vertical" ? `height: ${leftPanelWidth}px` : `width: ${leftPanelWidth}px`}>
    <!-- Header: shown only when it has content — a start chooser (more than one
         start nonterminal) or a Profile action. A single-start grammar needs no
         chooser, and Parse now lives in the input pane, so the header collapses. -->
    {#if nonterminals.length > 1 || onProfile}
    <div class="header">
      {#if nonterminals.length > 1}
        <div class="dropdown-wrapper">
          <span class="dropdown-label">Start:</span>
          <NonterminalPicker
            bind:value={startNonterminal}
            options={nonterminals}
            disabled={!backend || nonterminals.length === 0}
          />
        </div>
      {/if}
      {#if onProfile}
        <div class="parse-actions">
          <button class="parse-btn" onclick={onProfile} disabled={!backend || buildStatus !== "success" || !startNonterminal || isProfiling}>
            {isProfiling ? "Profiling..." : "Profile"}
          </button>
        </div>
      {/if}
      <!-- Parse trigger lives on the header bar when there is one, using its empty
           right side, rather than floating over the editor. -->
      {#if !autoParse}
      <button
        class="parse-play parse-play--bar"
        onclick={parse}
        disabled={!backend || buildStatus !== "success" || !startNonterminal}
        title="Parse"
        aria-label="Parse"
      >
        <Play size={16} fill="currentColor" strokeWidth={0} />
      </button>
      {/if}
    </div>
    {/if}

    <!-- Input Area -->
    <div class="input-section">
      {#if !inputEditor}
        {#if CodeMirrorEditorComp}
          <CodeMirrorEditorComp
            bind:this={inputEditorRef}
            bind:value={inputText}
            error={parseError}
            ambiguities={ambiguityWarnings}
            highlightSpan={parseTreeSelectedSpan}
            syntax={inputSyntax}
            onclick={onParseInputClick}
            onselect={onParseInputSelect}
            onchange={clearParseModeInputSelection}
            onescape={clearParseModeInputSelection}
            placeholder="Enter code to parse..."
          />
        {/if}
      {:else}
        {@const InputEditorComp = inputEditor}
        <InputEditorComp
          bind:this={inputEditorRef}
          bind:value={inputText}
          error={parseError}
          ambiguities={ambiguityWarnings}
          highlightSpan={parseTreeSelectedSpan}
          onclick={onParseInputClick}
          onselect={onParseInputSelect}
          onchange={clearParseModeInputSelection}
          onescape={clearParseModeInputSelection}
          placeholder="Enter code to parse..."
          initialViewState={initialInputViewState}
          onSaveViewState={onInputViewState}
        />
      {/if}
      <!-- Parse trigger: floats in the input pane's corner only when there is no
           header bar to host it (a single-start grammar with no Profile action). -->
      {#if !autoParse && !(nonterminals.length > 1 || onProfile)}
      <button
        class="parse-play"
        onclick={parse}
        disabled={!backend || buildStatus !== "success" || !startNonterminal}
        title="Parse"
        aria-label="Parse"
      >
        <Play size={16} fill="currentColor" strokeWidth={0} />
      </button>
      {/if}
    </div>
    {#if failureText}
      <div class="parse-message parse-message--error" title={failureText}>{failureText}</div>
    {/if}
  </div>

  <!-- Vertical Resize Handle -->
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="resize-handle-vertical" onmousedown={startVerticalDrag}></div>

  <!-- Right Panel -->
  <div class="right-panel">
    <div class="graph-section">
      {#if views.length > 1}
      <div class="tabs">
        {#if views.includes("tree")}<button class:active={activeTab === "tree"} onclick={() => (activeTab = "tree")}>Tree</button>{/if}
        {#if views.includes("graph")}<button class:active={activeTab === "graph"} onclick={() => (activeTab = "graph")}>Graph</button>{/if}
        {#if views.includes("sexpr")}<button class:active={activeTab === "sexpr"} onclick={() => (activeTab = "sexpr")}>S-expr</button>{/if}
        <div class="tab-controls">
          {#if parseTree}
            <div class="view-options">
              <button
                class="view-options-btn"
                class:active={viewMenuOpen}
                onclick={(e) => { e.stopPropagation(); viewMenuOpen = !viewMenuOpen; }}
                title="Parse tree display options"
              >
                <SlidersHorizontal size={14} />
                <span>Show</span>
                <ChevronDown size={12} />
              </button>
              {#if viewMenuOpen}
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <div class="view-options-menu" onclick={(e) => e.stopPropagation()}>
                  {#if parseTree.layout_name && lexicalLayout}
                    {@const showLayout = displayOptions.showWhitespace && displayOptions.showComments}
                    <label>
                      <input type="checkbox" checked={showLayout}
                        onchange={(e) => setDisplayOptions({ showWhitespace: e.currentTarget.checked, showComments: e.currentTarget.checked })} />
                      Layout
                    </label>
                  {:else if parseTree.layout_name}
                    <label>
                      <input type="checkbox" checked={displayOptions.showWhitespace}
                        onchange={(e) => setDisplayOptions({ showWhitespace: e.currentTarget.checked })} />
                      Whitespace
                    </label>
                    <label>
                      <input type="checkbox" checked={displayOptions.showComments}
                        onchange={(e) => setDisplayOptions({ showComments: e.currentTarget.checked })} />
                      Comments
                    </label>
                  {/if}
                  <label>
                    <input type="checkbox" checked={displayOptions.showEmpty}
                      onchange={(e) => setDisplayOptions({ showEmpty: e.currentTarget.checked })} />
                    Empty nodes
                  </label>
                  <label>
                    <input type="checkbox" checked={displayOptions.showWrappers}
                      onchange={(e) => setDisplayOptions({ showWrappers: e.currentTarget.checked })} />
                    Wrappers
                  </label>
                  {#if activeTab === "tree"}
                    <label>
                      <input type="checkbox" bind:checked={showLabels} />
                      Labels
                    </label>
                  {/if}
                  <label>
                    <input type="checkbox" checked={showSpans}
                      onchange={(e) => setShowSpans(e.currentTarget.checked)} />
                    Spans
                  </label>
                </div>
              {/if}
            </div>
          {/if}
          {#if tabActions}
            <div class="tab-actions">{@render tabActions()}</div>
          {/if}
        </div>
      </div>
      {/if}
      <div class="graph-container">
        {#if errorReport && !parseTree}
          <div class="error-report">
            <div class="error-report-title">Parse error at line {errorReport.line}, column {errorReport.column}</div>
            <pre class="error-report-source"><span class="error-report-gutter">{errorReport.line} | </span>{errorReport.source}
<span class="error-report-gutter">{errorReport.gutter} | </span>{errorReport.pad}<span class="error-report-caret">{errorReport.caret}</span></pre>
            <div class="error-report-message">{errorReport.message}</div>
          </div>
        {:else if autoParse && inputText === ""}
          <div class="empty-input-hint">Type an input to see its parse tree.</div>
        {:else if activeTab === "tree"}
          {#if treeRoot}
            <div class="tree-view">
              <div class="tree-controls">
                {#if treeAllExpanded}
                  <button onclick={collapseAllTreeNodes} title="Collapse All" aria-label="Collapse All">
                    <FoldVertical size={16} />
                  </button>
                {:else}
                  <button onclick={expandAllTreeNodes} title="Expand All" aria-label="Expand All">
                    <UnfoldVertical size={16} />
                  </button>
                {/if}
              </div>
              <!-- The container takes arrow-key navigation over its rows, but the
                   rows are not ARIA treeitems, so role="tree" here would announce
                   a tree with no items. -->
              <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div class="tree-container" tabindex="0" onkeydown={handleTreeKeydown} bind:this={treeContainerEl}>
                {#snippet treeNode(node: TreeNode, depth: number)}
                  <!-- svelte-ignore a11y_click_events_have_key_events -->
                  <!-- svelte-ignore a11y_no_static_element_interactions -->
                  <div
                    class="tree-item"
                    class:selected={selectedTreeRowKey === node.key}
                    style="padding-left: {depth * 16 + 8}px"
                    onmousedown={(e) => { if (e.detail > 1) e.preventDefault(); }}
                    onclick={() => clickTreeNode(node)}
                  >
                    {#if node.children.length > 0}
                      <span class="expand-icon" onclick={(e) => { e.stopPropagation(); toggleTreeNode(node.id); }}>
                        {#if expandedNodes.has(node.id)}
                          <ChevronDown size={14} />
                        {:else}
                          <ChevronRight size={14} />
                        {/if}
                      </span>
                    {:else}
                      <span class="expand-icon-placeholder"></span>
                    {/if}
                    <!-- svelte-ignore a11y_click_events_have_key_events -->
                    <!-- svelte-ignore a11y_no_static_element_interactions -->
                    <span
                      class="tree-label"
                      class:nonterminal={node.kind === "Nonterminal"}
                      class:token={node.kind === "Token"}
                      class:literal={node.kind === "Token" && node.label.startsWith('"')}
                      class:amb={node.kind === "Amb"}
                      class:reference={node.ref}
                      title={node.ref ? "Jump to definition" : undefined}
                      onclick={node.ref ? (e) => { e.stopPropagation(); inputEditorRef?.collapseSelection(); revealParseTreeNode(node); } : undefined}
                    >
                      {node.label}{#if node.ref}<span class="tree-ref-icon"><CornerRightUp size={13} /></span>{/if}
                    </span>
                    {#if showLabels && node.alternativeLabel}
                      <span class="tree-alt-label">#{node.alternativeLabel}</span>
                    {/if}
                    {#if showSpans}
                      <span class="tree-span">[{node.start}:{node.end}]</span>
                    {/if}
                  </div>
                  {#if expandedNodes.has(node.id)}
                    {#each node.children as child}
                      {@render treeNode(child, depth + 1)}
                    {/each}
                  {/if}
                {/snippet}
                {@render treeNode(treeRoot, 0)}
              </div>
            </div>
          {/if}
        {:else if activeTab === "sexpr"}
          {#if sexprRoot}
            <div class="sexpr-view">
              <div class="tree-controls">
                {#if sexprCollapsed.size === 0}
                  <button onclick={collapseAllSexprNodes} title="Collapse All" aria-label="Collapse All">
                    <FoldVertical size={16} />
                  </button>
                {:else}
                  <button onclick={expandAllSexprNodes} title="Expand All" aria-label="Expand All">
                    <UnfoldVertical size={16} />
                  </button>
                {/if}
              </div>
              <!-- svelte-ignore a11y_mouse_events_have_key_events -->
              <!-- svelte-ignore a11y_no_static_element_interactions -->
              <div
                class="sexpr-scroll"
                bind:this={sexprContainerEl}
                onmouseover={(e) => {
                  const line = (e.target as HTMLElement).closest(".sexpr-line");
                  hoveredSexprId = line ? Number((line as HTMLElement).dataset.sid) : null;
                }}
                onmouseleave={() => hoveredSexprId = null}
              >
              {#snippet sexprNode(node: SexprNode, indent: number, trailing: string)}
                {@const internal = node.ref === undefined && node.children.length > 0}
                {@const collapsed = sexprCollapsed.has(node.id)}
                {@const expanded = internal && !collapsed}
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <div class="sexpr-line" data-sid={node.id} style="padding-left: {indent * 9 + 8}px">
                  {#if internal}
                    <span class="sexpr-toggle" onclick={() => toggleSexprNode(node.id)}>
                      <span class="sexpr-caret" class:expanded={!collapsed}></span>
                    </span>
                  {:else}
                    <span class="sexpr-toggle-placeholder"></span>
                  {/if}
                  {#if node.ref !== undefined}
                    <span class="sexpr-token reference">#{node.ref}#</span>{#if trailing}<span class="sexpr-paren">{trailing}</span>{/if}
                  {:else}
                    <span
                      class="sexpr-node"
                      class:selected={parseTreeSelectedNodeId === `n${node.id}`}
                      onmousedown={(e) => { if (e.detail > 1) e.preventDefault(); }}
                      onclick={() => clickSexprNode(node)}
                    >
                      {#if node.shareLabel !== undefined}<span class="sexpr-label">#{node.shareLabel}=</span>{/if}{#if internal}<span class="sexpr-paren">(</span>{/if}<span class="sexpr-token" class:amb={node.kind === "Amb"} class:lexical={node.kind === "Token"} class:literal={node.kind === "Token" && node.label.startsWith('"')}>{node.label}</span>{#if internal && collapsed}<span class="sexpr-ellipsis"> … </span><span class="sexpr-paren">)</span>{/if}
                    </span>{#if !expanded && trailing}<span class="sexpr-paren">{trailing}</span>{/if}
                    {#if hoveredSexprId === node.id}
                      <button class="sexpr-copy" title="Copy s-expression" onclick={() => copySexprNode(node)}>
                        {#if copiedSexprKey === node.id}
                          <ClipboardCheck size={12} />
                        {:else}
                          <Copy size={12} />
                        {/if}
                      </button>
                    {/if}
                  {/if}
                </div>
                {#if expanded}
                  {#each node.children as child, i}
                    {@render sexprNode(child, indent + 1, i === node.children.length - 1 ? ")" + trailing : "")}
                  {/each}
                {/if}
              {/snippet}
              {@render sexprNode(sexprRoot, 0, "")}
              </div>
            </div>
          {/if}
        {/if}
        <!-- The graph view stays mounted across tab switches (hidden when another
             tab is active) so its Cytoscape instance is built once and reused,
             not rebuilt on every visit or re-parse. The container is always
             present so its bind:this stays stable while parseTree resets to null
             mid-parse; only the controls are gated on having a parse tree. -->
        <div class="graph-view" class:hidden={activeTab !== "graph" || (errorReport && !parseTree)}>
          <div class="cytoscape-container" bind:this={parseTreeContainer}></div>
          {#if graphTooLarge && displayTree}
            <div class="empty-input-hint">
              The parse tree is too large to draw as a graph: it has {displayTree.nodes.length.toLocaleString("en-US")} nodes,
              and the limit is {graphMaxNodes.toLocaleString("en-US")}.
            </div>
          {/if}
          {#if graphRenderer?.webgl}
            <div class="renderer-badge" title="Rendered on the GPU (WebGL) because this tree exceeds the node threshold">WebGL</div>
          {/if}
        </div>
      </div>
    </div>
  </div>
</div>

<style>
  .main-content {
    display: flex;
    flex: 1;
    min-height: 0;
  }

  /* Left Panel */
  /* The host bounds the width (leftPanelWidth); Terrarium's divider stops at
     600px, and the web viewer's leaves the result pane its minimum. */
  .left-panel {
    min-width: 250px;
    display: flex;
    flex-direction: column;
    background: var(--iguana-bg, #252526);
    /* Clip the editor to the pane. Monaco's automatic layout can momentarily lag
       a shrink, and a short stacked pane must never let the editor spill over the
       result tabs below it. */
    overflow: hidden;
  }

  .header {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px 12px;
    padding: 12px;
    border-bottom: 1px solid var(--iguana-border, #3c3c3c);
    background: var(--iguana-bg-raised, #2d2d2d);
  }

  .parse-actions {
    display: flex;
    gap: 6px;
    margin-left: auto;
  }

  .dropdown-wrapper {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .dropdown-label {
    color: var(--iguana-text, #d4d4d4);
    font-size: 13px;
  }

  /* Input Section */
  .input-section {
    flex: 1;
    min-height: 0;  /* shrink to the pane; a taller floor overflows short stacked panes over the result tabs */
    user-select: none;  /* Contain selection - allow only in the input editor */
    position: relative;  /* anchor the floating Parse button */
  }

  /* Parse trigger: a minimal play triangle in the input pane's top-right corner,
     replacing the old header Parse button. */
  .parse-play {
    position: absolute;
    top: 8px;
    right: 12px;
    z-index: 4;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 4px;
    border: none;
    background: transparent;
    color: var(--iguana-text-muted, #8a8a8a);
    cursor: pointer;
    transition: color 0.15s;
  }
  .parse-play:hover:not(:disabled) {
    color: var(--iguana-text, #d4d4d4);
  }
  .parse-play:disabled {
    opacity: 0.4;
    cursor: default;
  }
  /* A line under the input: why the parser could not run. A long message is cut
     at two lines; the title holds the whole of it. */
  .parse-message {
    flex-shrink: 0;
    padding: 6px 12px;
    border-top: 1px solid var(--iguana-border, #3c3c3c);
    font-size: 12px;
    line-height: 1.4;
    color: var(--iguana-text-muted, #9a9a9a);
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
  }
  .parse-message--error {
    color: var(--iguana-error, #e05050);
  }

  /* On the header bar the button is a normal flex item at the right end, not the
     absolutely-positioned overlay it is in the bare input pane. */
  .parse-play--bar {
    position: static;
    margin-left: auto;
    padding: 4px 6px;
  }

  /* Resize Handle */
  .resize-handle-vertical {
    width: 4px;
    cursor: col-resize;
    background: var(--iguana-border, #3c3c3c);
    transition: background 0.2s;
    flex-shrink: 0;
    position: relative;
    z-index: 5;
  }

  .resize-handle-vertical:hover {
    background: var(--iguana-accent, #0e639c);
  }

  /* Vertical orientation: stack input over result and turn the divider into a
     horizontal row-resize bar. The input panel's height is set inline. */
  .main-content.vertical {
    flex-direction: column;
  }

  .main-content.vertical .left-panel {
    min-width: 0;
    max-width: none;
    min-height: 100px;
  }

  .main-content.vertical .resize-handle-vertical {
    width: auto;
    height: 4px;
    cursor: row-resize;
  }

  /* Right Panel */
  .right-panel {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
    overflow: hidden;
  }

  /* Graph Section */
  .graph-section {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: hidden;
  }

  /* The row wraps when the pane is narrower than its tabs and controls, so the
     controls move to a second line instead of out of view. */
  .tabs {
    display: flex;
    flex-wrap: wrap;
    background: var(--iguana-bg-raised, #2d2d2d);
    border-bottom: 1px solid var(--iguana-border, #3c3c3c);
  }

  /* Direct-child combinator so the tab padding stays on the Tree/Graph tabs and
     does not leak onto the nested .view-options-btn (which is a button too). */
  .tabs > button {
    padding: 8px 20px;
    background: transparent;
    color: var(--iguana-text-muted, #888);
    border: none;
    cursor: pointer;
    border-bottom: 2px solid transparent;
  }

  .tabs > button.active {
    color: var(--iguana-text, #d4d4d4);
    border-bottom-color: var(--iguana-accent, #0e639c);
  }

  .tabs > button:hover:not(.active) {
    color: var(--iguana-text, #d4d4d4);
  }

  /* The Show menu, right-aligned in the tab row */
  /* The Show menu and the host's controls, right-aligned as one group, so a
     narrow pane wraps them to the next line together. */
  .tab-controls {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-left: auto;
    padding-right: 6px;
  }

  .view-options {
    position: relative;
  }

  .tab-actions {
    display: flex;
    align-items: center;
  }

  .view-options-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3px 6px;
    background: var(--iguana-bg-raised, #2d2d2d);
    color: var(--iguana-text-muted, #888);
    border: none;
    border-radius: 3px;
    cursor: pointer;
    font-size: 11px;
  }

  .view-options-btn.active {
    background: var(--iguana-border, #3c3c3c);
    color: var(--iguana-text-strong, #fff);
  }

  .view-options-btn:hover:not(.active) {
    background: var(--iguana-border, #3c3c3c);
    color: var(--iguana-text, #d4d4d4);
  }

  .view-options-menu {
    position: absolute;
    top: calc(100% + 4px);
    right: 0;
    z-index: 20;
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 10px;
    background: var(--iguana-bg-raised, #252526);
    border: 1px solid var(--iguana-border, #3c3c3c);
    border-radius: 4px;
    box-shadow: 0 4px 12px rgba(0, 0, 0, 0.4);
    white-space: nowrap;
  }

  .view-options-menu label {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--iguana-text, #d4d4d4);
    font-size: 11px;
    cursor: pointer;
  }

  .view-options-menu input {
    cursor: pointer;
    margin: 0;
  }

  /* Graph view: absolute-fill like the other views, stays mounted across tab
     switches. `display: none` while hidden so it doesn't overlay the active tab
     (Cytoscape re-reads its size via cy.resize() when it's shown again). */
  .graph-view {
    position: absolute;
    inset: 0;
  }

  .graph-view.hidden {
    display: none;
  }

  /* A parse failure in place of the tree, laid out like the runtime's
     terminal report. */
  .empty-input-hint {
    padding: 14px 16px;
    font-size: 13px;
    color: var(--iguana-text-muted, #888);
  }

  .error-report {
    position: absolute;
    inset: 0;
    overflow: auto;
    padding: 14px 16px;
    font-size: 13px;
    color: var(--iguana-text, #d4d4d4);
  }
  .error-report-title {
    color: var(--iguana-error, #f14c4c);
  }
  .error-report-source {
    margin: 12px 0;
    font-family: var(--iguana-font-mono, "Fira Code", ui-monospace, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace);
    font-size: 13px;
    line-height: 1.5;
    tab-size: 2;
    overflow-x: auto;
  }
  .error-report-gutter {
    color: var(--iguana-text-muted, #6e7681);
  }
  .error-report-caret {
    color: var(--iguana-error, #f14c4c);
  }
  .error-report-message {
    font-family: var(--iguana-font-mono, "Fira Code", ui-monospace, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace);
    line-height: 1.5;
    overflow-wrap: anywhere;
  }

  /* Marks the parse-tree graph as GPU-rendered; shown only on the WebGL path. */
  .renderer-badge {
    position: absolute;
    bottom: 8px;
    left: 8px;
    padding: 2px 7px;
    font-family: var(--iguana-font-mono, "Fira Code", ui-monospace, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace);
    font-size: 11px;
    color: var(--iguana-text-muted, #888);
    background: var(--iguana-bg-raised, rgba(37, 37, 38, 0.8));
    border: 1px solid var(--iguana-border, #3c3c3c);
    border-radius: 4px;
    pointer-events: none;
    user-select: none;
  }

  /* Tree View */
  .tree-view {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    bottom: 0;
  }

  /* Float the expand/collapse controls in the view's top-right corner (like the
     graph controls) instead of a full toolbar row, so the tree/sexpr content gets
     the whole panel. */
  .tree-controls {
    position: absolute;
    top: 8px;
    right: 8px;
    z-index: 2;
    display: flex;
    gap: 4px;
  }

  /* The controls appear while the pointer is over the view or keyboard focus is
     inside it (focus-visible, so a click in the tree does not pin them), so they
     do not sit over the rows the rest of the time. A device
     without hover (touch) always shows them. */
  @media (hover: hover) {
    .tree-controls {
      opacity: 0;
      transition: opacity 0.15s;
    }
    .tree-view:hover .tree-controls,
    .tree-view:has(:focus-visible) .tree-controls,
    .sexpr-view:hover .tree-controls,
    .sexpr-view:has(:focus-visible) .tree-controls {
      opacity: 1;
    }
  }

  .tree-controls button {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    background: var(--iguana-bg-raised, #2d2d2d);
    border: 1px solid var(--iguana-border, #3c3c3c);
    border-radius: 4px;
    color: var(--iguana-text-muted, #888);
    cursor: pointer;
  }

  .tree-controls button:hover {
    background: var(--iguana-border, #3c3c3c);
    color: var(--iguana-text, #d4d4d4);
  }

  .tree-container {
    flex: 1;
    overflow: auto;
    padding: 8px 0;
    font-family: var(--iguana-font-mono, "Fira Code", ui-monospace, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace);
    font-size: var(--iguana-font-size, 13px);
    outline: none;
  }

  /* Only for keyboard focus: a click into the tree would otherwise frame the
     whole pane. */
  .tree-container:focus {
    outline: none;
  }
  .tree-container:focus-visible {
    outline: 1px solid var(--iguana-accent, #0e639c);
    outline-offset: -1px;
  }

  /* A row is as wide as its content when that is wider than the view, so its
     background covers a label that the view scrolls sideways to. */
  .tree-item {
    display: flex;
    align-items: center;
    box-sizing: border-box;
    width: max-content;
    min-width: 100%;
    padding: 2px 8px;
    cursor: pointer;
    white-space: nowrap;
  }

  .tree-item:hover {
    background: var(--iguana-bg-hover, #2a2d2e);
  }

  .tree-item.selected {
    background: var(--iguana-selection, #094771);
  }

  /* `flash` is toggled imperatively by flashTreeRow, so scope only `.tree-item`. */
  .tree-item:global(.flash) {
    animation: tree-row-flash 0.35s ease-out;
  }

  @keyframes tree-row-flash {
    0% { background: var(--iguana-flash, #2b7fc4); }
    100% { background: transparent; }
  }

  .expand-icon {
    width: 18px;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--iguana-text-muted, #888);
    cursor: pointer;
    flex-shrink: 0;
  }

  .expand-icon:hover {
    color: var(--iguana-text, #d4d4d4);
  }

  .expand-icon-placeholder {
    width: 18px;
    flex-shrink: 0;
  }

  .tree-label {
    margin-right: 8px;
  }

  .tree-label.nonterminal {
    color: var(--iguana-syntax-nonterminal, #4ec9b0);
  }

  /* A token of a lexical rule has the color of a lexical rule's name in a
     grammar, and a token of a literal, whose label starts with a quote, has
     the color of a string. */
  .tree-label.token {
    color: var(--iguana-syntax-terminal, #c58ac9);
  }

  .tree-label.token.literal {
    color: var(--iguana-syntax-token, #ce9178);
  }

  .tree-label.amb {
    color: var(--iguana-syntax-ambiguity, #e05050);
  }

  /* A reference is its own category (a link to a shared node), not the kind it
     points to, so it gets one dedicated color regardless of the target's kind.
     The label is the jump link: pointer cursor and an underline on hover make it
     read as clickable, and clicking it navigates to the definition. */
  .tree-label.reference {
    color: var(--iguana-syntax-reference, #c586c0);
    font-style: italic;
    cursor: pointer;
  }

  .tree-label.reference:hover {
    text-decoration: underline;
    color: var(--iguana-syntax-reference-hover, #e0a0db);
  }

  .tree-ref-icon {
    display: inline-flex;
    vertical-align: middle;
    margin-left: 4px;
  }

  /* The label of a node's alternative, in the color of a label in a grammar. */
  .tree-alt-label {
    color: var(--iguana-syntax-label, #d7ba7d);
  }

  .tree-span {
    color: var(--iguana-syntax-comment, #6a9955);
    font-size: 12px;
    margin-left: 8px;
  }

  /* S-expression View */
  .sexpr-view {
    position: absolute;
    top: 0;
    left: 0;
    right: 0;
    bottom: 0;
    display: flex;
    flex-direction: column;
  }

  .sexpr-scroll {
    flex: 1;
    overflow: auto;
    padding: 8px 0;
    font-family: var(--iguana-font-mono, "Fira Code", ui-monospace, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace);
    font-size: var(--iguana-font-size, 13px);
    line-height: 1.5;
  }

  .sexpr-line {
    display: flex;
    align-items: center;
    gap: 4px;
    white-space: pre;
  }

  .sexpr-toggle {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 13px;
    color: var(--iguana-text-muted, #888);
    cursor: pointer;
    flex-shrink: 0;
  }

  .sexpr-toggle:hover {
    color: var(--iguana-text, #d4d4d4);
  }

  /* CSS caret in place of a lucide chevron, so internal nodes mount no SVG. */
  .sexpr-caret {
    width: 5px;
    height: 5px;
    border-right: 1.5px solid currentColor;
    border-bottom: 1.5px solid currentColor;
    transform: rotate(-45deg);
    transition: transform 0.1s ease;
  }

  .sexpr-caret.expanded {
    transform: rotate(45deg);
  }

  .sexpr-toggle-placeholder {
    display: inline-block;
    width: 13px;
    flex-shrink: 0;
  }

  .sexpr-ellipsis {
    color: var(--iguana-text-muted, #888);
  }

  .sexpr-node {
    cursor: pointer;
    border-radius: 3px;
  }

  .sexpr-node:hover {
    background: var(--iguana-bg-hover, #2a2d2e);
  }

  .sexpr-node.selected {
    background: var(--iguana-selection, #094771);
  }

  /* `flash` is toggled imperatively by flashTreeRow on input-click reveal. */
  .sexpr-node:global(.flash) {
    animation: tree-row-flash 0.35s ease-out;
    border-radius: 3px;
  }

  .sexpr-paren {
    color: var(--iguana-syntax-paren, #b59a6e);
  }

  .sexpr-label {
    color: var(--iguana-syntax-reference, #c586c0);
  }

  .sexpr-token {
    color: var(--iguana-syntax-nonterminal, #4ec9b0);
  }

  /* The colors of the tree's labels (.tree-label). */
  .sexpr-token.lexical {
    color: var(--iguana-syntax-terminal, #c58ac9);
  }

  .sexpr-token.lexical.literal {
    color: var(--iguana-syntax-token, #ce9178);
  }

  .sexpr-token.amb {
    color: var(--iguana-syntax-ambiguity, #e05050);
  }

  .sexpr-token.reference {
    color: var(--iguana-syntax-reference, #c586c0);
    font-style: italic;
  }

  /* Only the hovered row renders this button, so no per-node icon is mounted. */
  .sexpr-copy {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 18px;
    background: none;
    border: none;
    color: var(--iguana-text-muted, #888);
    cursor: pointer;
    flex-shrink: 0;
  }

  .sexpr-copy:hover {
    color: var(--iguana-text-strong, #fff);
  }
</style>

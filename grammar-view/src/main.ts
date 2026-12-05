// A read-only CodeMirror 6 view of an Iggy grammar, used by the website's home
// page and grammar pages. Once the iguana-lsp wasm module loads, a click on a
// reference goes to its rule, hovering a reference shows a peek of the rule,
// hovering a rule head shows its reference count, and a Go to rule button lists
// the rules. The label in an exclusion such as `A!x` is also a reference to the
// `#x` label of `A`, and its peek shows that alternative. The language server
// also adds occurrence highlighting and folding.
//
// The colors are the language server's semantic tokens in the colors of
// web-ui's syntax-theme.json, so the grammar is uncolored until the server
// loads. The host picks the dark or light colors with --gv-scheme.
import { Compartment, EditorSelection, EditorState, StateEffect, StateField } from "@codemirror/state";
import type { Extension, SelectionRange, Text } from "@codemirror/state";
import {
  Decoration,
  EditorView,
  ViewPlugin,
  closeHoverTooltips,
  drawSelection,
  highlightActiveLine,
  hoverTooltip,
  keymap,
  lineNumbers,
  tooltips,
} from "@codemirror/view";
import type { DecorationSet, Tooltip, ViewUpdate } from "@codemirror/view";
import { defaultKeymap } from "@codemirror/commands";
import { bracketMatching, codeFolding, foldEffect, foldGutter, foldService } from "@codemirror/language";
import { groupClass, groupOfTokenType, themeGroup, themeStyles } from "../../web-ui/src/syntax-theme";

const LSP_MODULE = "/playgrounds/iggy-lsp/iguana_lsp_wasm.js";

// The parts of the iguana-lsp wasm module that the view calls. Each function
// returns its LSP result as a JSON string.
interface LspModule {
  default(): Promise<unknown>;
  semantic_tokens_legend(): string;
  semantic_tokens(source: string): string;
  document_symbols(source: string): string;
  folding(source: string): string;
  definition(source: string, line: number, character: number): string;
  references(source: string, line: number, character: number, includeDeclaration: boolean): string;
}

interface LspPosition {
  line: number;
  character: number;
}

interface LspRange {
  start: LspPosition;
  end: LspPosition;
}

interface LspLocation {
  range: LspRange;
}

interface LspSymbol {
  name: string;
  kind: number;
  range: LspRange;
  selectionRange: LspRange;
  children?: LspSymbol[];
}

interface LspFoldingRange {
  startLine: number;
  endLine: number;
  kind?: string;
}

interface TextRange {
  from: number;
  to: number;
}

interface Rule {
  symbol: LspSymbol;
  head: TextRange;
  rule: TextRange;
}

// A name under a position: its word, and its definition as the language server
// resolves it.
interface Name {
  word: SelectionRange;
  definition: TextRange;
  // Whether the word is the definition itself.
  defines: boolean;
  // The rule, when the definition is a rule head. The definition is otherwise
  // the label of an alternative.
  rule?: Rule;
}

// A semantic token and the CSS class of its color.
interface SemanticToken extends TextRange {
  cls: string;
}

// The language server's semantic tokens that have a color. The LSP encodes
// each token as five integers: the line relative to the previous token's, the
// start relative to the previous token's start on the same line, the length,
// the index of the type in the legend, and the modifiers.
function semanticTokens(lsp: LspModule, source: string, doc: Text): SemanticToken[] {
  const types = (JSON.parse(lsp.semantic_tokens_legend()) as { tokenTypes: string[] }).tokenTypes;
  const classes = types.map((type) => {
    const group = themeGroup(groupOfTokenType(type));
    return group && groupClass(group);
  });
  const data = (JSON.parse(lsp.semantic_tokens(source)) as { data: number[] }).data;
  const tokens: SemanticToken[] = [];
  let line = 0;
  let character = 0;
  for (let i = 0; i + 4 < data.length; i += 5) {
    line += data[i];
    character = data[i] === 0 ? character + data[i + 1] : data[i + 1];
    const from = toOffset(doc, { line, character });
    const cls = classes[data[i + 3]];
    if (cls) tokens.push({ from, to: from + data[i + 2], cls });
  }
  return tokens;
}

const theme = EditorView.theme({
  ...themeStyles(),
  "&": {
    height: "100%",
    colorScheme: "var(--gv-scheme, dark)",
    color: "var(--gv-text)",
    backgroundColor: "var(--bg-code)",
    fontSize: "var(--gv-font-size, 13px)",
  },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": {
    fontFamily: "var(--font-mono)",
    fontVariantLigatures: "none",
    lineHeight: "1.5",
  },
  ".cm-content": { padding: "0.5rem 0", caretColor: "var(--gv-text)" },
  ".cm-line": { padding: "0 1rem 0 0.5rem" },
  ".cm-gutters": {
    backgroundColor: "var(--bg-code)",
    color: "var(--gv-dim)",
    border: "none",
    paddingLeft: "0.4rem",
  },
  ".cm-foldGutter .cm-gutterElement": { padding: "0 2px", cursor: "pointer", color: "var(--gv-faint)" },
  ".cm-foldGutter .cm-gutterElement:hover": { color: "var(--gv-text)" },
  ".cm-fold-marker": { display: "flex", alignItems: "center", height: "100%" },
  ".cm-fold-marker--closed svg": { transform: "rotate(-90deg)" },
  // The marker of a fold is at the end of the fold's visible text. In a narrow
  // view that is past the right edge, so the marker sticks to the edge and
  // stays in sight.
  ".cm-foldPlaceholder": {
    backgroundColor: "var(--gv-raised)",
    border: "1px solid var(--gv-border)",
    color: "var(--gv-muted)",
    padding: "0 0.3rem",
    display: "inline-block",
    position: "sticky",
    right: "0.5rem",
    lineHeight: "1.2",
  },
  ".cm-activeLine": { backgroundColor: "var(--gv-active-line)" },
  ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--gv-text)" },
  ".cm-cursor": { borderLeftColor: "var(--gv-text)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground": {
    backgroundColor: "var(--gv-selection) !important",
  },
  ".cm-matchingBracket": { backgroundColor: "var(--gv-occurrence)", outline: "none" },
  ".cm-lsp-head": {
    textDecoration: "underline dotted",
    textDecorationColor: "var(--gv-muted)",
    textUnderlineOffset: "3px",
  },
  ".cm-lsp-link": { textDecoration: "underline", textUnderlineOffset: "3px", cursor: "pointer" },
  ".cm-lsp-occurrence": { backgroundColor: "var(--gv-occurrence)", borderRadius: "2px" },
  ".cm-lsp-flash": { backgroundColor: "var(--gv-flash)" },
  ".cm-tooltip.cm-tooltip-hover": {
    colorScheme: "var(--gv-scheme, dark)",
    backgroundColor: "var(--gv-popup)",
    border: "1px solid var(--gv-border)",
    borderRadius: "6px",
    padding: "0.35rem 0.6rem",
    // About 100 characters of the peek's text, the formatter's default line
    // width, at a root font size of 16px.
    maxWidth: "min(46rem, 90vw)",
    maxHeight: "14rem",
    overflow: "auto",
    boxShadow: "0 4px 14px var(--gv-shadow)",
  },
  // The cards are sized to their content inside a zero-width box (see
  // mountGrammarView), so their text must not wrap.
  ".cm-lsp-refs": {
    display: "block",
    whiteSpace: "nowrap",
    textAlign: "left",
    padding: "0.1rem 0",
    font: "inherit",
    fontFamily: "var(--font)",
    fontSize: "12px",
    color: "var(--gv-text)",
    background: "none",
    border: 0,
    cursor: "pointer",
    textDecoration: "underline",
    textDecorationColor: "var(--gv-faint)",
    textUnderlineOffset: "3px",
  },
  ".cm-lsp-refs:hover": { color: "var(--gv-strong)", textDecorationColor: "var(--gv-text)" },
  ".cm-lsp-norefs": { fontFamily: "var(--font)", fontSize: "12px", color: "var(--gv-muted)", whiteSpace: "nowrap" },
  ".cm-lsp-peek pre": {
    margin: 0,
    fontFamily: "var(--font-mono)",
    fontSize: "12px",
    lineHeight: "1.45",
    color: "var(--gv-text)",
    whiteSpace: "pre",
  },
});

// LSP positions are zero-based lines and characters, and a character is a
// column in UTF-16, as `pos - line.from` in CodeMirror is.
const toOffset = (doc: Text, p: LspPosition) => doc.line(p.line + 1).from + p.character;
const toLsp = (doc: Text, pos: number): LspPosition => {
  const line = doc.lineAt(pos);
  return { line: line.number - 1, character: pos - line.from };
};

function wordAt(state: EditorState, pos: number) {
  const word = state.wordAt(pos);
  return word && /^[A-Za-z_]\w*$/.test(state.sliceDoc(word.from, word.to)) ? word : null;
}

// Decorations replaced wholesale by an effect: the occurrence marks, the
// underline under the pointer, and the brief flash on a jump target.
function markField() {
  const set = StateEffect.define<DecorationSet>();
  const field = StateField.define<DecorationSet>({
    create: () => Decoration.none,
    update(deco, tr) {
      for (const e of tr.effects) if (e.is(set)) return e.value;
      return deco.map(tr.changes);
    },
    provide: (f) => EditorView.decorations.from(f),
  });
  return { set, field };
}
const occurrences = markField();
const link = markField();
const flash = markField();

// The text from `from` to `to`, colored with the semantic tokens inside it.
function highlighted(doc: Text, tokens: SemanticToken[], from: number, to: number) {
  const pre = document.createElement("pre");
  let at = from;
  const plain = (end: number) => { if (end > at) pre.append(doc.sliceString(at, end)); };
  for (const token of tokens) {
    if (token.to <= from) continue;
    if (token.from >= to) break;
    plain(token.from);
    const span = document.createElement("span");
    span.className = token.cls;
    span.textContent = doc.sliceString(token.from, Math.min(token.to, to));
    pre.append(span);
    at = Math.min(token.to, to);
  }
  plain(to);
  return pre;
}

function svg(paths: string) {
  return `<svg viewBox="0 0 16 16" width="15" height="15" fill="none" stroke="currentColor"
    stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${paths}</svg>`;
}
const CHEVRON = '<svg viewBox="0 0 16 16" width="10" height="10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 6l4 4 4-4"/></svg>';
const SEARCH_ICON = svg('<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5 14 14"/>');
const LOCK_ICON = svg('<rect x="3" y="7" width="10" height="7" rx="1.5"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2"/>');

interface QuickPickItem {
  label: string;
  detail?: string;
  // The offsets of the occurrence inside the label.
  mark?: [number, number];
  rule?: Rule;
  run: () => void;
}

interface QuickPickOptions {
  placeholder: string;
  active?: number;
  onActive?: (item: QuickPickItem) => void;
  onCancel?: () => void;
}

// A filterable list over the editor, in the manner of Monaco's quick pick: type
// to narrow, arrows to move, Enter to run, Escape to return to the editor.
function quickPick(host: HTMLElement, view: EditorView) {
  const root = document.createElement("div");
  root.className = "gpq";
  root.hidden = true;
  root.innerHTML = '<input class="gpq-input" type="text" spellcheck="false" autocomplete="off"><ul class="gpq-list" role="listbox"></ul>';
  host.append(root);
  const input = root.querySelector("input")!;
  const list = root.querySelector("ul")!;
  let items: QuickPickItem[] = [];
  let shown: QuickPickItem[] = [];
  let active = 0;
  let options = {} as QuickPickOptions;

  function render() {
    const q = input.value.trim().toLowerCase();
    shown = items.filter((item) => {
      let i = 0;
      for (const c of item.label.toLowerCase()) if (c === q[i]) i++;
      return i === q.length;
    });
    active = Math.min(active, Math.max(shown.length - 1, 0));
    list.replaceChildren(...shown.map((item, i) => {
      const li = document.createElement("li");
      li.className = "gpq-item" + (i === active ? " active" : "");
      li.setAttribute("role", "option");
      const label = document.createElement("span");
      label.className = "gpq-label";
      if (item.mark) {
        // The occurrence itself, inside its line.
        const [from, to] = item.mark;
        const mark = document.createElement("mark");
        mark.textContent = item.label.slice(from, to);
        label.append(item.label.slice(0, from), mark, item.label.slice(to));
      } else {
        label.textContent = item.label;
      }
      li.append(label);
      if (item.detail) {
        const detail = document.createElement("span");
        detail.className = "gpq-detail";
        detail.textContent = item.detail;
        li.append(detail);
      }
      li.addEventListener("mousedown", (e) => { e.preventDefault(); choose(i); });
      return li;
    }));
    if (!shown.length) {
      const li = document.createElement("li");
      li.className = "gpq-empty";
      li.textContent = "No matches";
      list.append(li);
    }
    list.children[active]?.scrollIntoView({ block: "nearest" });
    if (shown[active]) options.onActive?.(shown[active]);
  }

  function close(restore: boolean) {
    if (root.hidden) return;
    root.hidden = true;
    if (restore) options.onCancel?.();
    view.focus();
  }

  function choose(i: number) {
    const item = shown[i];
    if (!item) return;
    root.hidden = true;
    item.run();
  }

  input.addEventListener("input", () => { active = 0; render(); });
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") { active = (active + 1) % Math.max(shown.length, 1); render(); }
    else if (e.key === "ArrowUp") { active = (active - 1 + shown.length) % Math.max(shown.length, 1); render(); }
    else if (e.key === "Enter") choose(active);
    else if (e.key === "Escape") close(true);
    else return;
    e.preventDefault();
  });
  input.addEventListener("blur", () => setTimeout(() => close(false), 0));

  return {
    open(newItems: QuickPickItem[], newOptions: QuickPickOptions) {
      items = newItems;
      options = newOptions;
      input.value = "";
      input.placeholder = options.placeholder;
      active = options.active ?? 0;
      root.hidden = false;
      render();
      input.focus();
    },
  };
}

function lspFeatures(
  lsp: LspModule,
  source: string,
  symbols: LspSymbol[],
  view: EditorView,
  onReferences: (name: Name) => void,
) {
  const doc = view.state.doc;
  const rules = new Map<number, Rule>(); // the offset of a rule head -> the rule
  for (const s of symbols) {
    const rule = {
      symbol: s,
      head: { from: toOffset(doc, s.selectionRange.start), to: toOffset(doc, s.selectionRange.end) },
      rule: { from: toOffset(doc, s.range.start), to: toOffset(doc, s.range.end) },
    };
    rules.set(rule.head.from, rule);
  }
  const tokens = semanticTokens(lsp, source, doc);
  const colors = Decoration.set(
    tokens
      .filter((token) => token.to > token.from)
      .map((token) => Decoration.mark({ class: token.cls }).range(token.from, token.to)),
  );
  // The view folds the comment blocks itself (commentBlocks), so the server's
  // ranges of the comment kind are left out.
  const folds = new Map<number, number>(
    (JSON.parse(lsp.folding(source)) as LspFoldingRange[])
      .filter((r) => r.kind !== "comment")
      .map((r) => [r.startLine + 1, r.endLine + 1]),
  );

  // The definition of the name at pos, from the language server. The
  // definitions are kept, because every pointer move over a word asks for its
  // definition.
  const definitions = new Map<number, TextRange | null>();
  function definitionAt(pos: number): TextRange | null {
    if (!definitions.has(pos)) {
      const p = toLsp(doc, pos);
      const loc = JSON.parse(lsp.definition(source, p.line, p.character)) as LspLocation | null;
      definitions.set(pos, loc && { from: toOffset(doc, loc.range.start), to: toOffset(doc, loc.range.end) });
    }
    return definitions.get(pos)!;
  }

  // The name at pos: a word that the language server resolves to a definition.
  function nameAt(state: EditorState, pos: number): Name | null {
    const word = wordAt(state, pos);
    const definition = word && definitionAt(word.from);
    if (!definition) return null;
    return {
      word: word!,
      definition,
      defines: definition.from <= word!.from && word!.to <= definition.to,
      rule: rules.get(definition.from),
    };
  }

  // A reference is a name anywhere but its own definition.
  function referenceAt(state: EditorState, pos: number) {
    const name = nameAt(state, pos);
    return name && !name.defines ? name : null;
  }

  // The labeled alternative whose label is at `label`, with its rule.
  function alternativeOf(label: TextRange) {
    for (const rule of rules.values()) {
      if (label.from < rule.rule.from || label.to > rule.rule.to) continue;
      for (const child of rule.symbol.children ?? []) {
        const alternative = { from: toOffset(doc, child.range.start), to: toOffset(doc, child.range.end) };
        if (alternative.from <= label.from && label.to <= alternative.to) return { rule, alternative };
      }
    }
    return null;
  }

  // Selects from..to and brings `shown` into view, the text to see with the
  // selection: a rule for its head, an alternative for its label. The view
  // does not scroll when `shown` is already visible, in the view and in the
  // window. It otherwise centers `shown`, or puts its start at the top when it
  // is taller than the view.
  function reveal(from: number, to = from, shown: TextRange = { from, to }) {
    const top = view.documentTop + view.lineBlockAt(shown.from).top;
    const bottom = view.documentTop + view.lineBlockAt(shown.to).bottom;
    const scroller = view.scrollDOM.getBoundingClientRect();
    const height = view.scrollDOM.clientHeight;
    const scroll = top >= Math.max(scroller.top, 0) && bottom <= Math.min(scroller.bottom, window.innerHeight)
      ? []
      : bottom - top <= height
        ? [EditorView.scrollIntoView(EditorSelection.range(shown.from, shown.to), { y: "center" })]
        : [EditorView.scrollIntoView(shown.from, { y: "start", yMargin: 24 })];
    view.dispatch({
      selection: EditorSelection.range(from, to),
      effects: [
        ...scroll,
        flash.set.of(Decoration.set([Decoration.line({ class: "cm-lsp-flash" }).range(view.state.doc.lineAt(from).from)])),
      ],
    });
    setTimeout(() => view.dispatch({ effects: flash.set.of(Decoration.none) }), 900);
  }

  function goToDefinition(name: Name) {
    const shown = name.rule ? name.rule.rule : alternativeOf(name.definition)?.alternative;
    reveal(name.definition.from, name.definition.from, shown);
    view.focus();
  }

  // The definition of the name at pos and the references to it, from the
  // language server. Empty when pos is not on a name.
  function references(pos: number): TextRange[] {
    const p = toLsp(view.state.doc, pos);
    return (JSON.parse(lsp.references(source, p.line, p.character, true)) as LspLocation[]).map((r) => ({
      from: toOffset(view.state.doc, r.range.start),
      to: toOffset(view.state.doc, r.range.end),
    }));
  }

  // How many places refer to a definition, the definition itself not counted.
  // Counted on first hover: a large grammar takes too long to count every
  // definition up front.
  const referenceCounts = new Map<number, number>();
  function referenceCount(definition: TextRange) {
    if (!referenceCounts.has(definition.from)) {
      const p = toLsp(doc, definition.from);
      referenceCounts.set(definition.from, (JSON.parse(lsp.references(source, p.line, p.character, false)) as LspLocation[]).length);
    }
    return referenceCounts.get(definition.from)!;
  }

  let pressed: { x: number; y: number } | null = null;
  // The word whose card a jump closed. The card stays closed until the pointer
  // leaves the word, because the pointer is still over it after the jump.
  let dismissed: number | null = null;
  // Escape closes a card, and the next move of the pointer over the word
  // opens it again.
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") view.dispatch({ effects: closeHoverTooltips });
  });

  // posAtCoords snaps to the nearest position, so the pointer can be past the
  // end of a line and still land on its last word; check it is over the word.
  function overWord(v: EditorView, word: TextRange, x: number) {
    const start = v.coordsAtPos(word.from);
    const end = v.coordsAtPos(word.to, -1);
    return !!start && !!end && x >= start.left && x <= end.right;
  }

  const occurrencePlugin = ViewPlugin.fromClass(class {
    update(u: ViewUpdate) {
      if (!u.selectionSet && !u.docChanged) return;
      const refs = references(u.state.selection.main.head);
      const deco = Decoration.set(
        refs.map((r) => Decoration.mark({ class: "cm-lsp-occurrence" }).range(r.from, r.to)),
        true,
      );
      queueMicrotask(() => u.view.dispatch({ effects: occurrences.set.of(deco) }));
    }
  });

  // A definition offers its references; a click on the count lists them.
  function definitionCard(v: EditorView, name: Name): Tooltip {
    return {
      pos: name.word.from,
      end: name.word.to,
      above: true,
      create() {
        const count = referenceCount(name.definition);
        const dom = document.createElement("div");
        dom.className = "cm-lsp-peek";
        if (count === 0) {
          const none = document.createElement("span");
          none.className = "cm-lsp-norefs";
          none.textContent = "No references";
          dom.append(none);
        } else {
          const button = document.createElement("button");
          button.type = "button";
          button.className = "cm-lsp-refs";
          button.textContent = count === 1 ? "1 reference" : `${count} references`;
          button.addEventListener("mousedown", (event) => {
            event.preventDefault();
            v.dispatch({ effects: closeHoverTooltips });
            onReferences(name);
          });
          dom.append(button);
        }
        return { dom };
      },
    };
  }

  const peek = hoverTooltip((v, pos) => {
    const name = nameAt(v.state, pos);
    if (!name || name.word.from === dismissed) return null;
    if (name.defines) return definitionCard(v, name);
    const rule = name.rule;
    const labeled = rule ? null : alternativeOf(name.definition);
    if (!rule && !labeled) return null;
    return {
      pos: name.word.from,
      end: name.word.to,
      above: true,
      create() {
        const dom = document.createElement("div");
        dom.className = "cm-lsp-peek";
        const doc = v.state.doc;
        if (rule) {
          // The first 12 lines of the rule, and an ellipsis for the rest.
          const first = doc.lineAt(rule.rule.from).number;
          const last = doc.lineAt(rule.rule.to).number;
          const cut = last - first >= 12 ? doc.line(first + 11).to : rule.rule.to;
          const pre = highlighted(doc, tokens, rule.rule.from, cut);
          if (cut < rule.rule.to) pre.append("\n  …");
          dom.append(pre);
        } else {
          // The head of the rule and the labeled alternative, with an ellipsis
          // for the alternatives before it and for those after it. The
          // alternative keeps its `=`, `|`, or `>` and its associativity. The
          // label follows the symbols directly, without the spaces that align
          // it with the other labels of the rule.
          const { rule: owner, alternative } = labeled!;
          const label = name.definition;
          const symbols = doc.sliceString(alternative.from, label.from).trimEnd();
          const withoutComments = (from: number, to: number) => doc.sliceString(from, to).replace(/\/\/.*/g, "").trim();
          const lineStart = doc.lineAt(alternative.from).from;
          const prefix = /([=|>])\s*(left|right|none)?\s*$/.exec(doc.sliceString(lineStart, alternative.from));
          const first = prefix?.[1] === "=";
          const last = withoutComments(alternative.to, owner.rule.to) === "";
          const pre = highlighted(doc, tokens, owner.head.from, owner.head.to);
          pre.append(first ? "\n  = " : `\n  = …\n  ${prefix?.[1] ?? "|"} `);
          if (prefix?.[2]) {
            const from = lineStart + prefix.index + prefix[0].indexOf(prefix[2]);
            pre.append(...highlighted(doc, tokens, from, from + prefix[2].length).childNodes, " ");
          }
          pre.append(...highlighted(doc, tokens, alternative.from, alternative.from + symbols.length).childNodes);
          pre.append("  ");
          pre.append(...highlighted(doc, tokens, label.from, label.to).childNodes);
          if (!last) pre.append("\n  …");
          dom.append(pre);
        }
        return { dom };
      },
    };
  }, { hoverTime: 250 });

  const extensions = [
    EditorView.decorations.of(colors),
    occurrences.field,
    link.field,
    flash.field,
    occurrencePlugin,
    peek,
    EditorView.domEventHandlers({
      // A reference under the pointer is underlined as a link; a definition,
      // which has a card but no click, gets a dotted underline instead.
      mousemove(event, v) {
        const pos = v.posAtCoords({ x: event.clientX, y: event.clientY });
        const name = pos == null ? null : nameAt(v.state, pos);
        let mark: (TextRange & { cls: string }) | null = null;
        const hovered = name && overWord(v, name.word, event.clientX) ? name.word.from : null;
        if (hovered !== dismissed) dismissed = null;
        if (hovered != null) {
          mark = { ...name!.word, cls: name!.defines ? "cm-lsp-head" : "cm-lsp-link" };
        }
        const current = v.state.field(link.field);
        let same = false;
        current.between(0, v.state.doc.length, (from, to) => { same = !!mark && from === mark.from && to === mark.to; });
        if (same || (!mark && current.size === 0)) return;
        v.dispatch({ effects: link.set.of(mark
          ? Decoration.set([Decoration.mark({ class: mark.cls }).range(mark.from, mark.to)])
          : Decoration.none) });
      },
      mouseleave(_event, v) {
        dismissed = null;
        if (v.state.field(link.field).size) v.dispatch({ effects: link.set.of(Decoration.none) });
      },
      // CodeMirror redraws the word under the pointer between mousedown and
      // mouseup, so the browser never fires click; a press that ends where it
      // began on a reference counts as one.
      mousedown(event) {
        pressed = event.button === 0 && !event.shiftKey ? { x: event.clientX, y: event.clientY } : null;
        return false;
      },
      mouseup(event, v) {
        const start = pressed;
        pressed = null;
        if (!start || Math.abs(event.clientX - start.x) > 3 || Math.abs(event.clientY - start.y) > 3) return false;
        const pos = v.posAtCoords({ x: event.clientX, y: event.clientY });
        const name = pos == null ? null : referenceAt(v.state, pos);
        if (!name || !overWord(v, name.word, event.clientX)) return false;
        dismissed = name.word.from;
        v.dispatch({ effects: closeHoverTooltips });
        setTimeout(() => goToDefinition(name));
        return false;
      },
    }),
  ];

  const foldRanges = foldService.of((state, lineStart) => {
    const line = state.doc.lineAt(lineStart);
    const end = folds.get(line.number);
    return end ? { from: line.to, to: state.doc.line(end).to } : null;
  });

  return { extensions, foldRanges, rules, nameAt, references, reveal };
}

// Whether a line has only a comment. A line that starts with // is always a
// comment, since a string literal cannot span lines.
function isComment(line: string): boolean {
  return line.trimStart().startsWith("//");
}

// The last line of the comment block that starts at line `start`, or null when
// no block starts there. A block is two or more consecutive lines that have
// only a comment, which is what the language server reports as a folding range
// of the comment kind. The view finds the blocks in the text, because it folds
// them when it mounts, before the language server loads.
function commentBlockEnd(doc: Text, start: number): number | null {
  if (!isComment(doc.line(start).text)) return null;
  if (start > 1 && isComment(doc.line(start - 1).text)) return null;
  let end = start;
  while (end < doc.lines && isComment(doc.line(end + 1).text)) end++;
  return end > start ? end : null;
}

// The comment blocks of a grammar, as the numbers of their first and last
// lines.
function commentBlocks(doc: Text): [number, number][] {
  const blocks: [number, number][] = [];
  for (let start = 1; start <= doc.lines; start++) {
    const end = commentBlockEnd(doc, start);
    if (end !== null) blocks.push([start, end]);
  }
  return blocks;
}

// The number of columns of a folded comment block: the visible part of its
// first line and the marker after it. It is the width of a rule body in a
// grammar formatted for the default line width of 100 columns, 24 of them for
// the labels. A folded comment then ends before the labels of the rules around
// it.
const FOLDED_COMMENT_COLUMNS = 76;

// The marker of a folded comment block that hides `hidden` lines.
function commentMarker(hidden: number): string {
  return `… ${hidden} more`;
}

// The fold of the comment block from line `start` to line `end`. The fold
// starts at the end of the first line. When the line and the marker together
// are more than FOLDED_COMMENT_COLUMNS columns, the fold starts in the line,
// after the last word that leaves room for the marker.
function commentFold(doc: Text, start: number, end: number): { from: number; to: number } {
  const line = doc.line(start);
  // The marker's padding and border take about two columns.
  const limit = FOLDED_COMMENT_COLUMNS - commentMarker(end - start).length - 2;
  let columns = line.length;
  if (columns > limit) {
    const space = line.text.lastIndexOf(" ", limit);
    // A line without a space near the limit is cut at the limit.
    columns = space > limit / 2 ? space : limit;
  }
  return { from: line.from + columns, to: doc.line(end).to };
}

// The fold of the comment block that starts at a line.
const commentFolds = foldService.of((state, lineStart) => {
  const start = state.doc.lineAt(lineStart).number;
  const end = commentBlockEnd(state.doc, start);
  return end === null ? null : commentFold(state.doc, start, end);
});

// The fold gutter only computes its markers when the document or viewport
// changes, so new ranges come with a new gutter rather than into the old one.
function folding(ranges: Extension) {
  return [
    ranges,
    commentFolds,
    codeFolding({
      // A folded comment block shows how many lines it hides.
      preparePlaceholder: (state, range) => {
        const first = state.doc.lineAt(range.from);
        const hidden = state.doc.lineAt(range.to).number - first.number;
        return isComment(first.text) ? commentMarker(hidden) : "…";
      },
      placeholderDOM: (_view, onclick, text: string) => {
        const el = document.createElement("span");
        el.className = "cm-foldPlaceholder";
        el.textContent = text;
        el.title = "unfold";
        el.setAttribute("aria-label", "folded code");
        el.onclick = onclick;
        return el;
      },
    }),
    // An SVG chevron rather than a text glyph, which sits on the font's
    // baseline and so lower than the line's middle.
    foldGutter({ markerDOM: (open) => {
      const el = document.createElement("span");
      el.className = "cm-fold-marker" + (open ? "" : " cm-fold-marker--closed");
      el.innerHTML = CHEVRON;
      return el;
    } }),
  ];
}

interface GrammarViewOptions {
  source: string;
  name: string;
  ruleButtonHost: Element;
  tooltipHost: Element;
  panel?: HTMLElement | null;
}

// Mounts the view in `host`. `ruleButtonHost` receives the Go to rule button,
// `tooltipHost` the hover cards (an ancestor that has the --gv-* colors and
// does not clip), and `panel`, when given, delays the language server until it
// is first shown.
function mountGrammarView(host: HTMLElement, { source, name, ruleButtonHost, tooltipHost, panel }: GrammarViewOptions) {
  host.classList.add("gv-host");
  // CodeMirror gives the card container the editor's theme classes, whose
  // height: 100% would stretch it over the page; a zero-size box holds it.
  const cards = document.createElement("div");
  cards.className = "gv-cards";
  tooltipHost.append(cards);
  const lspSlot = new Compartment();
  const foldSlot = new Compartment();
  const view = new EditorView({
    parent: host,
    state: EditorState.create({
      doc: source,
      extensions: [
        lineNumbers(),
        // Mounted before the language server loads, so the code does not shift
        // when it does; the ranges arrive with a fresh gutter then.
        foldSlot.of(folding([])),
        lspSlot.of([]),
        // A card stays inside the visible part of the view. It opens above
        // its word, or below when there is no room above, and it moves left
        // when it would pass the right edge.
        tooltips({
          parent: cards,
          tooltipSpace: () => {
            const { left, right, top, bottom } = host.getBoundingClientRect();
            return { left, right, top: Math.max(top, 0), bottom: Math.min(bottom, window.innerHeight) };
          },
        }),
        drawSelection(),
        highlightActiveLine(),
        bracketMatching(),
        keymap.of(defaultKeymap),
        theme,
        EditorState.readOnly.of(true),
        EditorView.contentAttributes.of({ "aria-label": `${name} grammar (read-only)`, "aria-readonly": "true" }),
      ],
    }),
  });

  // The comment blocks are folded from the start, so the rules are what a
  // reader sees first. The folds are part of the first paint, and the text
  // does not shift when the language server loads.
  view.dispatch({
    effects: commentBlocks(view.state.doc).map(([start, end]) =>
      foldEffect.of(commentFold(view.state.doc, start, end)),
    ),
  });

  // Pinned to the corner, since it describes the whole editor.
  const readOnly = document.createElement("span");
  readOnly.className = "gp-readonly";
  readOnly.innerHTML = `${LOCK_ICON}<span>read-only</span>`;
  host.append(readOnly);

  const pick = quickPick(host, view);
  let features: ReturnType<typeof lspFeatures> | null = null;

  const ruleButton = document.createElement("button");
  ruleButton.type = "button";
  ruleButton.className = "gp-rule-search";
  ruleButton.disabled = true;
  ruleButton.innerHTML = `${SEARCH_ICON}<span>Go to rule</span>`;
  ruleButton.addEventListener("click", openRules);
  ruleButtonHost.append(ruleButton);

  function openRules() {
    if (!features) return;
    const start = view.state.selection.main;
    const scrollTop = view.scrollDOM.scrollTop;
    const items = [...features.rules.values()].map((r): QuickPickItem => ({
      label: r.symbol.name,
      detail: `${r.symbol.kind === 10 ? "lexical" : "syntax"} · line ${r.symbol.selectionRange.start.line + 1}`,
      rule: r,
      run: () => { features!.reveal(r.head.from, r.head.to, r.rule); view.focus(); },
    }));
    pick.open(items, {
      placeholder: "Go to rule",
      // Preview the rule under the highlighted entry, as Monaco does.
      onActive: (item) => view.dispatch({
        effects: EditorView.scrollIntoView(item.rule!.head.from, { y: "start", yMargin: 24 }),
      }),
      onCancel: () => {
        view.dispatch({ selection: start });
        view.scrollDOM.scrollTop = scrollTop;
      },
    });
  }

  function openReferences(name: Name) {
    const word = view.state.sliceDoc(name.definition.from, name.definition.to);
    const refs = features!.references(name.word.from).filter((r) => r.from !== name.definition.from);
    const items = refs.map((r): QuickPickItem => {
      const line = view.state.doc.lineAt(r.from);
      const indent = line.text.length - line.text.trimStart().length;
      const column = r.from - line.from;
      return {
        label: line.text.trim(),
        mark: [column - indent, column - indent + (r.to - r.from)],
        detail: `${line.number}:${column + 1}`,
        run: () => { features!.reveal(r.from, r.to); view.focus(); },
      };
    });
    pick.open(items, {
      placeholder: `${refs.length === 1 ? "1 reference" : `${refs.length} references`} to ${word}`,
    });
  }

  let started = false;
  const start = () => {
    if (panel) ruleButton.hidden = panel.hidden;
    if (started || panel?.hidden) return;
    started = true;
    import(/* @vite-ignore */ LSP_MODULE)
      .then(async (lsp: LspModule) => {
        await lsp.default();
        const symbols = JSON.parse(lsp.document_symbols(source)) as LspSymbol[];
        features = lspFeatures(lsp, source, symbols, view, openReferences);
        view.dispatch({ effects: [
          lspSlot.reconfigure(features.extensions),
          foldSlot.reconfigure(folding(features.foldRanges)),
        ] });
        ruleButton.disabled = false;
      })
      .catch((error) => console.error("Could not load the grammar language server", error));
  };
  if (panel) new MutationObserver(start).observe(panel, { attributes: true, attributeFilter: ["hidden"] });
  start();
}

// The hero's Grammar pane: the grammar is rendered into the page at build time,
// Go to rule sits at the end of the tab row, and the language server waits for
// the pane to be shown.
for (const pane of document.querySelectorAll<HTMLElement>(".hero .gp-grammar")) {
  const source = pane.querySelector("pre code")?.textContent?.replace(/\n$/, "");
  if (source == null) continue;
  const widget = pane.closest(".gp-widget")!;
  pane.replaceChildren();
  pane.removeAttribute("tabindex");
  pane.classList.add("gp-grammar--cm");
  mountGrammarView(pane, {
    source,
    name: /^\s*grammar\s+(\w+)/m.exec(source)?.[1] ?? "grammar",
    ruleButtonHost: widget.querySelector(".gp-tabbar")!,
    tooltipHost: widget,
    panel: pane.closest<HTMLElement>(".gp-pane"),
  });
}

// A grammar page: the grammar is fetched. In the page's Grammar | Playground
// widget, Go to rule sits in the tab row and the language server waits for the
// Grammar tab, as in the hero; on its own, Go to rule sits in a row above the
// editor and the language server starts right away.
for (const root of document.querySelectorAll<HTMLElement>(".grammar-view[data-src]")) {
  const widget = root.closest(".gp-widget");
  const box = document.createElement("div");
  box.className = "grammar-view-box";
  box.textContent = "Loading the grammar…";
  let bar = widget?.querySelector(".gp-tabbar");
  if (bar) {
    root.replaceChildren(box);
  } else {
    bar = document.createElement("div");
    bar.className = "grammar-view-bar";
    root.replaceChildren(bar, box);
  }
  fetch(root.dataset.src!)
    .then((response) => {
      if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
      return response.text();
    })
    .then((source) => {
      box.textContent = "";
      mountGrammarView(box, {
        source: source.replace(/\n$/, ""),
        name: root.dataset.name ?? "grammar",
        ruleButtonHost: bar!,
        tooltipHost: widget ?? root,
        panel: widget ? root.closest<HTMLElement>(".gp-pane") : undefined,
      });
    })
    .catch((error) => {
      box.textContent = "Could not load the grammar.";
      console.error("Could not load " + root.dataset.src, error);
    });
}

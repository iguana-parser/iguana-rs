<script lang="ts">
  import { onMount, onDestroy, tick } from "svelte";
  import * as monaco from "monaco-editor";

  import type { ParseError } from "./backend";
  import { codeFont, defineInputTheme, onThemeChange, remeasureOnFontLoad } from "./theme";
  import { TextPositions } from "./text-positions";

  interface HighlightSpan {
    start: number;
    end: number;
  }

  interface AmbiguityWarning {
    start: number;
    end: number;
    message: string;
  }

  interface Props {
    value?: string;
    readOnly?: boolean;
    error?: ParseError | null;
    ambiguities?: AmbiguityWarning[];
    highlightSpan?: HighlightSpan | null;
    consumedUntil?: number | null;
    currentIndex?: number | null;
    placeholder?: string;
    onchange?: (value: string) => void;
    // A click, with the selection after it in parser offsets. `start` and
    // `end` are equal for a caret.
    onclick?: (start: number, end: number) => void;
    // A change of the selection by a drag of the mouse or by the keyboard, in
    // parser offsets.
    onselect?: (start: number, end: number) => void;
    onescape?: () => void;
    initialViewState?: monaco.editor.ICodeEditorViewState | null;
    onSaveViewState?: (state: monaco.editor.ICodeEditorViewState | null) => void;
  }

  let {
    value = $bindable(""),
    readOnly = false,
    error = null,
    ambiguities = [],
    highlightSpan = null,
    consumedUntil = null,
    currentIndex = null,
    placeholder = "",
    onchange,
    onclick,
    onselect,
    onescape,
    initialViewState,
    onSaveViewState,
  }: Props = $props();

  let container: HTMLDivElement;
  let editor: monaco.editor.IStandaloneCodeEditor;
  let ignoreChange = false;
  let decorationIds: string[] = [];
  let stopRemeasure: (() => void) | undefined;
  let stopThemeSync: (() => void) | undefined;

  onMount(() => {
    // The ESM Monaco build ships no styles; load its stylesheet on first use so
    // hosts that use the CodeMirror editor never fetch it.
    if (!document.querySelector("link[data-monaco-css]")) {
      const link = document.createElement("link");
      link.rel = "stylesheet";
      link.href =
        "https://cdn.jsdelivr.net/npm/monaco-editor@0.56.0/min/vs/editor/editor.main.css";
      link.setAttribute("data-monaco-css", "");
      document.head.appendChild(link);
    }

    editor = monaco.editor.create(container, {
      value,
      language: "plaintext",
      theme: defineInputTheme(monaco.editor),
      readOnly,
      automaticLayout: true,
      minimap: { enabled: false },
      fontSize: 13,
      fontFamily: codeFont(),
      scrollBeyondLastLine: false,
      renderLineHighlight: "none",
      lineNumbers: "on",
      renderWhitespace: "all",
      padding: { top: 8 },
      colorDecorators: false,
      placeholder,
    });

    // Monaco normalizes mixed line endings to one EOL per model, so the bound
    // value follows the model text. The parser then parses the exact string
    // the editor shows, and the runtime's character indexes line up with it.
    value = editor.getValue();

    editor.onDidChangeModelContent(() => {
      if (ignoreChange) return;
      const newValue = editor.getValue();
      value = newValue;
      onchange?.(newValue);
    });

    stopRemeasure = remeasureOnFontLoad(monaco.editor);
    stopThemeSync = onThemeChange(() => monaco.editor.setTheme(defineInputTheme(monaco.editor)));

    // Monaco does not have a click event. A mouse-up reports the selection
    // that the click or the drag before it left.
    editor.onMouseUp(() => {
      const selection = editor.getSelection();
      if (onclick && selection) reportSelection(onclick, selection);
    });

    editor.onMouseDown(() => {
      dragged = false;
    });

    // An explicit change is a move of the cursor by the mouse or the keyboard.
    // The change that an edit of the text causes is not explicit.
    editor.onDidChangeCursorSelection((e) => {
      const empty = e.selection.isEmpty();
      if (!onselect || e.reason !== monaco.editor.CursorChangeReason.Explicit) return;
      const mouse = e.source === "mouse";
      if (mouse && !empty) dragged = true;
      // A plain click sets an empty selection, which the mouse-up reports. A
      // drag back to the point where it started also sets an empty selection,
      // which is reported here.
      if (mouse && empty && !dragged) return;
      reportSelection(onselect, e.selection);
    });

    editor.onKeyDown((e) => {
      if (e.keyCode === monaco.KeyCode.Escape) {
        onescape?.();
      }
    });

    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.Period, () => {
      editor.trigger("keyboard", "editor.action.marker.next", null);
    });
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyL, () => {
      editor.trigger("keyboard", "editor.action.gotoLine", null);
    });

    // Restore cursor, scroll, and selection from the previous mount so a mode
    // switch returns the editor to where the user left it.
    if (initialViewState) editor.restoreViewState(initialViewState);
  });

  onDestroy(() => {
    onSaveViewState?.(editor?.saveViewState() ?? null);
    stopRemeasure?.();
    stopThemeSync?.();
    editor?.dispose();
  });

  // Exported so a host can focus the input editor, e.g. on a mode switch.
  export function focus() {
    editor?.focus();
  }

  // Sync external value changes into the editor. Reading the value back picks
  // up Monaco's line-ending normalization (see the mount-time sync); the
  // re-run this triggers finds the two equal and stops.
  $effect(() => {
    if (editor && value !== editor.getValue()) {
      ignoreChange = true;
      editor.setValue(value);
      ignoreChange = false;
      value = editor.getValue();
    }
  });

  // Sync readOnly
  $effect(() => {
    editor?.updateOptions({ readOnly });
  });

  // The runtime's offsets are in characters, and a Monaco column is in UTF-16
  // code units. Every marker and decoration gets its position from the model's
  // `TextPositions`, and the click handler converts the other way. The
  // positions are rebuilt only when the model text changes.
  let modelPositions: { versionId: number; positions: TextPositions } | null = null;

  function positions(model: monaco.editor.ITextModel): TextPositions {
    const versionId = model.getVersionId();
    if (modelPositions === null || modelPositions.versionId !== versionId) {
      modelPositions?.positions.free();
      modelPositions = { versionId, positions: new TextPositions(model.getValue()) };
    }
    return modelPositions.positions;
  }

  // Whether the mouse has selected characters since its button went down.
  let dragged = false;

  // Whether the highlighted span is the answer to a selection in this editor.
  // Such a span is not scrolled into view. The caret is in it or next to it,
  // and Monaco already keeps the caret in view. A token larger than the
  // viewport would otherwise scroll the editor away from the caret.
  let ownSelection = false;

  // Reports `selection` to `report` in parser offsets.
  function reportSelection(report: (start: number, end: number) => void, selection: monaco.Selection) {
    const offset = (position: monaco.Position) =>
      positions(editor.getModel()!).offset(position.lineNumber - 1, position.column - 1);
    ownSelection = true;
    report(offset(selection.getStartPosition()), offset(selection.getEndPosition()));
    // The effect that scrolls to the span has run when `tick` resolves.
    tick().then(() => (ownSelection = false));
  }

  // Makes the selection a caret at its position. A node that a view selects
  // is highlighted with the color of the selection, and a selection left from
  // a drag would look like a part of the node.
  export function collapseSelection() {
    const position = editor?.getPosition();
    if (position && !editor.getSelection()?.isEmpty()) editor.setPosition(position);
  }

  // Monaco counts lines and columns from 1.
  function positionAt(model: monaco.editor.ITextModel, index: number): monaco.Position {
    const [line, column] = positions(model).position(index);
    return new monaco.Position(line + 1, column + 1);
  }

  // Update error markers
  $effect(() => {
    const model = editor?.getModel();
    if (!model) return;

    if (error) {
      const startPos = positionAt(model, error.span.left_extent);
      const endPos = positionAt(model, error.span.right_extent);
      // An empty span (a failure at the end of the input) still marks one
      // column; Monaco tolerates a column past the end of the line.
      const emptySpan = endPos.lineNumber === startPos.lineNumber && endPos.column === startPos.column;
      monaco.editor.setModelMarkers(model, "parse-error", [
        {
          startLineNumber: startPos.lineNumber,
          startColumn: startPos.column,
          endLineNumber: endPos.lineNumber,
          endColumn: emptySpan ? startPos.column + 1 : endPos.column,
          severity: monaco.MarkerSeverity.Error,
          message: `Parse error: ${error.message}`,
        },
      ]);
    } else {
      monaco.editor.setModelMarkers(model, "parse-error", []);
    }
  });

  // Update ambiguity markers (warnings, one per outermost Amb span)
  $effect(() => {
    const model = editor?.getModel();
    if (!model) return;

    const markers = ambiguities.map((a) => {
      const startPos = positionAt(model, a.start);
      const endPos = positionAt(model, a.end);
      return {
        startLineNumber: startPos.lineNumber,
        startColumn: startPos.column,
        endLineNumber: endPos.lineNumber,
        endColumn: endPos.column,
        severity: monaco.MarkerSeverity.Warning,
        message: a.message,
      };
    });
    monaco.editor.setModelMarkers(model, "ambiguity", markers);
  });

  // Update decorations (highlight span, consumed, current)
  $effect(() => {
    if (!editor) return;
    const model = editor.getModel();
    if (!model) return;

    const decorations: monaco.editor.IModelDeltaDecoration[] = [];

    // Consumed characters (green background)
    if (consumedUntil !== null && consumedUntil > 0) {
      const startPos = positionAt(model, 0);
      const endPos = positionAt(model, consumedUntil);
      decorations.push({
        range: new monaco.Range(startPos.lineNumber, startPos.column, endPos.lineNumber, endPos.column),
        options: { className: "input-consumed" },
      });
    }

    // Current character (blue background)
    if (currentIndex !== null) {
      const startPos = positionAt(model, currentIndex);
      const endPos = positionAt(model, currentIndex + 1);
      decorations.push({
        range: new monaco.Range(startPos.lineNumber, startPos.column, endPos.lineNumber, endPos.column),
        options: { className: "input-current" },
      });
    }

    // Selected span highlight
    if (highlightSpan) {
      const startPos = positionAt(model, highlightSpan.start);
      if (highlightSpan.start < highlightSpan.end) {
        // Non-empty span: blue background
        const endPos = positionAt(model, highlightSpan.end);
        decorations.push({
          range: new monaco.Range(startPos.lineNumber, startPos.column, endPos.lineNumber, endPos.column),
          options: { className: "input-highlight-span" },
        });
      } else {
        // Empty span: vertical bar at position
        decorations.push({
          range: new monaco.Range(startPos.lineNumber, startPos.column, startPos.lineNumber, startPos.column),
          options: { className: "input-highlight-caret" },
        });
      }
    }

    decorationIds = editor.deltaDecorations(decorationIds, decorations);
  });

  // Scroll the highlighted span into view when it changes (e.g. selecting a node
  // in the parse tree / SPPF / s-expression). Depends only on highlightSpan, so a
  // selection reveals its text, but unrelated decoration updates do not scroll.
  $effect(() => {
    if (!editor || !highlightSpan || ownSelection) return;
    const model = editor.getModel();
    if (!model) return;
    const startPos = positionAt(model, highlightSpan.start);
    const endPos = positionAt(model, highlightSpan.end);
    const range = new monaco.Range(startPos.lineNumber, startPos.column, endPos.lineNumber, endPos.column);
    editor.revealRangeInCenterIfOutsideViewport(range, monaco.editor.ScrollType.Smooth);
  });
</script>

<div class="input-editor-container" bind:this={container}></div>

<style>
  .input-editor-container {
    width: 100%;
    height: 100%;
  }

  :global(.input-consumed) {
    background-color: rgba(106, 153, 85, 0.3);
  }

  :global(.input-current) {
    background-color: #264f78;
  }

  :global(.input-highlight-span) {
    background-color: var(--iguana-selection, #264f78);
  }

  :global(.input-highlight-caret) {
    border-left: 2px solid var(--iguana-accent, #569cd6);
  }
</style>

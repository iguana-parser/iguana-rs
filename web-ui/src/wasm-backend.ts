import type { Highlight, ParserBackend, ParseSummary, ParseTreeResult, Span } from "./backend";
import { buildDisplayGraph, type DisplayOptions, type ParseTreeData } from "./parse-tree-graph";

// The wasm wrapper's exported parse function. It returns the runtime's
// WasmParseOutput as a JSON string for any parse that ran. With `highlight`,
// the output also has the highlighting of the input. The last three arguments
// are the display options, which the wrapper applies to the tree. The function
// throws when the parser could not run at all (e.g. an unknown start
// nonterminal).
export type WasmParse = (
  input: string,
  startNonterminal: string,
  highlight: boolean,
  showLayout: boolean,
  showEmpty: boolean,
  showWrappers: boolean,
) => string;

// The runtime's WasmParseOutput: the summary's fields, the tree to show, the
// highlights, and the spans of the ambiguities of the whole tree.
export interface WasmParseOutput extends ParseSummary {
  parse_tree: ParseTreeData | null;
  highlights: Highlight[] | null;
  ambiguities: Span[];
}

// The result of a parse as the worker sends it to the page: the output as the
// JSON string of the wrapper, or an error when the parser could not run. The
// page reads the JSON, because an object would be copied to the page node by
// node.
export type WasmParseResult = { json: string } | { error: string };

// The message of a caught value, which is not always an Error.
const errorMessage = (e: unknown) => (e instanceof Error ? e.message : String(e));

// Parses `input` with the wasm wrapper's parse function. The wrapper does the
// parse and writes the tree, so a parse is a single call.
//
// The wrapper shows the layout as a whole or hides it. With only one of
// `showWhitespace` and `showComments`, the wrapper is asked for the layout, and
// `buildDisplayGraph` takes the other kind out of the tree here, in the worker.
// The page then reads a tree without the layout nodes that it does not show.
export function parseWithWasm(
  wasmParse: WasmParse,
  input: string,
  startNonterminal: string,
  options: DisplayOptions,
): WasmParseResult {
  try {
    const json = wasmParse(
      input,
      startNonterminal,
      true,
      options.showWhitespace || options.showComments,
      options.showEmpty,
      options.showWrappers,
    );
    if (options.showWhitespace === options.showComments) return { json };
    const output: WasmParseOutput = JSON.parse(json);
    // The wrapper of another version of Iguana writes the tree as a string,
    // which the page reports (`treeResult`).
    if (output.parse_tree === null || typeof output.parse_tree !== "object") return { json };
    output.parse_tree = buildDisplayGraph(output.parse_tree, options, input, true);
    return { json: JSON.stringify(output) };
  } catch (e) {
    return { error: errorMessage(e) };
  }
}

// A message from the page to the parse worker: the address of the wasm
// wrapper's JavaScript module to load, the compiled wasm module to initialize
// the wrapper with, or an input to parse. The page compiles the wasm module,
// because its download can start before the viewer's script runs. The address
// has its own message, which the page sends first, so the worker imports the
// wrapper while the wasm module compiles.
export type ParseWorkerRequest =
  | { type: "load"; parserUrl: string }
  | { type: "module"; module: WebAssembly.Module }
  | { type: "parse"; id: number; input: string; startNonterminal: string; options: DisplayOptions };

// A message from the parse worker to the page: the outcome of loading the
// parser, or the result of the parse request `id`.
export type ParseWorkerReply =
  | { type: "ready" }
  | { type: "loadError"; message: string }
  | { type: "result"; id: number; result: WasmParseResult };

// The part of a Worker that WasmBackend uses.
export interface ParseWorker {
  postMessage(message: ParseWorkerRequest): void;
  onmessage: ((event: MessageEvent<ParseWorkerReply>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
}

// The worker's side of the messages: `scope` is the worker's global scope, and
// `load` imports the wasm wrapper at an address, initializes it with the
// compiled wasm module once the page has sent it, and returns its parse
// function. The viewer's worker script calls this. The script is the host's,
// because the bundler of the host builds it.
export function serveParser(
  scope: {
    postMessage(message: ParseWorkerReply): void;
    onmessage: ((event: MessageEvent<ParseWorkerRequest>) => void) | null;
  },
  load: (parserUrl: string, module: Promise<WebAssembly.Module>) => Promise<WasmParse>,
): void {
  let wasmParse: WasmParse | null = null;
  let provideModule: (module: WebAssembly.Module) => void;
  const module = new Promise<WebAssembly.Module>((resolve) => (provideModule = resolve));
  scope.onmessage = ({ data }) => {
    if (data.type === "module") {
      provideModule(data.module);
      return;
    }
    if (data.type === "load") {
      load(data.parserUrl, module).then(
        (parse) => {
          wasmParse = parse;
          scope.postMessage({ type: "ready" });
        },
        (e) => scope.postMessage({ type: "loadError", message: errorMessage(e) }),
      );
      return;
    }
    const result = wasmParse
      ? parseWithWasm(wasmParse, data.input, data.startNonterminal, data.options)
      : { error: "The parser is not loaded." };
    scope.postMessage({ type: "result", id: data.id, result });
  };
}

// Drives a generated parser compiled to wasm that runs in a worker, so a parse
// does not block the page.
export class WasmBackend implements ParserBackend {
  private nextId = 0;
  // The message of the worker's failure, once it has failed.
  private failure: string | null = null;
  private pending = new Map<number, (result: ParseTreeResult | { error: string }) => void>();

  private constructor(private worker: ParseWorker) {}

  // Loads the wasm wrapper at `parserUrl` in `worker`, and initializes it with
  // the compiled wasm `module`. The promise resolves to the backend when the
  // parser is ready, and rejects when the wrapper does not load or the module
  // does not compile.
  static load(
    worker: ParseWorker,
    parserUrl: string,
    module: Promise<WebAssembly.Module>,
  ): Promise<WasmBackend> {
    return new Promise((resolve, reject) => {
      const backend = new WasmBackend(worker);
      worker.onerror = (event) => {
        const message = event.message || "The parse worker failed.";
        reject(new Error(message));
        // A failed worker may not reply again, so its parses in flight and
        // every later parse get the failure as their result.
        backend.failure = message;
        for (const settle of backend.pending.values()) settle({ error: message });
        backend.pending.clear();
      };
      worker.onmessage = ({ data }) => {
        if (data.type === "ready") resolve(backend);
        else if (data.type === "loadError") reject(new Error(data.message));
        else {
          // A result that cannot be read still answers its request, so the
          // requests after it are not held back.
          let result: ParseTreeResult | { error: string };
          try {
            result = treeResult(data.result);
          } catch (e) {
            result = { error: errorMessage(e) };
          }
          backend.pending.get(data.id)?.(result);
          backend.pending.delete(data.id);
        }
      };
      worker.postMessage({ type: "load", parserUrl });
      module.then((module) => worker.postMessage({ type: "module", module }), reject);
    });
  }

  parse(
    input: string,
    startNonterminal: string,
    options: DisplayOptions,
  ): Promise<ParseTreeResult | { error: string }> {
    if (this.failure !== null) return Promise.resolve({ error: this.failure });
    return new Promise((resolve) => {
      const id = this.nextId++;
      this.pending.set(id, resolve);
      this.worker.postMessage({ type: "parse", id, input, startNonterminal, options });
    });
  }
}

const STALE_VIEWER =
  "The files of the viewer are of two versions. Reload the page to load them again.";

const OTHER_VERSION =
  "The parser was generated by another version of Iguana than the viewer. " +
  "Generate it again with `iguana generate --wasm`.";

// The result of the worker as the ParseView takes it.
function treeResult(result: WasmParseResult): ParseTreeResult | { error: string } {
  if ("error" in result) return result;
  // The worker script of another version of the viewer replies with another
  // shape. The page and the worker are files of one viewer, so this happens
  // only when the browser has an old copy of one of them.
  if (typeof result.json !== "string") return { error: STALE_VIEWER };
  const output: WasmParseOutput = JSON.parse(result.json);
  // The wrapper of another version of Iguana writes another output: without
  // the ambiguities, and with the tree as a string.
  if (!Array.isArray(output.ambiguities)) return { error: OTHER_VERSION };
  const { parse_tree, highlights, ambiguities, ...summary } = output;
  // The wasm wrapper throws on an unexpected error, so an output it returns is
  // always a normal parse result.
  return {
    summary,
    unexpected_error: null,
    treeJson: null,
    displayTree: parse_tree,
    ambiguities,
    highlights,
  };
}

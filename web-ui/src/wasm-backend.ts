import type { Highlight, ParserBackend, ParseSummary, ParseTreeResult } from "./backend";

// The wasm wrapper's exported parse function. It returns the runtime's
// WasmParseOutput as a JSON string for any parse that ran. With `highlight`,
// the output also has the highlighting of the input. The function throws when
// the parser could not run at all (e.g. an unknown start nonterminal).
export type WasmParse = (input: string, startNonterminal: string, highlight: boolean) => string;

// The runtime's WasmParseOutput: the summary's fields, the tree JSON, and the
// highlights.
export interface WasmParseOutput extends ParseSummary {
  parse_tree: string | null;
  highlights: Highlight[] | null;
}

// Parses `input` with the wasm wrapper's parse function and decodes its reply.
// The wrapper does the parse and serializes the tree, so a parse is a single
// call.
export function parseWithWasm(
  wasmParse: WasmParse,
  input: string,
  startNonterminal: string,
): ParseTreeResult | { error: string } {
  let output: WasmParseOutput;
  try {
    output = JSON.parse(wasmParse(input, startNonterminal, true));
  } catch (e) {
    return { error: e instanceof Error ? e.message : String(e) };
  }
  const { parse_tree, highlights, ...summary } = output;
  // The wasm wrapper throws on an unexpected error (caught above), so an
  // output it returns is always a normal parse result.
  return { summary, unexpected_error: null, treeJson: parse_tree, highlights };
}

// A message from the page to the parse worker: the address of the wasm
// wrapper's JavaScript module to load, or an input to parse.
export type ParseWorkerRequest =
  | { type: "load"; parserUrl: string }
  | { type: "parse"; id: number; input: string; startNonterminal: string };

// A message from the parse worker to the page: the outcome of loading the
// parser, or the result of the parse request `id`.
export type ParseWorkerReply =
  | { type: "ready" }
  | { type: "loadError"; message: string }
  | { type: "result"; id: number; result: ParseTreeResult | { error: string } };

// The part of a Worker that WasmBackend uses.
export interface ParseWorker {
  postMessage(message: ParseWorkerRequest): void;
  onmessage: ((event: MessageEvent<ParseWorkerReply>) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
}

// The worker's side of the messages: `scope` is the worker's global scope, and
// `load` imports and initializes the wasm wrapper at an address and returns
// its parse function. The viewer's worker script calls this. The script is the
// host's, because the bundler of the host builds it.
export function serveParser(
  scope: {
    postMessage(message: ParseWorkerReply): void;
    onmessage: ((event: MessageEvent<ParseWorkerRequest>) => void) | null;
  },
  load: (parserUrl: string) => Promise<WasmParse>,
): void {
  let wasmParse: WasmParse | null = null;
  scope.onmessage = ({ data }) => {
    if (data.type === "load") {
      load(data.parserUrl).then(
        (parse) => {
          wasmParse = parse;
          scope.postMessage({ type: "ready" });
        },
        (e) =>
          scope.postMessage({ type: "loadError", message: e instanceof Error ? e.message : String(e) }),
      );
      return;
    }
    const result = wasmParse
      ? parseWithWasm(wasmParse, data.input, data.startNonterminal)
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

  // Loads the wasm wrapper at `parserUrl` in `worker`. The promise resolves to
  // the backend when the parser is ready, and rejects when it does not load.
  static load(worker: ParseWorker, parserUrl: string): Promise<WasmBackend> {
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
          backend.pending.get(data.id)?.(data.result);
          backend.pending.delete(data.id);
        }
      };
      worker.postMessage({ type: "load", parserUrl });
    });
  }

  parse(input: string, startNonterminal: string): Promise<ParseTreeResult | { error: string }> {
    if (this.failure !== null) return Promise.resolve({ error: this.failure });
    return new Promise((resolve) => {
      const id = this.nextId++;
      this.pending.set(id, resolve);
      this.worker.postMessage({ type: "parse", id, input, startNonterminal });
    });
  }
}

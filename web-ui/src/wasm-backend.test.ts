import { describe, expect, it } from "vitest";

import type { DisplayOptions } from "./parse-tree-graph";
import {
  type ParseWorker,
  type ParseWorkerReply,
  type ParseWorkerRequest,
  type WasmParse,
  type WasmParseOutput,
  WasmBackend,
  parseWithWasm,
  serveParser,
} from "./wasm-backend";

const highlights = [{ span: { left_extent: 0, right_extent: 1 }, group: "keyword" }];
const ambiguities = [{ left_extent: 0, right_extent: 1 }];
const options: DisplayOptions = { showWhitespace: false, showComments: false, showEmpty: true, showWrappers: false };

// The tree of one token named `a`, which spans the input.
function tokenTree(end: number) {
  const token = { id: 0, kind: "Token" as const, label: "a", start: 0, end, origin: null };
  return { layout_name: "Layout", nodes: [token], edges: [] };
}

const success: WasmParseOutput = {
  error: null,
  parse_ms: 2,
  tree_construction_ms: 1,
  parse_tree: tokenTree(1),
  highlights,
  ambiguities,
};

const failure: WasmParseOutput = {
  error: { span: { left_extent: 4, right_extent: 7 }, message: "Expected Id" },
  parse_ms: null,
  tree_construction_ms: null,
  parse_tree: null,
  highlights: null,
  ambiguities: [],
};

describe("parseWithWasm", () => {
  it("passes the display options and returns the JSON of the wrapper", () => {
    const calls: unknown[][] = [];
    const wasmParse: WasmParse = (...args) => {
      calls.push(args);
      return JSON.stringify(success);
    };
    expect(parseWithWasm(wasmParse, "a", "S", options)).toEqual({ json: JSON.stringify(success) });
    expect(calls).toEqual([["a", "S", true, false, true, false]]);
  });

  it("asks for the layout and keeps only the comments of it", () => {
    // `a /*c*/`: the token `a`, and a layout with a space and a comment.
    const tree = {
      layout_name: "Layout",
      nodes: [
        { id: 0, kind: "Nonterminal" as const, label: "S", start: 0, end: 7 },
        { id: 1, kind: "Token" as const, label: "a", start: 0, end: 1 },
        { id: 2, kind: "Nonterminal" as const, label: "Layout", start: 1, end: 7 },
        { id: 3, kind: "Token" as const, label: "WS", start: 1, end: 2 },
        { id: 4, kind: "Token" as const, label: "Comment", start: 2, end: 7 },
      ],
      edges: [{ src: 0, dest: 1 }, { src: 0, dest: 2 }, { src: 2, dest: 3 }, { src: 2, dest: 4 }],
    };
    const calls: unknown[][] = [];
    const wasmParse: WasmParse = (...args) => {
      calls.push(args);
      return JSON.stringify({ ...success, parse_tree: tree });
    };
    const result = parseWithWasm(wasmParse, "a /*c*/", "S", { ...options, showComments: true });
    expect(calls).toEqual([["a /*c*/", "S", true, true, true, false]]);
    const output: WasmParseOutput = JSON.parse((result as { json: string }).json);
    expect(output.parse_tree?.nodes.map((n) => n.id)).toEqual([0, 1, 2, 4]);
    expect(output.ambiguities).toEqual(ambiguities);
  });

  it("reports a throwing parser as a host-level error", () => {
    const throwing: WasmParse = () => {
      throw new Error("unknown start nonterminal: X");
    };
    expect(parseWithWasm(throwing, "a", "X", options)).toEqual({
      error: "unknown start nonterminal: X",
    });
  });
});

// The compiled wasm module that the page passes. The tests' worker does not
// instantiate it.
const parserModule = Promise.resolve({} as WebAssembly.Module);

// A page and a worker scope joined by their messages, which are delivered in
// a later task as a Worker's are.
function workerPair(
  load: (parserUrl: string, module: Promise<WebAssembly.Module>) => Promise<WasmParse>,
): ParseWorker {
  const scope = {
    onmessage: null as ((event: MessageEvent<ParseWorkerRequest>) => void) | null,
    postMessage: (message: ParseWorkerReply) =>
      setTimeout(() => worker.onmessage?.({ data: message } as MessageEvent<ParseWorkerReply>), 0),
  };
  const worker: ParseWorker = {
    onmessage: null,
    onerror: null,
    postMessage: (message) =>
      setTimeout(() => scope.onmessage?.({ data: message } as MessageEvent<ParseWorkerRequest>), 0),
  };
  serveParser(scope, load);
  return worker;
}

// A backend whose parser replies with `reply` for an input.
function backendReplying(reply: (input: string) => string): Promise<WasmBackend> {
  return WasmBackend.load(
    workerPair(async () => reply),
    "/wasm/pkg/parser.js",
    parserModule,
  );
}

describe("WasmBackend", () => {
  it("parses in the worker after the parser loads", async () => {
    const loaded: string[] = [];
    const worker = workerPair(async (parserUrl) => {
      loaded.push(parserUrl);
      return (input) => JSON.stringify({ ...success, parse_tree: tokenTree(input.length) });
    });
    const backend = await WasmBackend.load(worker, "/wasm/pkg/parser.js", parserModule);
    expect(loaded).toEqual(["/wasm/pkg/parser.js"]);
    const [first, second] = await Promise.all([
      backend.parse("a", "S", options),
      backend.parse("ab", "S", options),
    ]);
    expect(first).toEqual({
      summary: { error: null, parse_ms: 2, tree_construction_ms: 1 },
      unexpected_error: null,
      treeJson: null,
      displayTree: tokenTree(1),
      ambiguities,
      highlights,
    });
    expect(second).toMatchObject({ displayTree: tokenTree(2) });
  });

  it("returns a parse failure as a normal result", async () => {
    const backend = await backendReplying(() => JSON.stringify(failure));
    expect(await backend.parse("a", "S", options)).toEqual({
      summary: { error: failure.error, parse_ms: null, tree_construction_ms: null },
      unexpected_error: null,
      treeJson: null,
      displayTree: null,
      ambiguities: [],
      highlights: null,
    });
  });

  it("answers a request whose result cannot be read", async () => {
    const backend = await backendReplying(() => "not json");
    expect(await backend.parse("a", "S", options)).toEqual({ error: expect.any(String) });
    // The request after it is answered too.
    expect(await backend.parse("a", "S", options)).toEqual({ error: expect.any(String) });
  });

  it("reports the output of another version of the wrapper", async () => {
    // The wrapper of an earlier version wrote the tree as a string, and did
    // not write the ambiguities.
    const earlier = { error: null, parse_ms: 2, tree_construction_ms: 1, parse_tree: "{}" };
    const backend = await backendReplying(() => JSON.stringify(earlier));
    expect(await backend.parse("a", "S", options)).toEqual({
      error: expect.stringContaining("another version of Iguana"),
    });
  });

  it("reports the reply of the worker of another version of the viewer", async () => {
    const worker = workerPair(async () => () => JSON.stringify(success));
    const backend = await WasmBackend.load(worker, "/wasm/pkg/parser.js", parserModule);
    // The worker of an earlier version replied with the result for the view.
    const earlier = { summary: null, unexpected_error: null, treeJson: "{}", highlights: null };
    worker.postMessage = () =>
      worker.onmessage?.({
        data: { type: "result", id: 0, result: earlier },
      } as unknown as MessageEvent<ParseWorkerReply>);
    expect(await backend.parse("a", "S", options)).toEqual({
      error: expect.stringContaining("Reload the page"),
    });
  });

  it("rejects when the parser does not load", async () => {
    const worker = workerPair(() => Promise.reject(new Error("404")));
    await expect(WasmBackend.load(worker, "/missing.js", parserModule)).rejects.toThrow("404");
  });

  it("initializes the parser with the module that the page compiled", async () => {
    const module = {} as WebAssembly.Module;
    let received: WebAssembly.Module | null = null;
    const worker = workerPair(async (_parserUrl, module) => {
      received = await module;
      return () => JSON.stringify(success);
    });
    await WasmBackend.load(worker, "/wasm/pkg/parser.js", Promise.resolve(module));
    expect(received).toBe(module);
  });

  it("rejects when the wasm module does not compile", async () => {
    const worker = workerPair(async (_parserUrl, module) => {
      await module;
      return () => JSON.stringify(success);
    });
    const load = WasmBackend.load(worker, "/wasm/pkg/parser.js", Promise.reject(new Error("bad")));
    await expect(load).rejects.toThrow("bad");
  });

  it("answers the parses in flight when the worker fails", async () => {
    const worker = workerPair(async () => () => JSON.stringify(success));
    const backend = await WasmBackend.load(worker, "/wasm/pkg/parser.js", parserModule);
    const parse = backend.parse("a", "S", options);
    worker.onerror?.({ message: "out of memory" } as ErrorEvent);
    expect(await parse).toEqual({ error: "out of memory" });
  });

  it("answers the parses made after the worker failed", async () => {
    const worker = workerPair(async () => () => JSON.stringify(success));
    const backend = await WasmBackend.load(worker, "/wasm/pkg/parser.js", parserModule);
    worker.onerror?.({ message: "out of memory" } as ErrorEvent);
    // A failed worker does not reply.
    worker.postMessage = () => {};
    expect(await backend.parse("a", "S", options)).toEqual({ error: "out of memory" });
  });
});

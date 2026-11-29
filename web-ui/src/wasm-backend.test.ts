import { describe, expect, it } from "vitest";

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

const success: WasmParseOutput = {
  error: null,
  parse_ms: 2,
  tree_construction_ms: 1,
  parse_tree: '{"id":0}',
  highlights,
};

const failure: WasmParseOutput = {
  error: { span: { left_extent: 4, right_extent: 7 }, message: "Expected Id" },
  parse_ms: null,
  tree_construction_ms: null,
  parse_tree: null,
  highlights: null,
};

describe("parseWithWasm", () => {
  it("splits the reply into the summary, the tree, and the highlights", () => {
    expect(parseWithWasm(() => JSON.stringify(success), "a", "S")).toEqual({
      summary: { error: null, parse_ms: 2, tree_construction_ms: 1 },
      unexpected_error: null,
      treeJson: '{"id":0}',
      highlights,
    });
  });

  it("returns a parse failure as a normal result", () => {
    expect(parseWithWasm(() => JSON.stringify(failure), "a", "S")).toEqual({
      summary: { error: failure.error, parse_ms: null, tree_construction_ms: null },
      unexpected_error: null,
      treeJson: null,
      highlights: null,
    });
  });

  it("reports a throwing parser as a host-level error", () => {
    const throwing: WasmParse = () => {
      throw new Error("unknown start nonterminal: X");
    };
    expect(parseWithWasm(throwing, "a", "X")).toEqual({ error: "unknown start nonterminal: X" });
  });

  it("reports a reply that is not JSON as a host-level error", () => {
    expect(parseWithWasm(() => "not json", "a", "S")).toEqual({ error: expect.any(String) });
  });
});

// A page and a worker scope joined by their messages, which are delivered in
// a later task as a Worker's are.
function workerPair(load: (parserUrl: string) => Promise<WasmParse>): ParseWorker {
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

describe("WasmBackend", () => {
  it("parses in the worker after the parser loads", async () => {
    const loaded: string[] = [];
    const worker = workerPair(async (parserUrl) => {
      loaded.push(parserUrl);
      return (input) => JSON.stringify({ ...success, parse_tree: JSON.stringify({ input }) });
    });
    const backend = await WasmBackend.load(worker, "/wasm/pkg/parser.js");
    expect(loaded).toEqual(["/wasm/pkg/parser.js"]);
    const [first, second] = await Promise.all([backend.parse("a", "S"), backend.parse("b", "S")]);
    expect(first).toMatchObject({ treeJson: '{"input":"a"}' });
    expect(second).toMatchObject({ treeJson: '{"input":"b"}' });
  });

  it("rejects when the parser does not load", async () => {
    const worker = workerPair(() => Promise.reject(new Error("404")));
    await expect(WasmBackend.load(worker, "/missing.js")).rejects.toThrow("404");
  });

  it("answers the parses in flight when the worker fails", async () => {
    const worker = workerPair(async () => () => JSON.stringify(success));
    const backend = await WasmBackend.load(worker, "/wasm/pkg/parser.js");
    const parse = backend.parse("a", "S");
    worker.onerror?.({ message: "out of memory" } as ErrorEvent);
    expect(await parse).toEqual({ error: "out of memory" });
  });

  it("answers the parses made after the worker failed", async () => {
    const worker = workerPair(async () => () => JSON.stringify(success));
    const backend = await WasmBackend.load(worker, "/wasm/pkg/parser.js");
    worker.onerror?.({ message: "out of memory" } as ErrorEvent);
    // A failed worker does not reply.
    worker.postMessage = () => {};
    expect(await backend.parse("a", "S")).toEqual({ error: "out of memory" });
  });
});

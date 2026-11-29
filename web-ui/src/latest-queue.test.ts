import { describe, expect, it, vi } from "vitest";

import { LatestQueue } from "./latest-queue";

// A run function whose requests finish when the test says so.
function manualRuns() {
  const started: string[] = [];
  const finish: Array<(error?: Error) => void> = [];
  const run = (request: string) =>
    new Promise<void>((resolve, reject) => {
      started.push(request);
      finish.push((error) => (error ? reject(error) : resolve()));
    });
  // Lets the queue's continuation after a finished request run.
  const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));
  return { started, finish, run, settle };
}

describe("LatestQueue", () => {
  it("runs a request at once when no request is running", () => {
    const { started, run } = manualRuns();
    new LatestQueue(run).submit("a");
    expect(started).toEqual(["a"]);
  });

  it("runs only the newest of the requests submitted during a run", async () => {
    const { started, finish, run, settle } = manualRuns();
    const queue = new LatestQueue(run);
    queue.submit("a");
    queue.submit("b");
    queue.submit("c");
    expect(started).toEqual(["a"]);
    finish[0]();
    await settle();
    expect(started).toEqual(["a", "c"]);
    finish[1]();
    await settle();
    expect(started).toEqual(["a", "c"]);
  });

  it("runs the waiting request after a failed run", async () => {
    const { started, finish, run, settle } = manualRuns();
    const logged = vi.spyOn(console, "error").mockImplementation(() => {});
    const queue = new LatestQueue(run);
    queue.submit("a");
    queue.submit("b");
    finish[0](new Error("failed"));
    await settle();
    expect(started).toEqual(["a", "b"]);
    expect(logged).toHaveBeenCalledOnce();
    logged.mockRestore();
  });

  it("does not run a cleared request", async () => {
    const { started, finish, run, settle } = manualRuns();
    const queue = new LatestQueue(run);
    queue.submit("a");
    queue.submit("b");
    queue.clear();
    finish[0]();
    await settle();
    expect(started).toEqual(["a"]);
    queue.submit("c");
    expect(started).toEqual(["a", "c"]);
  });
});

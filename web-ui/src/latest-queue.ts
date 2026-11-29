// A queue that runs one request at a time and keeps only the newest of the
// requests submitted while one runs. A parser that takes longer than the gap
// between two edits then parses the latest input next, and the inputs in
// between are not parsed.
export class LatestQueue<T> {
  private running = false;
  private waiting: T | null = null;

  constructor(private run: (request: T) => Promise<void>) {}

  // Runs `request`, or keeps it for when the running request finishes. A
  // request already waiting is replaced.
  submit(request: T): void {
    if (this.running) {
      this.waiting = request;
      return;
    }
    void this.start(request);
  }

  // Removes the waiting request. The running request finishes.
  clear(): void {
    this.waiting = null;
  }

  private async start(request: T): Promise<void> {
    this.running = true;
    try {
      await this.run(request);
    } catch (e) {
      // A request that fails must not hold back the request waiting behind it.
      console.error(e);
    } finally {
      this.running = false;
      const next = this.waiting;
      this.waiting = null;
      if (next !== null) void this.start(next);
    }
  }
}

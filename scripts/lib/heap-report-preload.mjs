// Preloaded into a Node process run with --expose-gc. It reports to the file
// HEAP_REPORT names the most heap the process kept: the heap in use after each
// major garbage collection, and after collecting everything when it exits. A
// typecheck keeps its whole program to the end; a bundler lets go as it goes.
import fs from "node:fs";
import { constants, PerformanceObserver } from "node:perf_hooks";

let kept = 0;
if (process.env.HEAP_REPORT) {
  new PerformanceObserver((list) => {
    for (const entry of list.getEntries())
      if (entry.detail?.kind === constants.NODE_PERFORMANCE_GC_MAJOR)
        kept = Math.max(kept, process.memoryUsage().heapUsed);
  }).observe({ entryTypes: ["gc"] });
  process.on("exit", (code) => {
    globalThis.gc?.();
    kept = Math.max(kept, process.memoryUsage().heapUsed);
    fs.writeFileSync(
      process.env.HEAP_REPORT,
      JSON.stringify({ keptBytes: kept, collected: typeof globalThis.gc === "function", code }),
    );
  });
}

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, expect, test } from "vitest";
import {
  BUILD_HEAP_MB,
  BUILDS,
  buildHeapReport,
  HOSTED_MACOS_DEFAULT_HEAP_MB,
  runBuildWithHeap,
} from "./lib/build-heap.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

/** A stand-in tool that keeps `megabytes` of heap, and lets go of it before it exits if `release`. */
function fakeTool({ megabytes, code = 0, release = false }) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "build-heap-test-"));
  roots.push(root);
  const tool = path.join(root, "tool.mjs");
  fs.writeFileSync(
    tool,
    [
      `let kept = []; for (let i = 0; i < ${megabytes}; i++) kept.push(new Array(131072).fill(i));`,
      // A major collection while all of it is kept, as a bundler's own work
      // causes, and a turn of the event loop before it goes on.
      "globalThis.gc();",
      "await new Promise((resolve) => setTimeout(resolve, 20));",
      release ? "kept = null;" : "globalThis.kept = kept;",
      `process.exitCode = ${code};`,
    ].join("\n"),
  );
  return { root, tool };
}
function run({ megabytes, limitMb, code = 0, release = false }) {
  const { root, tool } = fakeTool({ megabytes, code, release });
  const summary = path.join(root, "summary.md");
  const lines = [];
  const status = runBuildWithHeap({
    build: { title: "The fixture build", tool, arguments: [] },
    root,
    tool,
    limitMb,
    summary,
    log: (line) => lines.push(line),
  });
  return { status, lines, summary: fs.readFileSync(summary, "utf8") };
}
const needed = (summary) => Number(/needs (\d+) MB/.exec(summary)?.[1]);

test("every build runs the typecheck and the frontend build through the measurement, above the macOS default", () => {
  const { scripts } = JSON.parse(fs.readFileSync("package.json", "utf8"));
  expect(scripts.typecheck).toBe("node scripts/build-heap.mjs typecheck");
  expect(scripts["build:frontend:implementation"]).toBe("node scripts/build-heap.mjs frontend");
  for (const name of ["build:implementation", "build:linux", "build:windows"]) {
    expect(scripts[name], name).toContain("pnpm typecheck");
    expect(scripts[name], name).toContain("pnpm build:frontend");
  }
  expect(BUILDS.typecheck).toMatchObject({ tool: "node_modules/typescript/bin/tsc", arguments: ["--noEmit"] });
  expect(BUILDS.frontend).toMatchObject({ tool: "node_modules/vite/bin/vite.js", arguments: ["build"] });
  expect(BUILD_HEAP_MB).toBeGreaterThan(HOSTED_MACOS_DEFAULT_HEAP_MB);
});

test("warns past 80% of the limit, and when a build ran out of it", () => {
  expect(buildHeapReport({ title: "The typecheck", keptBytes: 2058 * 1048576, limitMb: 4096 })).toMatchObject({
    keptMb: 2058,
    warn: false,
    lines: ["The typecheck needs 2058 MB of heap: 50% of its 4096 MB limit, 100% of the hosted macOS runner's default."],
  });
  const near = buildHeapReport({ title: "The frontend build", keptBytes: 3400 * 1048576, limitMb: 4096 });
  expect(near.warn).toBe(true);
  expect(near.lines[1]).toContain("more than 80% of its limit");
  expect(buildHeapReport({ title: "The typecheck", keptBytes: null, limitMb: 4096 })).toMatchObject({
    warn: true,
    lines: ["The typecheck ran out of its 4096 MB heap. Raise BUILD_HEAP_MB in scripts/lib/build-heap.mjs."],
  });
});

test("measures the heap a tool keeps to its end, and passes its exit status on", () => {
  const roomy = run({ megabytes: 64, limitMb: 512 });
  expect(roomy.status).toBe(0);
  expect(needed(roomy.summary)).toBeGreaterThanOrEqual(64);
  expect(needed(roomy.summary)).toBeLessThan(128);
  expect(roomy.lines.some((line) => line.startsWith("::warning"))).toBe(false);
  // Close to its limit: a warning in the log and the summary.
  const close = run({ megabytes: 64, limitMb: 76 });
  expect(close.lines.some((line) => line.startsWith("::warning title=Build heap::"))).toBe(true);
  expect(close.summary).toContain("more than 80% of its limit");
  // A failing tool still fails the step.
  expect(run({ megabytes: 8, limitMb: 512, code: 2 }).status).toBe(2);
});

test("measures the heap a tool let go of before its end, as a bundler does", () => {
  const released = run({ megabytes: 64, limitMb: 512, release: true });
  expect(needed(released.summary)).toBeGreaterThanOrEqual(64);
});

test("says so when a build runs out of its heap", () => {
  const out = run({ megabytes: 256, limitMb: 64 });
  expect(out.status).not.toBe(0);
  expect(out.summary).toContain("ran out of its 64 MB heap");
});

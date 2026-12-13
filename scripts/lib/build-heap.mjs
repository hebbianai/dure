// The typecheck and the frontend build, each with its own heap limit, and how
// close they come to it (#1598). In December 2026 tsc outgrew the hosted macOS
// runner's default heap of about 2048 MB, and a release build died on it; vite
// was at about half of it, growing about 7% a week. Every build runs these
// through `pnpm typecheck` and `pnpm build:frontend`; each run measures what the
// tool needed and warns in the step summary before it nears its limit.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

export const HOSTED_MACOS_DEFAULT_HEAP_MB = 2048;
// About 1.8 times what tsc needed in December 2026 (2058 MB), within the hosted
// macOS runner's 7 GB. Vite needed about 1100 MB then.
export const BUILD_HEAP_MB = 4096;
export const WARNING_SHARE = 0.8;
// A file URL, which --import takes on every platform; a Windows path it refuses.
const PRELOAD = new URL("./heap-report-preload.mjs", import.meta.url).href;

export const BUILDS = Object.freeze({
  typecheck: { title: "The typecheck", tool: "node_modules/typescript/bin/tsc", arguments: ["--noEmit"] },
  frontend: { title: "The frontend build", tool: "node_modules/vite/bin/vite.js", arguments: ["build"] },
});

/** What the summary says about a build that kept `keptBytes` of heap, or ran out of it (null). */
export function buildHeapReport({ title, keptBytes, limitMb }) {
  if (keptBytes === null)
    return {
      warn: true,
      lines: [`${title} ran out of its ${limitMb} MB heap. Raise BUILD_HEAP_MB in scripts/lib/build-heap.mjs.`],
    };
  const keptMb = Math.round(keptBytes / 1048576);
  const share = keptMb / limitMb;
  const lines = [
    `${title} needs ${keptMb} MB of heap: ${Math.round(share * 100)}% of its ${limitMb} MB limit, ` +
      `${Math.round((keptMb / HOSTED_MACOS_DEFAULT_HEAP_MB) * 100)}% of the hosted macOS runner's default.`,
  ];
  const warn = share > WARNING_SHARE;
  if (warn)
    lines.push(
      `That is more than ${WARNING_SHARE * 100}% of its limit: raise BUILD_HEAP_MB in scripts/lib/build-heap.mjs before a release build runs out of it.`,
    );
  return { keptMb, share, warn, lines };
}

/** Runs one of BUILDS with BUILD_HEAP_MB of heap and reports what it needed. Returns its exit status. */
export function runBuildWithHeap({
  build,
  extraArguments = [],
  root = process.cwd(),
  tool = path.join(root, build.tool),
  limitMb = BUILD_HEAP_MB,
  summary = process.env.GITHUB_STEP_SUMMARY,
  log = console.log,
}) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "build-heap-"));
  const reportFile = path.join(directory, "heap.json");
  try {
    const result = spawnSync(
      process.execPath,
      [`--max-old-space-size=${limitMb}`, "--expose-gc", "--import", PRELOAD, tool, ...build.arguments, ...extraArguments],
      { cwd: root, env: { ...process.env, HEAP_REPORT: reportFile }, stdio: "inherit" },
    );
    const measured = fs.existsSync(reportFile) ? JSON.parse(fs.readFileSync(reportFile, "utf8")) : null;
    const report = buildHeapReport({
      title: build.title,
      keptBytes: measured?.collected ? measured.keptBytes : null,
      limitMb,
    });
    for (const line of report.lines) log(report.warn ? `::warning title=Build heap::${line}` : line);
    if (summary) fs.appendFileSync(summary, `### Build heap\n\n${report.lines.join("\n\n")}\n`);
    return result.status ?? 1;
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
}

import { spawn, spawnSync } from "node:child_process";
import { EventEmitter } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, expect, test } from "vitest";
import { formatDuration, labeledLine, parseLanes, runSideBySide, timingReport } from "./side-by-side.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

const script = fileURLToPath(new URL("./side-by-side.mjs", import.meta.url));
const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function scratch() {
  const root = mkdtempSync(join(tmpdir(), "dure-side-by-side-"));
  roots.push(root);
  return root;
}

/** A Node one-liner as a shell command, with its arguments quoted for sh. */
function node(source, ...args) {
  const quote = (value) => `'${String(value).replaceAll("'", "'\\''")}'`;
  return [process.execPath, "-e", source, ...args].map(quote).join(" ");
}

function collect() {
  const out = [];
  const err = [];
  return {
    out,
    err,
    options: {
      writeOut: (text) => out.push(text),
      writeErr: (text) => err.push(text),
      summaryFile: undefined,
      signals: new EventEmitter(),
    },
  };
}

test("reads named lanes and refuses anything else", () => {
  expect(parseLanes(["--lane", "One", "true", "--lane", "Two", "echo two"])).toEqual([
    { name: "One", command: "true" },
    { name: "Two", command: "echo two" },
  ]);
  for (const args of [[], ["--lane", "One"], ["One", "true"], ["--lane", " ", "true"], ["--lane", "One", ""]]) {
    expect(() => parseLanes(args), JSON.stringify(args)).toThrow("usage:");
  }
  expect(() => parseLanes(["--lane", "One", "true", "--lane", "One", "false"])).toThrow("its own name");
});

test.skipIf(process.platform === "win32")("lanes run at the same time and every line says which lane wrote it", async () => {
  const root = scratch();
  // Each lane announces itself, then waits for the other: one after the
  // other, neither could finish.
  const meet = (self, other) => node(`
const fs = require("node:fs");
const [self, other] = process.argv.slice(1);
fs.writeFileSync(self, "");
process.stdout.write("arrived\\nwaiting");
const deadline = Date.now() + 20000;
const wait = () => {
  if (fs.existsSync(other)) { process.stderr.write("met\\n"); return; }
  if (Date.now() > deadline) process.exit(9);
  setTimeout(wait, 20);
};
wait();
`, join(root, self), join(root, other));
  const { out, err, options } = collect();
  const status = await runSideBySide([
    { name: "Left", command: meet("left", "right") },
    { name: "Right side", command: meet("right", "left") },
  ], options);
  expect(status).toBe(0);
  const lines = out.join("").split("\n");
  for (const prefix of ["[Left      ] ", "[Right side] "]) {
    expect(lines).toContain(`${prefix}arrived`);
    // A last line without a newline still comes out whole.
    expect(lines).toContain(`${prefix}waiting`);
    expect(err.join("").split("\n")).toContain(`${prefix}met`);
  }
  expect(out.join("")).toMatch(/Side by side, \d+m \d\ds in all:\n {2}Left {8}\s*\d+m \d\ds\n {2}Right side\s+\d+m \d\ds\n$/);
});

test.skipIf(process.platform === "win32")("the first failure stops the other lanes, including their children", async () => {
  const root = scratch();
  const marker = join(root, "survived");
  const { out, err, options } = collect();
  const began = Date.now();
  const status = await runSideBySide([
    // Its background child would leave the marker 2 s in, unless stopped.
    { name: "Slow", command: `${node("setTimeout(() => require('node:fs').writeFileSync(process.argv[1], ''), 2000)", marker)} & wait` },
    { name: "Broken", command: node("setTimeout(() => process.exit(7), 300)") },
  ], options);
  expect(status).toBe(7);
  expect(Date.now() - began).toBeLessThan(10_000);
  expect(err.join("")).toContain("[Broken] failed with exit code 7; stopping the other lanes.");
  const report = out.join("");
  expect(report).toMatch(/Slow +\d+m \d\ds {2}stopped/);
  expect(report).toMatch(/Broken +\d+m \d\ds {2}failed with exit code 7/);
  // The stopped lane's background child was stopped with its shell.
  await new Promise((resolve) => setTimeout(resolve, Math.max(0, began + 3000 - Date.now())));
  expect(() => readFileSync(marker)).toThrow();
});

test.skipIf(process.platform === "win32")("whoever stops the caller's process group stops the lanes with it", async () => {
  const root = scratch();
  const marker = join(root, "survived");
  // The runner leads its own group here, as under an agent's command or a QA
  // runner that kills the build's group when its time is up.
  const runner = spawn(process.execPath, [
    script, "--lane", "Slow",
    `${node("setTimeout(() => require('node:fs').writeFileSync(process.argv[1], ''), 2000)", marker)} & echo started; wait`,
  ], { detached: true, env: scriptTestEnvironment(), stdio: ["ignore", "pipe", "ignore"] });
  let seen = "";
  await new Promise((resolve) => runner.stdout.on("data", (chunk) => {
    seen += chunk;
    if (seen.includes("started")) resolve();
  }));
  process.kill(-runner.pid, "SIGKILL");
  // The lane's child would leave the marker 2 s after it started.
  await new Promise((resolve) => setTimeout(resolve, 3000));
  expect(() => readFileSync(marker)).toThrow();
}, 15_000);

test.skipIf(process.platform === "win32")("a stop request ends every lane and reports a signal status", async () => {
  const { out, options } = collect();
  const running = runSideBySide([
    { name: "Waits", command: node("setTimeout(() => {}, 15000)") },
  ], options);
  await new Promise((resolve) => setTimeout(resolve, 300));
  options.signals.emit("SIGINT", "SIGINT");
  expect(await running).toBe(130);
  expect(out.join("")).toMatch(/Waits +\d+m \d\ds {2}stopped/);
});

test("a workflow command keeps the start of its line, so the CI runner still acts on it", () => {
  expect(labeledLine("[Frontend] ", "::warning title=Build heap::The typecheck needs 3500 MB")).toBe(
    "::warning title=Build heap::The typecheck needs 3500 MB\n",
  );
  expect(labeledLine("[Frontend] ", "  ::error::broken")).toBe("  ::error::broken\n");
  expect(labeledLine("[Frontend] ", "built in 11.88s :: done")).toBe("[Frontend] built in 11.88s :: done\n");
});

test("the timing report names each lane's time and state, and a summary table", () => {
  const report = timingReport([
    { name: "Hmux and the CLI", code: 0, signal: null, stopped: false, elapsed: 845_000 },
    { name: "Frontend", code: 2, signal: null, stopped: false, elapsed: 61_400 },
    { name: "SSH host programs", code: null, signal: "SIGTERM", stopped: true, elapsed: 5_000 },
  ], 846_000);
  expect(report.text).toBe([
    "Side by side, 14m 06s in all:",
    "  Hmux and the CLI   14m 05s",
    "  Frontend            1m 01s  failed with exit code 2",
    "  SSH host programs   0m 05s  stopped",
    "",
  ].join("\n"));
  expect(report.markdown).toContain("| Hmux and the CLI | 14m 05s | done |");
  expect(report.markdown).toContain("| In all | 14m 06s | |");
  expect(formatDuration(59_600)).toBe("1m 00s");
});

test.skipIf(process.platform === "win32")("the command line appends the table to the CI step summary and exits with the lane's status", () => {
  const root = scratch();
  const summary = join(root, "summary.md");
  writeFileSync(summary, "");
  const result = spawnSync(process.execPath, [script, "--lane", "Ok", "true", "--lane", "No", "exit 3"], {
    env: scriptTestEnvironment({ GITHUB_STEP_SUMMARY: summary }),
    encoding: "utf8",
  });
  expect(result.status).toBe(3);
  expect(readFileSync(summary, "utf8")).toContain("| No | ");
  const usage = spawnSync(process.execPath, [script, "--lane", "Only a name"], { encoding: "utf8" });
  expect(usage.status).toBe(2);
  expect(usage.stderr).toContain("usage:");
});

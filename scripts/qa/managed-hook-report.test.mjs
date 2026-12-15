import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const reporter = fileURLToPath(new URL("../../crates/dure-app/resources/managed-hook-report.mjs", import.meta.url));

// Runs the shared reporter in a child process so it reads malformed input from its real stdin.
test("malformed hook input never echoes its content to stderr", () => {
  // Short enough that V8's "is not valid JSON" message quotes it verbatim.
  const sentinel = "LEAK-7F3A";
  const malformed = `${sentinel} not json`;
  const script = `
    const { reportManagedHook } = await import(${JSON.stringify(reporter)});
    await reportManagedHook("/nonexistent/runtime", () => null, "Fixture");
  `;
  const result = spawnSync(process.execPath, ["--input-type=module", "-e", script],
    { input: malformed, encoding: "utf8" });
  assert.equal(result.status, 0);
  assert.equal(result.stdout, "{}");
  assert.doesNotMatch(result.stderr, new RegExp(sentinel));
  assert.match(result.stderr, /Dure Fixture lifecycle: hook input is not JSON \(SyntaxError\)/);
});

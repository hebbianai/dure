import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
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

// A runtime whose reply is not JSON must be reported as a lifecycle failure, not as bad hook input.
test("malformed runtime reply is reported as a lifecycle failure without echoing the reply", () => {
  const sentinel = "REPLY-LEAK-9C1D";
  const dir = mkdtempSync(join(tmpdir(), "managed-hook-report-"));
  try {
    const runtime = join(dir, "runtime");
    // Drains the framed request, then answers with four header bytes followed by a non-JSON body.
    writeFileSync(runtime, `#!/bin/sh\ncat >/dev/null\nprintf 'XXXX${sentinel} not json'\n`);
    chmodSync(runtime, 0o755);
    const script = `
      const { reportManagedHook } = await import(${JSON.stringify(reporter)});
      await reportManagedHook(${JSON.stringify(runtime)}, () => ({ state: "report" }), "Fixture");
    `;
    const result = spawnSync(process.execPath, ["--input-type=module", "-e", script],
      { input: "{}", encoding: "utf8" });
    assert.equal(result.status, 0);
    assert.equal(result.stdout, "{}");
    assert.doesNotMatch(result.stderr, new RegExp(sentinel));
    assert.doesNotMatch(result.stderr, /hook input is not JSON/);
    assert.match(result.stderr, /Dure Fixture lifecycle: lifecycle report failed \(SyntaxError\)/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a provider's documented code names the account's limit, and a failed sign-in nothing, and any other failure a provider error", async () => {
  const { httpStatusReason, stopFailureReason } = await import(reporter);
  // StopFailure `error`, as Claude Code documents it and OpenClaude and Qwen Code keep it.
  for (const [error, reason] of [
    ["rate_limit", "rate_limit"], ["billing_error", "usage_limit"], ["authentication_failed", undefined],
    ["server_error", "provider_error"], ["invalid_request", "provider_error"], ["loop_detected", "provider_error"],
    ["unknown", "provider_error"], [undefined, "provider_error"],
  ]) assert.equal(stopFailureReason(error), reason, String(error));
  // The same statuses as `AgentTurnFailureReasonV1::from_http_status`.
  for (const [status, reason] of [
    [402, "usage_limit"], [429, "rate_limit"], [401, undefined], [403, "provider_error"],
    [500, "provider_error"], ["429", "provider_error"], [undefined, "provider_error"],
  ]) assert.equal(httpStatusReason(status), reason, String(status));
});

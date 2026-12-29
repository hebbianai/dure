import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { managedFence } from "../../crates/dure-app/resources/managed-hook-report.mjs";
import {
  applyOpenCodeEvent, claimOpenCodeReporter, createOpenCodeActivity, nextOpenCodeReport,
} from "../../crates/dure-app/resources/managed-opencode-state.mjs";

const environment = Object.fromEntries(["WORKSPACE_ID", "SESSION_ID", "RUNNER_PRINCIPAL", "RUNNER_INSTANCE",
  "CHANNEL_EPOCH", "HOST_INSTANCE_ID", "TERMINAL_EPOCH"].map((key) => [`HMUX_${key}`, `fixture-${key}`]));
const fence = managedFence(environment);
const root = "ses_root";
const child = "ses_child";

function reporter() {
  const state = createOpenCodeActivity();
  nextOpenCodeReport(state, fence, false, "request-start");
  return (type, properties = {}) => {
    const completed = applyOpenCodeEvent(state, { type, properties });
    return nextOpenCodeReport(state, fence, completed, "request-event")?.report;
  };
}

function activity() {
  const send = reporter();
  return (type, properties) => {
    const report = send(type, properties);
    return report && [report.activity, report.attention, report.turn_completed];
  };
}
const status = (type, sessionID = root) => ["session.status", { sessionID, status: { type } }];
const created = (id, parentID) => ["session.created", { sessionID: id, info: { id, parentID } }];

test("a turn moves through working, approval, input and a completed idle", () => {
  const send = activity();
  assert.deepEqual(send(...status("busy")), ["working", "none", false]);
  assert.equal(send(...status("busy")), undefined, "a repeated status is not a new fact");
  assert.equal(send(...status("retry")), undefined, "a retry is still the same turn");
  assert.deepEqual(send("permission.asked", { id: "per_1", sessionID: root }), ["waiting", "approval_required", false]);
  assert.deepEqual(send("permission.replied", { requestID: "per_1", reply: "once", sessionID: root }), ["working", "none", false],
    "an answered prompt stops asking for attention at once");
  assert.deepEqual(send("question.asked", { id: "que_1", sessionID: root }), ["waiting", "input_required", false]);
  assert.deepEqual(send("question.rejected", { requestID: "que_1", sessionID: root }), ["working", "none", false]);
  assert.deepEqual(send("question.asked", { id: "que_2", sessionID: root }), ["waiting", "input_required", false]);
  assert.deepEqual(send("question.replied", { requestID: "que_2", sessionID: root }), ["working", "none", false]);
  assert.deepEqual(send(...status("idle")), ["waiting", "none", true]);
  assert.equal(send(...status("idle")), undefined, "OpenCode repeats idle; one turn completes once");
});

test("an approval outranks a question and both must be answered", () => {
  const send = activity();
  send(...status("busy"));
  assert.deepEqual(send("question.asked", { id: "que_1", sessionID: root }), ["waiting", "input_required", false]);
  assert.deepEqual(send("permission.asked", { id: "per_1", sessionID: root }), ["waiting", "approval_required", false]);
  assert.deepEqual(send("permission.replied", { requestID: "per_1" }), ["waiting", "input_required", false]);
  assert.deepEqual(send("question.replied", { requestID: "que_1" }), ["working", "none", false]);
});

test("an interrupted turn goes idle without completing, a failed one asks for attention", () => {
  const send = activity();
  send(...status("busy"));
  assert.equal(send("session.error", { sessionID: root, error: { name: "MessageAbortedError" } }), undefined);
  assert.deepEqual(send(...status("idle")), ["waiting", "none", false]);
  assert.equal(send(...status("idle")), undefined);
  assert.deepEqual(send(...status("busy")), ["working", "none", false]);
  assert.deepEqual(send("session.error", { sessionID: root, error: { name: "APIError" } }), ["waiting", "error", false]);
  assert.equal(send(...status("idle")), undefined, "the failure is still what the person needs to see");
  assert.deepEqual(send(...status("busy")), ["working", "none", false], "the next turn clears it");
  assert.deepEqual(send(...status("idle")), ["waiting", "none", true], "a clean turn after a failure completes");
  assert.equal(send("session.error", { sessionID: root, error: { name: "APIError" } }), undefined,
    "an error outside a running turn is not this agent's state");
});

// A provider's out-of-credits (402) or rate-limit (429) refusal is an APIError
// with that status, and the Host
// keeps it as the turn's limit, so a move to another account goes at once
// (#3246). Any other error is a provider error.
test("a turn a provider refused at the account's limit names the limit", () => {
  const state = createOpenCodeActivity();
  const send = (type, properties = {}) => {
    const completed = applyOpenCodeEvent(state, { type, properties });
    return nextOpenCodeReport(state, fence, completed, "request-event")?.report;
  };
  const apiError = (statusCode) => ({ name: "APIError", data: { message: "m", statusCode, isRetryable: false } });
  for (const [error, turnFailure] of [
    [apiError(402), "usage_limit"], [apiError(429), "rate_limit"], [apiError(500), "provider_error"],
    [apiError(403), "provider_error"], [apiError(401), undefined],
    [{ name: "ProviderAuthError", data: { providerID: "fixture", message: "m" } }, undefined],
    [{ name: "UnknownError", data: { message: "m" } }, "provider_error"],
  ]) {
    send(...status("busy"));
    const failed = send("session.error", { sessionID: root, error });
    assert.equal(failed.activity, "waiting", error.name);
    assert.equal(failed.attention, "error", error.name);
    assert.equal(failed.turn_completed, false, error.name);
    assert.equal(failed.turn_failure, turnFailure, `${error.name} ${error.data.statusCode}`);
    assert.equal(send(...status("idle")), undefined, "the failure stays what the person sees");
    const next = send(...status("busy"));
    assert.equal(next.attention, "none", "the next turn clears it");
    assert.equal(next.turn_failure, undefined);
    send(...status("idle"));
  }
  // A second error in the same turn says its own reason, so the Host doesn't
  // keep the first one's limit.
  send(...status("busy"));
  assert.equal(send("session.error", { sessionID: root, error: apiError(429) }).turn_failure, "rate_limit");
  assert.equal(send("session.error", { sessionID: root, error: apiError(500) }).turn_failure, "provider_error");
  assert.equal(send("session.error", { sessionID: root, error: apiError(500) }), undefined, "the same failure again");
});

// Reduced session.status and session.error events from Linux PTYs. Both
// programs sent session.error with isRetryable still true after five retries.
const { retries, quota, billing, rate, unauthorized, freeTier, routerLimit } = JSON.parse(
  fs.readFileSync(new URL("./fixtures/opencode-limit-events.json", import.meta.url), "utf8"),
);
for (const [program, retry] of Object.entries(retries)) {
  test(`${program} reports a terminal quota once and clears it on the next turn`, () => {
    const send = reporter();
    const apiError = (statusCode, responseBody) => ({ name: "APIError", data: { statusCode, responseBody } });
    for (const [error, reason] of [
      [quota, "usage_limit"], [rate, "rate_limit"], [unauthorized, undefined],
      [apiError(429, '{"error":{"message":"insufficient_quota"}}'), "rate_limit"],
      [apiError(429, "billing_error"), "rate_limit"], [apiError(429, "null"), "rate_limit"],
      [apiError(401, quota.data.responseBody), undefined], [apiError(500, billing.data.responseBody), "provider_error"],
      [billing, "usage_limit"],
    ]) {
      const working = send(...status("busy"));
      assert.equal(working.activity, "working");
      assert.equal(working.turn_failure, undefined);
      const failed = send("session.error", { sessionID: root, error });
      assert.equal(failed.attention, "error");
      assert.equal(failed.turn_failure, reason);
      assert.equal(send(...status("idle")), undefined);
      assert.equal(send("message.updated", { info: { sessionID: root, error } }), undefined);
      assert.equal(send(...status("idle")), undefined);
    }

    const working = send(...status("busy"));
    assert.equal(working.turn_failure, undefined);
    assert.equal(send("session.status", { sessionID: root, status: retry }), undefined);
    assert.equal(send(...status("busy")), undefined);
    const text = quota.data.message;
    for (const part of [{ type: "text", text }, { type: "tool", state: { status: "completed", output: text } }]) {
      assert.equal(send("message.part.updated", { part: { sessionID: root, ...part } }), undefined);
    }
    const success = send(...status("idle"));
    assert.equal(success.turn_completed, true);
    assert.equal(success.turn_failure, undefined);
  });
}

test("OpenCode reports a free tier limit only when the retries have ended", () => {
  const send = reporter();
  send(...status("busy"));
  assert.equal(send("session.status", { sessionID: root, status: freeTier.retry }), undefined);
  assert.equal(send(...status("busy")), undefined);
  const failed = send("session.error", { sessionID: root, error: freeTier.error });
  assert.equal(failed.turn_failure, "usage_limit");
  assert.equal(send(...status("idle")), undefined);
});

// The class names in OpenCode 1.19.6's own server and in Codex's client; only
// the free one was recorded.
test("each class that says a plan or credit is used up counts alone, a passing one doesn't", () => {
  const send = reporter();
  const reasonOf = (error) => {
    send(...status("busy"));
    const data = { statusCode: 429, responseBody: JSON.stringify({ error }) };
    return send("session.error", { sessionID: root, error: { name: "APIError", data } }).turn_failure;
  };
  for (const type of ["insufficient_quota", "usage_limit_reached", "billing_error",
    "FreeUsageLimitError", "GoUsageLimitError", "BlackUsageLimitError"]) {
    assert.equal(reasonOf({ type }), "usage_limit", type);
  }
  assert.equal(reasonOf({ code: "insufficient_quota" }), "usage_limit");
  assert.equal(reasonOf({ type: "RateLimitError" }), "rate_limit");
});

// Kilo's custom router also uses quota_exceeded for an ordinary HTTP 429.
test("a Kilo router refusal without a plan or credit class stays a rate limit", () => {
  const send = reporter();
  send(...status("busy"));
  assert.equal(send("session.error", { sessionID: root, error: routerLimit }).turn_failure, "rate_limit");
});

test("subagents run inside their parent's turn but their prompts still count", () => {
  const send = activity();
  assert.equal(send(...created(root)), undefined);
  assert.deepEqual(send(...status("busy")), ["working", "none", false]);
  assert.equal(send(...created(child, root)), undefined);
  assert.equal(send(...status("busy", child)), undefined);
  assert.deepEqual(send("permission.asked", { id: "per_1", sessionID: child }), ["waiting", "approval_required", false],
    "a subagent's prompt still waits for the person");
  assert.deepEqual(send("permission.replied", { requestID: "per_1" }), ["working", "none", false]);
  assert.equal(send("session.error", { sessionID: child, error: { name: "APIError" } }), undefined);
  assert.equal(send(...status("idle", child)), undefined, "a subagent's idle does not end the turn");
  assert.deepEqual(send(...status("idle")), ["waiting", "none", true]);
  assert.equal(send(...status("busy", child)), undefined, "a subagent after the turn cannot look busy");
});

test("two open conversations complete only when the last one is idle", () => {
  const send = activity();
  send(...status("busy", "ses_a"));
  assert.equal(send(...status("busy", "ses_b")), undefined);
  assert.equal(send(...status("idle", "ses_a")), undefined);
  assert.deepEqual(send(...status("idle", "ses_b")), ["waiting", "none", true]);
});

test("deleting a conversation drops its turn and its prompts", () => {
  const send = activity();
  send(...status("busy"));
  send("permission.asked", { id: "per_1", sessionID: root });
  assert.deepEqual(send("session.deleted", { info: { id: root } }), ["waiting", "none", false]);
});

test("only the first OpenCode in a terminal reports for it", () => {
  const launched = {};
  assert.equal(claimOpenCodeReporter(launched, 41), true);
  assert.equal(launched.DURE_OPENCODE_REPORTER_PID, "41");
  assert.equal(claimOpenCodeReporter(launched, 41), true, "a reload in the same process keeps reporting");
  assert.equal(claimOpenCodeReporter({ ...launched }, 77), false, "an OpenCode started by a tool stays quiet");
});

function publishPlugin(t) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "dure-opencode-plugin-"));
  t.after(() => fs.rmSync(directory, { recursive: true }));
  const resources = fileURLToPath(new URL("../../crates/dure-app/resources/", import.meta.url));
  const reports = path.join(directory, "reports.jsonl");
  const fake = path.join(directory, "fake-runtime.cjs");
  fs.writeFileSync(fake, `const fs = require("node:fs");
const input = fs.readFileSync(0);
fs.appendFileSync(${JSON.stringify(reports)}, input.subarray(4).toString() + "\\n");
const body = Buffer.from(JSON.stringify({ state: "completed" }));
const frame = Buffer.alloc(4 + body.length);
frame.writeUInt32BE(body.length); body.copy(frame, 4);
process.stdout.write(frame);
`);
  const runtime = path.join(directory, "fake-runtime");
  fs.writeFileSync(runtime, `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} ${JSON.stringify(fake)}\n`, { mode: 0o700 });
  fs.writeFileSync(path.join(directory, "managed-opencode-plugin.mjs"),
    fs.readFileSync(path.join(resources, "managed-opencode-plugin.mjs"), "utf8")
      .replace('"__DURE_HMUX_RUNTIME_EXECUTABLE__"', JSON.stringify(runtime)));
  for (const file of ["managed-opencode-state.mjs", "managed-hook-report.mjs"]) {
    fs.copyFileSync(path.join(resources, file), path.join(directory, file));
  }
  const read = () => fs.existsSync(reports)
    ? fs.readFileSync(reports, "utf8").trim().split("\n").filter(Boolean).map(JSON.parse) : [];
  return { url: pathToFileURL(path.join(directory, "managed-opencode-plugin.mjs")).href, read };
}

async function eventually(check) {
  const deadline = Date.now() + 15_000;
  for (;;) {
    try { return check(); } catch (error) {
      if (Date.now() > deadline) throw error;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
  }
}

test("the published plugin exports one plugin and delivers reports in event order", async (t) => {
  const published = publishPlugin(t);
  const saved = { ...process.env };
  t.after(() => { for (const key of Object.keys(process.env)) delete process.env[key]; Object.assign(process.env, saved); });
  // The suite may itself run inside a Dure terminal.
  for (const key of ["DURE_OPENCODE_REPORTER_PID", ...Object.keys(environment)]) delete process.env[key];
  const module = await import(published.url);
  assert.deepEqual(Object.keys(module), ["DureOpenCodeActivity"], "OpenCode calls every export as a plugin");

  assert.deepEqual(await module.DureOpenCodeActivity({}), {}, "without a Host fence nothing is installed");
  assert.equal(process.env.DURE_OPENCODE_REPORTER_PID, undefined);

  Object.assign(process.env, environment);
  const hooks = await module.DureOpenCodeActivity({});
  await eventually(() => assert.equal(published.read().length, 1));
  await hooks.event({ event: { type: "session.status", properties: { sessionID: root, status: { type: "busy" } } } });
  await hooks.event({ event: { type: "permission.asked", properties: { id: "per_1", sessionID: root } } });
  await hooks.event({ event: { type: "permission.replied", properties: { requestID: "per_1" } } });
  await hooks.event({ event: { type: "session.status", properties: { sessionID: root, status: { type: "idle" } } } });
  await eventually(() => assert.equal(published.read().length, 5));

  const reports = published.read();
  assert.deepEqual(reports.map(({ report }) => [report.activity, report.attention, report.turn_completed]), [
    ["waiting", "none", false],
    ["working", "none", false],
    ["waiting", "approval_required", false],
    ["working", "none", false],
    ["waiting", "none", true],
  ]);
  assert.deepEqual(reports[0].expectedFence, fence);
  assert.equal(reports[1].report.working_ttl_ms, "86400000");
  assert.equal(new Set(reports.map(({ report }) => report.request_id)).size, 5);

  const reloaded = await module.DureOpenCodeActivity({});
  await reloaded.event({ event: { type: "session.status", properties: { sessionID: root, status: { type: "idle" } } } });
  await new Promise((resolve) => setTimeout(resolve, 100));
  assert.equal(published.read().length, 5, "a reload neither resets the Host nor repeats a completion");

  process.env.DURE_OPENCODE_REPORTER_PID = "1";
  assert.deepEqual(await module.DureOpenCodeActivity({}), {}, "a nested OpenCode installs nothing");
});

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { prepareQwenExtension } from "../../crates/dure-app/resources/managed-qwen-extension.mjs";
import { normalizeQwenReport } from "../../crates/dure-app/resources/managed-qwen-hook.mjs";

const fence = Object.fromEntries(["WORKSPACE_ID", "SESSION_ID", "RUNNER_PRINCIPAL", "RUNNER_INSTANCE",
  "CHANNEL_EPOCH", "HOST_INSTANCE_ID", "TERMINAL_EPOCH"].map((key) => [`HMUX_${key}`, `fixture-${key}`]));
const event = (name, fields = {}) => ({ session_id: "905bbb07-fb59-4cde-b9ae-ed4af5368299",
  transcript_path: "/fixture/conversation.jsonl", timestamp: "2026-09-17T10:00:00.000Z",
  hook_event_name: name, prompt_id: "prompt-1", ...fields });

test("Qwen extension preserves the selected profile and stays inert outside managed launches", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-qwen-hooks-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  const profile = path.join(root, "profile");
  fs.mkdirSync(profile, { mode: 0o700 });
  const originals = {
    "settings.json": '// user hooks\n{"hooks":{"Stop":[]}}',
    "projects/history.jsonl": '{"sessionId":"untouched"}',
    "extensions/extension-enablement.json": '{"dure-lifecycle-v1":{"overrides":["!*"]}}',
  };
  for (const [relative, text] of Object.entries(originals)) {
    const file = path.join(profile, relative);
    fs.mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
    fs.writeFileSync(file, text);
  }
  const environment = { HOME: "/untouched", QWEN_HOME: profile };
  const first = prepareQwenExtension(root, environment);
  const second = path.join(root, "second"); fs.mkdirSync(second, { mode: 0o700 });
  const next = prepareQwenExtension(second, environment);
  assert.notEqual(first, next);
  for (const [relative, text] of Object.entries(originals)) {
    assert.equal(fs.readFileSync(path.join(profile, relative), "utf8"), text);
  }
  const hooksFile = path.join(profile, "extensions/dure-lifecycle-v1/hooks/hooks.json");
  const command = JSON.parse(fs.readFileSync(hooksFile)).hooks.Stop[0].hooks[0].command;
  assert.equal(execFileSync("/bin/sh", ["-c", command], { env: {}, encoding: "utf8" }), "{}");
  for (const reporter of [first, next]) {
    fs.writeFileSync(reporter, "process.stdout.write(JSON.stringify({reporter: process.argv[1]}));");
    assert.equal(JSON.parse(execFileSync("/bin/sh", ["-c", command], {
      env: { PATH: process.env.PATH, DURE_QWEN_HOOK_PATH: reporter }, encoding: "utf8",
    })).reporter, reporter);
  }
  fs.writeFileSync(hooksFile, "user modified");
  assert.throws(() => prepareQwenExtension(root, environment), /refusing to overwrite/u);
  assert.equal(fs.readFileSync(hooksFile, "utf8"), "user modified");
});

test("provider events distinguish work, permission, tool errors and turn completion", () => {
  for (const name of ["UserPromptSubmit", "PreToolUse", "PostToolUse", "PostToolUseFailure"]) {
    const { report } = normalizeQwenReport(event(name), fence);
    assert.equal(report.activity, "working");
    assert.equal(report.attention, "none");
    assert.equal(report.turn_completed, false);
  }
  assert.equal(normalizeQwenReport(event("Notification", { notification_type: "permission_prompt" }), fence).report.attention, "approval_required");
  for (const name of ["PermissionDenied", "SessionStart", "SessionEnd"]) {
    const { report } = normalizeQwenReport(event(name), fence);
    assert.equal(report.activity, "waiting");
    assert.equal(report.attention, "none");
    assert.equal(report.turn_completed, false);
    assert.equal(report.turn_failure, undefined);
    assert.equal(report.conversation_identity.provider_id, "qwen-code");
  }
  // Qwen's StopFailure ends a turn an API error or its loop detection
  // stopped. One that names the account's limit ends it as that limit, so a
  // move to another account goes at once (#3246). A failed sign-in names
  // nothing, and any other is a provider error, which replaces an earlier
  // limit at the Host.
  for (const [error, turnFailure] of [
    ["rate_limit", "rate_limit"], ["billing_error", "usage_limit"], ["server_error", "provider_error"],
    ["loop_detected", "provider_error"], ["authentication_failed", undefined], [undefined, "provider_error"],
  ]) {
    const { report } = normalizeQwenReport(event("StopFailure", { error }), fence);
    assert.equal(report.activity, "waiting", error);
    assert.equal(report.attention, "error", error);
    assert.equal(report.turn_completed, false, error);
    assert.equal(report.turn_failure, turnFailure, error);
  }
  const first = normalizeQwenReport(event("Stop", { last_assistant_message: "Done" }), fence).report;
  const replay = normalizeQwenReport(event("Stop", { last_assistant_message: "Done", timestamp: "2026-09-17T10:00:01Z" }), fence).report;
  const next = normalizeQwenReport(event("Stop", { last_assistant_message: "Done", prompt_id: "prompt-2" }), fence).report;
  assert.equal(first.turn_completed, true);
  assert.equal(first.turn_completion_id, replay.turn_completion_id);
  assert.notEqual(first.turn_completion_id, next.turn_completion_id);
  assert.equal(normalizeQwenReport(event("Stop", { last_assistant_message: "Done", prompt_id: undefined }), fence).report.turn_completed, false);
});

test("subagent, unknown and unfenced events cannot report main activity", () => {
  for (const fields of [{ agent_id: "child" }, { session_id: "" }, { timestamp: "bad" }, { transcript_path: "relative" }]) {
    assert.equal(normalizeQwenReport(event("UserPromptSubmit", fields), fence), undefined);
  }
  assert.equal(normalizeQwenReport(event("MessageDisplay"), fence), undefined);
  for (const key of Object.keys(fence)) {
    const incomplete = { ...fence }; delete incomplete[key];
    assert.equal(normalizeQwenReport(event("UserPromptSubmit"), incomplete), undefined);
  }
});

function restartFixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-qwen-restart-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  const env = { ...fence, QWEN_HOME: root, DURE_QWEN_HOOK_PATH: prepareQwenExtension(root, { QWEN_HOME: root }) };
  const first = event("SessionStart", { source: "startup" });
  const end = event("SessionEnd", { reason: "prompt_input_exit", timestamp: "2026-09-17T10:00:01Z" });
  const next = event("SessionStart", { source: "startup", session_id: "4e0b5939-4b96-4b13-9d3b-35e2a2bf8cae",
    timestamp: "2026-09-17T10:00:02Z" });
  // Exercise the installed command and independent hook processes, as
  // they run on either side of a backend restart.
  const resources = new URL("../../crates/dure-app/resources/", import.meta.url);
  const runtime = path.join(root, "runtime");
  const receipt = path.join(root, "request");
  fs.writeFileSync(runtime, [
    "#!/usr/bin/env node",
    "const fs = require('node:fs');",
    "fs.writeFileSync(process.env.RECEIPT, fs.readFileSync(0).subarray(4));",
    "if (process.env.NOTE) fs.writeFileSync(process.env.NOTE, process.env.NOTED);",
    "if (process.env.RESULT === 'timeout') setTimeout(() => {}, 10000);",
    "else process.stdout.write('XXXX' + JSON.stringify({ state: process.env.RESULT || 'completed' }));",
  ].join("\n"), { mode: 0o700 });
  fs.copyFileSync(new URL("managed-hook-report.mjs", resources), path.join(root, "managed-hook-report.mjs"));
  fs.writeFileSync(env.DURE_QWEN_HOOK_PATH, fs.readFileSync(new URL("managed-qwen-hook.mjs", resources), "utf8")
    .replace('"__DURE_HMUX_RUNTIME_EXECUTABLE__"', JSON.stringify(runtime)));
  const { hooks } = JSON.parse(fs.readFileSync(path.join(root, "extensions/dure-lifecycle-v1/hooks/hooks.json")));
  const sessions = path.join(root, "sessions");
  fs.mkdirSync(sessions);
  const register = (sessionId, kind = "tui") => fs.writeFileSync(path.join(sessions, process.pid + ".json"),
    JSON.stringify({ schemaVersion: 1, pid: process.pid, sessionId, kind }));
  const report = (input, environment = env) => {
    fs.rmSync(receipt, { force: true });
    assert.equal(execFileSync("/bin/sh", ["-c", hooks[input.hook_event_name][0].hooks[0].command], {
      env: { ...environment, PATH: process.env.PATH, RECEIPT: receipt },
      input: JSON.stringify(input), encoding: "utf8", stdio: ["pipe", "pipe", "pipe"],
    }), "{}");
    return fs.existsSync(receipt) ? JSON.parse(fs.readFileSync(receipt)) : undefined;
  };
  return { env, first, end, next, register, report };
}

test("only a registered Qwen editor restarting after its own clean end announces a move", (t) => {
  const { env, first, end, next, register, report } = restartFixture(t);
  register(first.session_id);
  assert.equal(report(first).announcedByProcess, undefined);
  register(next.session_id);
  assert.equal(report(next).announcedByProcess, undefined, "no SessionEnd");
  register(first.session_id);
  assert.equal(report({ ...end, reason: "other" }).announcedByProcess, undefined);
  register(next.session_id);
  assert.equal(report(next).announcedByProcess, undefined, "unrelated shutdown");
  register(first.session_id);
  assert.equal(report(end, { ...env, RESULT: "refused" }).announcedByProcess, undefined);
  register(next.session_id);
  assert.equal(report(next).announcedByProcess, undefined, "a refused end cannot authorize a restart");
  register(first.session_id);
  assert.equal(report(end).announcedByProcess, undefined);
  register(next.session_id);
  assert.equal(report(next, { ...env, QWEN_CODE: "1" }), undefined, "a nested Qwen inherits the shell tool marker");
  register(next.session_id, "headless");
  assert.equal(report(next), undefined);
  register(next.session_id);
  assert.equal(report(next, { ...env, HMUX_TERMINAL_EPOCH: "other" }).announcedByProcess, undefined);
  assert.equal(report({ ...next, source: "resume" }).announcedByProcess, undefined);
  assert.equal(report({ ...next, timestamp: first.timestamp }).announcedByProcess, undefined);
  assert.equal(report(next, { ...env, RESULT: "refused" }).announcedByProcess, process.pid);
  const moved = report(next);
  assert.equal(moved.announcedByProcess, process.pid);
  assert.equal(moved.report.conversation_identity.conversation_id, next.session_id);
  assert.equal(moved.report.conversation_identity.previous_conversation_id, undefined, "only the broker supplies a predecessor");
  assert.equal(report(next).announcedByProcess, undefined, "an accepted start consumes the end");
  assert.equal(report(first), undefined, "the old editor has lost its registration");
  assert.equal(report(end), undefined);
  const work = report({ ...next, hook_event_name: "UserPromptSubmit" });
  assert.equal(work.announcedByProcess, undefined);
  assert.equal(work.report.working_ttl_ms, "86400000");
});

function failedStartup(t, result = "refused") {
  const fixture = restartFixture(t);
  const { env, first, end, next, register, report } = fixture;
  register(first.session_id);
  report(first);
  report(end);
  register(next.session_id);
  assert.equal(report(next, { ...env, RESULT: result }).announcedByProcess, process.pid);
  const work = event("UserPromptSubmit", { session_id: next.session_id, timestamp: "2026-09-17T10:00:03Z" });
  return { ...fixture, work };
}

test("after a refused startup the next accepted Qwen report carries the restart", (t) => {
  const { env, first, end, next, register, report, work } = failedStartup(t);
  assert.equal(report(work, { ...env, QWEN_CODE: "1" }), undefined);
  assert.equal(report(work, { ...env, HMUX_TERMINAL_EPOCH: "other" }).announcedByProcess, undefined);
  assert.equal(report({ ...work, timestamp: end.timestamp }).announcedByProcess, undefined);
  assert.equal(report({ ...work, session_id: first.session_id }), undefined);
  register(next.session_id, "headless");
  assert.equal(report(work), undefined);
  register(next.session_id);
  const moved = report(work);
  assert.equal(moved.announcedByProcess, process.pid);
  assert.equal(moved.report.activity, "working");
  assert.equal(moved.report.conversation_identity.conversation_id, next.session_id);
  assert.equal(report({ ...work, hook_event_name: "PreToolUse" }).announcedByProcess, undefined);
});

test("a Qwen completion can carry the restart after a timeout and a refused prompt", (t) => {
  const { env, next, report, work } = failedStartup(t, "timeout");
  assert.equal(report(work, { ...env, RESULT: "refused" }).announcedByProcess, process.pid);
  const stop = event("Stop", { session_id: next.session_id, timestamp: "2026-09-17T10:00:04Z",
    last_assistant_message: "Done" });
  const moved = report(stop);
  assert.equal(moved.announcedByProcess, process.pid);
  assert.equal(moved.report.turn_completed, true);
  assert.equal(report(stop).announcedByProcess, undefined);
});

test("an accepted Qwen end can finish one restart and authorize the next", (t) => {
  const { end, next, register, report } = failedStartup(t);
  const ended = report({ ...end, session_id: next.session_id, timestamp: "2026-09-17T10:00:03Z" });
  assert.equal(ended.announcedByProcess, process.pid);
  const third = { ...next, session_id: "dcbed437-6481-43ec-9c83-b3a10debd0ae", timestamp: "2026-09-17T10:00:04Z" };
  register(third.session_id);
  assert.equal(report(third).announcedByProcess, process.pid);
});

test("an end whose answer is late still lets the restarted Qwen announce itself", (t) => {
  const { env, first, end, next, register, report } = restartFixture(t);
  register(first.session_id);
  report(first);
  report(end, { ...env, RESULT: "timeout" });
  register(next.session_id);
  assert.equal(report(next).announcedByProcess, process.pid);
});

test("a report that ends after its session's own end leaves that end for the next restart", (t) => {
  const { env, next, register, report, work } = failedStartup(t);
  const file = env.DURE_QWEN_HOOK_PATH;
  const note = path.join(path.dirname(file), fs.readdirSync(path.dirname(file)).find((name) => name.endsWith(".ended")));
  // The runtime answers the prompt's report only once the end was noted.
  const at = Date.parse("2026-09-17T10:00:04Z");
  assert.equal(report(work, { ...env, NOTE: note, NOTED: JSON.stringify({ id: next.session_id, at }) })
    .announcedByProcess, process.pid);
  assert.equal(JSON.parse(fs.readFileSync(note)).id, next.session_id);
  const third = { ...next, session_id: "dcbed437-6481-43ec-9c83-b3a10debd0ae", timestamp: "2026-09-17T10:00:05Z" };
  register(third.session_id);
  assert.equal(report(third).announcedByProcess, process.pid);
});

test("a launch cleans up only stale Qwen ends in its own private hook directory", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-qwen-expired-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  const stale = path.join(root, "managed-qwen-hook.mjs." + "a".repeat(64) + ".ended");
  const recent = path.join(root, "managed-qwen-hook.mjs." + "b".repeat(64) + ".ended");
  const other = path.join(root, "something.ended");
  for (const file of [stale, recent, other]) fs.writeFileSync(file, "{}", { mode: 0o600 });
  for (const file of [stale, other]) fs.utimesSync(file, 1, 1);
  prepareQwenExtension(root, { QWEN_HOME: root });
  assert(!fs.existsSync(stale));
  assert(fs.existsSync(recent));
  assert(fs.existsSync(other));
});

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { prepareAntigravityPlugin } from "../../crates/dure-app/resources/managed-antigravity-plugin.mjs";
import { normalizeAntigravityReport } from "../../crates/dure-app/resources/managed-antigravity-hook.mjs";

const fence = Object.fromEntries(["WORKSPACE_ID", "SESSION_ID", "RUNNER_PRINCIPAL", "RUNNER_INSTANCE",
  "CHANNEL_EPOCH", "HOST_INSTANCE_ID", "TERMINAL_EPOCH"].map((key) => [`HMUX_${key}`, `fixture-${key}`]));
const conversationId = "549a466f-1b1a-4923-93fb-2d0ab52d9a51";
// The fields agy (1.5.30) gives every hook event, then the event's own.
const event = (hookEventName, fields = {}) => ({ conversationId, rootConversationId: conversationId,
  workspacePaths: ["/fixture/project"], cwd: "/fixture/project", modelName: "gemini-4-neon",
  transcriptPath: `/fixture/brain/${conversationId}/.system_generated/logs/transcript.jsonl`,
  lastUserInput: "fixture prompt", hookEventName, ...fields });

test("the plugin agy loads stays inert outside a launch Dure made and is never silently replaced", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-agy-hooks-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  const home = path.join(root, "home");
  const settings = path.join(home, ".gemini/antigravity-cli/settings.json");
  fs.mkdirSync(path.dirname(settings), { recursive: true, mode: 0o700 });
  fs.writeFileSync(settings, '{"trustedWorkspaces":["/fixture"]}');
  const control = path.join(root, "control");
  fs.mkdirSync(control, { mode: 0o700 });
  const second = path.join(root, "second");
  fs.mkdirSync(second, { mode: 0o700 });
  const first = prepareAntigravityPlugin(control, { HOME: home });
  const next = prepareAntigravityPlugin(second, { HOME: home });
  assert.notEqual(first, next);
  assert.equal(fs.readFileSync(settings, "utf8"), '{"trustedWorkspaces":["/fixture"]}');
  const plugin = path.join(home, ".gemini/config/plugins/dure-lifecycle-v1");
  assert.deepEqual(fs.readdirSync(plugin).sort(), ["hooks.json", "plugin.json"]);
  assert.equal(JSON.parse(fs.readFileSync(path.join(plugin, "plugin.json"))).name, "dure-lifecycle-v1");
  const group = JSON.parse(fs.readFileSync(path.join(plugin, "hooks.json")))["dure-lifecycle"];
  assert.equal(group.enabled, true);
  assert.deepEqual(Object.keys(group).sort(), ["PostToolUse", "PreInvocation", "Stop", "enabled"]);
  const { command } = group.Stop[0];
  assert.equal(group.PostToolUse[0].hooks[0].command, command);
  assert.equal(execFileSync("/bin/sh", ["-c", command], { env: {}, encoding: "utf8" }), "{}");
  for (const reporter of [first, next]) {
    fs.writeFileSync(reporter, "process.stdout.write(JSON.stringify({reporter: process.argv[1]}));");
    assert.equal(JSON.parse(execFileSync("/bin/sh", ["-c", command], {
      env: { PATH: process.env.PATH, DURE_ANTIGRAVITY_HOOK_PATH: reporter }, encoding: "utf8", cwd: plugin,
    })).reporter, reporter);
  }
  fs.mkdirSync(path.join(plugin, "extra"), { mode: 0o700 });
  assert.throws(() => prepareAntigravityPlugin(control, { HOME: home }), /unrecognized files/u);
  fs.rmdirSync(path.join(plugin, "extra"));
  fs.writeFileSync(path.join(plugin, "hooks.json"), "user modified");
  assert.throws(() => prepareAntigravityPlugin(control, { HOME: home }), /refusing to overwrite/u);
  assert.equal(fs.readFileSync(path.join(plugin, "hooks.json"), "utf8"), "user modified");
});

test("on a Dure account the plugin goes into the account's agy folder, never the person's own", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-agy-account-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  const home = path.join(root, "home");
  fs.mkdirSync(home, { mode: 0o700 });
  const control = path.join(root, "control");
  fs.mkdirSync(control, { mode: 0o700 });
  const folder = path.join(root, "accounts/antigravity-work/.gemini");
  prepareAntigravityPlugin(control, { HOME: home }, folder);
  assert.deepEqual(fs.readdirSync(path.join(folder, "config/plugins/dure-lifecycle-v1")).sort(),
    ["hooks.json", "plugin.json"]);
  assert.equal(fs.existsSync(path.join(home, ".gemini")), false);
  assert.throws(() => prepareAntigravityPlugin(control, { HOME: home }, "accounts/relative"), /absolute/u);
});

test("a turn works from its first model call and ends at a fully idle stop", () => {
  for (const name of ["PreInvocation", "PostToolUse"]) {
    const { report } = normalizeAntigravityReport(event(name), fence);
    assert.equal(report.activity, "working");
    assert.equal(report.turn_completed, false);
    assert.equal(report.working_ttl_ms, "86400000");
    assert.deepEqual(report.conversation_identity, { provider_id: "antigravity", conversation_id: conversationId });
  }
  const done = normalizeAntigravityReport(event("Stop", { terminationReason: "NO_TOOL_CALL", fullyIdle: true }), fence);
  assert.deepEqual(done.expectedFence.workspace_id, "fixture-WORKSPACE_ID");
  assert.equal(done.report.activity, "waiting");
  assert.equal(done.report.turn_completed, true);
  assert.equal(done.report.working_ttl_ms, undefined);
  assert.equal(done.report.attention, "none");
  const notes = [];
  const note = (line) => notes.push(line);
  for (const terminationReason of ["USER_CANCELED", "ERROR", "MAX_INVOCATIONS"]) {
    const { report } = normalizeAntigravityReport(event("Stop", { terminationReason, fullyIdle: true }), fence, note);
    assert.equal(report.activity, "waiting", terminationReason);
    assert.equal(report.turn_completed, false, terminationReason);
    // Only an error is one the Host keeps, for Dure to read with the account's usage.
    assert.equal(report.attention, terminationReason === "ERROR" ? "error" : "none", terminationReason);
  }
  assert.deepEqual(notes, []);
  // A reason Dure does not know is noted by its name alone, never other text.
  for (const terminationReason of ["QUOTA_EXHAUSTED", "out of quota: user@example.com", 7, undefined]) {
    const { report } = normalizeAntigravityReport(event("Stop", { terminationReason, fullyIdle: true }), fence, note);
    assert.equal(report.attention, "none");
  }
  assert.deepEqual(notes, [
    "Dure Antigravity lifecycle: a turn ended with a terminationReason Dure does not know: QUOTA_EXHAUSTED",
    "Dure Antigravity lifecycle: a turn ended with a terminationReason Dure does not know: not a name (string)",
    "Dure Antigravity lifecycle: a turn ended with a terminationReason Dure does not know: not a name (number)",
    "Dure Antigravity lifecycle: a turn ended with a terminationReason Dure does not know: none",
  ]);
  // Background work it started still runs: the turn has not ended.
  assert.equal(normalizeAntigravityReport(event("Stop", { terminationReason: "NO_TOOL_CALL", fullyIdle: false }), fence), undefined);
});

test("a subagent, an unknown event or an unfenced terminal reports nothing", () => {
  assert.equal(normalizeAntigravityReport(event("PreInvocation", {
    conversationId: "0b0b0b0b-1b1a-4923-93fb-2d0ab52d9a51" }), fence), undefined);
  for (const fields of [{ conversationId: "" }, { conversationId: "not-a-conversation" }]) {
    assert.equal(normalizeAntigravityReport(event("PreInvocation", fields), fence), undefined);
  }
  for (const name of ["SessionStart", "PreToolUse", "PostInvocation", "FutureEvent"]) {
    assert.equal(normalizeAntigravityReport(event(name), fence), undefined, name);
  }
  assert.equal(normalizeAntigravityReport(event("PreInvocation"), { ...fence, HMUX_SESSION_ID: "" }), undefined);
  // agy before 1.5.22 sends no rootConversationId; its root events still count.
  const { rootConversationId: _, ...legacy } = event("PreInvocation");
  assert.equal(normalizeAntigravityReport(legacy, fence).report.activity, "working");
});

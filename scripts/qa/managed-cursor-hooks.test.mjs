import { afterEach, expect, test } from "vitest";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { prepareCursorPlugin } from "../../crates/dure-app/resources/managed-cursor-plugin.mjs";
import { normalizeCursorReport } from "../../crates/dure-app/resources/managed-cursor-hook.mjs";

const roots = [];
afterEach(() => { for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true }); });
const fence = Object.fromEntries(["WORKSPACE_ID", "SESSION_ID", "RUNNER_PRINCIPAL", "RUNNER_INSTANCE",
  "CHANNEL_EPOCH", "HOST_INSTANCE_ID", "TERMINAL_EPOCH"].map((key) => [`HMUX_${key}`, `fixture-${key}`]));
const conversation = "905bbb07-fb59-4cde-b9ae-ed4af5368299";
const generation = "483cbb9c-3453-498d-beba-240760899d52";
const event = (hook_event_name, fields = {}) => ({
  hook_event_name, conversation_id: conversation, generation_id: generation, ...fields,
});

test("Cursor's optional plugin is prepared only when the selected executable advertises it", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-cursor-capability-")); roots.push(root);
  for (const file of ["managed-cursor-plugin.mjs", "managed-hook-extension.mjs"]) {
    fs.copyFileSync(new URL(`../../crates/dure-app/resources/${file}`, import.meta.url), path.join(root, file));
  }
  const executable = path.join(root, "selected cli");
  const run = () => spawnSync(process.execPath, [path.join(root, "managed-cursor-plugin.mjs"), executable], {
    env: {}, encoding: "utf8", timeout: 5000,
  });
  fs.writeFileSync(executable, '#!/bin/sh\n[ "$*" = "--help" ] || exit 2\nprintf "  --model <model>\\n"\n', { mode: 0o700 });
  const older = run();
  expect(older.status).toBe(1);
  expect(older.stderr).toContain("CLI does not advertise --plugin-dir");
  expect(fs.existsSync(path.join(root, "cursor-plugins"))).toBe(false);
  fs.writeFileSync(executable, '#!/bin/sh\n[ "$*" = "--help" ] || exit 2\nprintf "  --plugin-dir <path>\\n"\n');
  const supported = run();
  expect(supported.status).toBe(0);
  expect(fs.existsSync(path.join(supported.stdout, ".cursor-plugin/plugin.json"))).toBe(true);
  fs.writeFileSync(executable, '#!/bin/sh\nprintf "fixture private diagnostic" >&2\nexit 7\n');
  const unavailable = run();
  expect(unavailable.status).toBe(1);
  expect(unavailable.stderr).toContain("CLI plugin support could not be checked");
  expect(unavailable.stderr).not.toContain("fixture private diagnostic");
});

test("Cursor plugin stays in Dure's private directory and selects the launch's reporter", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-cursor-hooks-")); roots.push(root);
  const plugin = prepareCursorPlugin(root);
  expect(prepareCursorPlugin(root)).toBe(plugin);
  expect(plugin.startsWith(`${root}${path.sep}`)).toBe(true);
  const manifest = JSON.parse(fs.readFileSync(path.join(plugin, ".cursor-plugin/plugin.json")));
  const hooksFile = path.join(plugin, manifest.hooks);
  const hooks = JSON.parse(fs.readFileSync(hooksFile)).hooks;
  expect(Object.keys(hooks)).toEqual(["sessionStart", "beforeSubmitPrompt", "stop"]);
  const command = hooks.stop[0].command;
  expect(execFileSync("/bin/sh", ["-c", command], { env: {}, encoding: "utf8" })).toBe("{}");
  const reporter = path.join(root, "reporter with spaces.mjs");
  fs.writeFileSync(reporter, 'process.stdout.write("selected reporter");');
  expect(execFileSync("/bin/sh", ["-c", command], {
    env: { PATH: process.env.PATH, DURE_CURSOR_HOOK_PATH: reporter }, encoding: "utf8",
  })).toBe("selected reporter");
  fs.writeFileSync(hooksFile, "changed by the person");
  expect(() => prepareCursorPlugin(root)).toThrow(/refusing to overwrite/);
  expect(fs.readFileSync(hooksFile, "utf8")).toBe("changed by the person");
});

test("Cursor turns retain their conversation and count each completed generation once", () => {
  const start = normalizeCursorReport(event("sessionStart"), fence).report;
  expect(start.identity_only).toBe(true);
  expect(start.activity).toBeUndefined();
  const working = normalizeCursorReport(event("beforeSubmitPrompt"), fence).report;
  expect(working).toMatchObject({ activity: "working", attention: "none", turn_completed: false,
    conversation_identity: { provider_id: "cursor", conversation_id: conversation } });
  const stop = event("stop", { status: "completed" });
  const first = normalizeCursorReport(stop, fence).report;
  expect(first).toMatchObject({ activity: "waiting", attention: "none", turn_completed: true });
  expect(normalizeCursorReport(stop, fence).report.turn_completion_id).toBe(first.turn_completion_id);
  expect(normalizeCursorReport({ ...stop, generation_id: conversation }, fence).report.turn_completion_id)
    .not.toBe(first.turn_completion_id);
  for (const status of ["aborted", "error"]) {
    expect(normalizeCursorReport(event("stop", { status }), fence).report).toMatchObject({
      activity: "waiting", attention: status === "error" ? "error" : "none", turn_completed: false,
    });
  }
});

test("unfenced, child and unrecognized events do not invent a main turn or approval", () => {
  for (const key of Object.keys(fence)) {
    const incomplete = { ...fence }; delete incomplete[key];
    expect(normalizeCursorReport(event("beforeSubmitPrompt"), incomplete)).toBeUndefined();
  }
  for (const fields of [{ is_background_agent: true }, { agent_id: "child" },
    { subagent_id: "child" }, { conversation_id: "not-a-conversation" }]) {
    expect(normalizeCursorReport(event("beforeSubmitPrompt", fields), fence)).toBeUndefined();
  }
  for (const name of ["preToolUse", "postToolUse", "subagentStop", "sessionEnd", "futureHook"]) {
    expect(normalizeCursorReport(event(name), fence)).toBeUndefined();
  }
  for (const fields of [{ status: "future" }, { status: "completed", generation_id: "" }]) {
    expect(normalizeCursorReport(event("stop", fields), fence)).toBeUndefined();
  }
});

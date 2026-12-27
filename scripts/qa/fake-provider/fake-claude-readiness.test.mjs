// The QA fake Claude gives the Host the readiness report real Claude gives.
// Since #2177 the Host types a fresh Claude agent's brief into its terminal
// only after Claude's SessionStart hook reports it ready; a fake that never
// reports leaves the brief held, as the Linux package smoke found only in a
// release (#2269). This runs the fake with the managed settings the product
// writes (the vector `claude_managed_hook_settings_v1` is held to) and in the
// environment an AppImage's launcher leaves for the app's terminals.
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, test } from "vitest";

const fixtureRoot = path.dirname(fileURLToPath(import.meta.url));
const settingsVector = new URL(
  "../../../crates/dure-app/testdata/claude-managed-hook-settings-v1.json",
  import.meta.url,
);
const VECTOR_HOOK = "/managed/hook.sh";
const PROMPT_DRAWN = "? for shortcuts";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

/** Managed settings as the product writes them, with a hook that records
 * each event it is handed and the arguments it ran with. */
function managedSettings(root) {
  const record = path.join(root, "events.jsonl");
  const hook = path.join(root, "hook.sh");
  fs.writeFileSync(hook, `#!/bin/sh\nprintf '%s\\t' "$*" >> '${record}'\ncat >> '${record}'\necho >> '${record}'\n`,
    { mode: 0o755 });
  const settings = path.join(root, "settings.json");
  fs.writeFileSync(settings, fs.readFileSync(settingsVector, "utf8").replaceAll(VECTOR_HOOK, hook));
  // Complete lines only: a hook may still be writing the last one.
  const events = () => (fs.existsSync(record) ? fs.readFileSync(record, "utf8") : "")
    .split("\n").slice(0, -1).filter(Boolean).map((line) => {
      const [args, event] = line.split("\t");
      return { args, ...JSON.parse(event) };
    });
  return { settings, events };
}

/** What an AppImage's launcher exports for the app, which its terminals then
 * inherit: Python settings that point into the AppImage, where no Python
 * standard library is, so the system python3 cannot start with them. */
function appImageLauncherEnvironment(root) {
  const appDir = path.join(root, "appimage");
  fs.mkdirSync(path.join(appDir, "usr", "share", "pyshared"), { recursive: true });
  return {
    APPDIR: appDir,
    PYTHONHOME: `${appDir}/usr/`,
    PYTHONPATH: `${appDir}/usr/share/pyshared/:`,
    PYTHONDONTWRITEBYTECODE: "1",
  };
}

function startFakeClaude(root, settings) {
  const child = spawn(path.join(fixtureRoot, "claude"), ["--settings", settings], {
    env: {
      ...process.env,
      ...appImageLauncherEnvironment(root),
      DURE_QA_CAPTURE_DIR: "",
      HEBBIAN_QA_CAPTURE_DIR: "",
      HEBBIAN_QA_SCENARIO: "",
      HMUX_SESSION_ID: "readiness-session",
    },
    stdio: ["pipe", "pipe", "pipe"],
    // Its own process group, so a test can stop it with the tool it runs.
    detached: true,
  });
  const state = { output: "", stderr: "", listeners: new Set() };
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    state.output += chunk;
    for (const listener of state.listeners) listener();
  });
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    state.stderr += chunk;
  });
  const until = (marker, timeoutMs) => new Promise((resolve, reject) => {
    const check = () => {
      if (!state.output.includes(marker)) return;
      clearTimeout(timeout);
      state.listeners.delete(check);
      resolve();
    };
    const timeout = setTimeout(() => {
      state.listeners.delete(check);
      reject(new Error(`fake claude never printed ${JSON.stringify(marker)}: ${state.stderr}`));
    }, timeoutMs);
    state.listeners.add(check);
    check();
  });
  const exited = new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("close", resolve);
  });
  return { child, until, exited, output: () => state.output };
}

describe("the QA fake Claude's readiness", () => {
  test("reports SessionStart through the managed hook before it shows its prompt, then the brief's turn", async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-fake-claude-ready-"));
    roots.push(root);
    const { settings, events } = managedSettings(root);
    const fake = startFakeClaude(root, settings);

    // Process startup can contend with a parallel build; the order is the
    // behavior under test, not the latency.
    await fake.until(PROMPT_DRAWN, 15_000);
    expect(events().map((event) => event.hook_event_name)).toEqual(["SessionStart"]);

    // The Host types the brief into the terminal; it never rides the argv.
    fake.child.stdin.write("ok the brief\n");
    await fake.until("Done. Response for: ok the brief", 15_000);
    fake.child.stdin.end();
    expect(await fake.exited).toBe(0);

    const reported = events();
    expect(reported.map((event) => event.hook_event_name)).toEqual(["SessionStart", "UserPromptSubmit", "Stop"]);
    for (const event of reported) {
      expect(event.args).toBe("claude --managed-direct --terminal-events");
      expect(event.session_id).toBe("readiness-session");
    }
    expect(reported[1].prompt).toBe("ok the brief");
  });
});

describe("the QA fake Claude's endless turn", () => {
  test("keeps working: each tool call reports PreToolUse and prints its lines, and no Stop ends the turn", async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-fake-claude-work-"));
    roots.push(root);
    const { settings, events } = managedSettings(root);
    const fake = startFakeClaude(root, settings);
    try {
      await fake.until(PROMPT_DRAWN, 15_000);
      fake.child.stdin.write("work 1\n");
      // A tool call a second, after the turn's first.
      await fake.until("Read(src/module-03.ts)", 20_000);
      await fake.until("Working\u2026 (2s", 5_000);
    } finally {
      // The process group this test started, by the ID it recorded.
      process.kill(-fake.child.pid, "SIGTERM");
    }
    await fake.exited;

    const names = events().map((event) => event.hook_event_name);
    expect(names.slice(0, 2)).toEqual(["SessionStart", "UserPromptSubmit"]);
    expect(names.slice(2).length).toBeGreaterThanOrEqual(3);
    expect(new Set(names.slice(2))).toEqual(new Set(["PreToolUse"]));
    const tools = events().filter((event) => event.hook_event_name === "PreToolUse");
    expect(tools.slice(0, 3).map((event) => [event.tool_name, event.tool_input.file_path])).toEqual([
      ["Read", "src/module-01.ts"], ["Read", "src/module-02.ts"], ["Read", "src/module-03.ts"],
    ]);
    expect(fake.output()).toContain("\u23bf  Read ");
  });
});

/** The groups of `event` that Claude Code runs for `tool`: one without a
 * matcher or of `*` for every tool, a matcher of plain names for exactly
 * those, and any other as a regular expression. */
function groupsFor(event, tool) {
  const { hooks } = JSON.parse(fs.readFileSync(settingsVector, "utf8"));
  return hooks[event].filter(({ matcher }) => {
    if (!matcher || matcher === "*") return true;
    if (/^[\w|]+$/.test(matcher)) return matcher.split("|").includes(tool);
    return new RegExp(matcher).test(tool);
  });
}

describe("the managed settings' permission prompts", () => {
  test("a question runs the one hook that may wait a day for its answers", () => {
    expect(groupsFor("PermissionRequest", "AskUserQuestion").map((group) => group.hooks[0].timeout))
      .toEqual([24 * 60 * 60]);
  });

  test.each(["Bash", "Write", "ExitPlanMode", "mcp__server__ask", "AskUserQuestions", "MyAskUserQuestion", "Task"])(
    "an approval of %s runs the one hook that only reports", (tool) => {
      expect(groupsFor("PermissionRequest", tool).map((group) => group.hooks[0].timeout)).toEqual([3]);
    });
});

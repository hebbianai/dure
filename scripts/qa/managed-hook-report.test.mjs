import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs, { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

const reporter = fileURLToPath(new URL("../../crates/dure-app/resources/managed-hook-report.mjs", import.meta.url));
const environment = Object.fromEntries(["WORKSPACE_ID", "SESSION_ID", "RUNNER_PRINCIPAL", "RUNNER_INSTANCE",
  "CHANNEL_EPOCH", "HOST_INSTANCE_ID", "TERMINAL_EPOCH"].map((key) => [`HMUX_${key}`, `fixture-${key}`]));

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

test("an incomplete Host fence cannot report", async () => {
  const { managedFence } = await import(reporter);
  assert.equal(managedFence(environment).session_id, "fixture-SESSION_ID");
  for (const key of Object.keys(environment)) {
    const incomplete = { ...environment };
    delete incomplete[key];
    assert.equal(managedFence(incomplete), undefined, key);
  }
  assert.equal(managedFence({ ...environment, HMUX_TERMINAL_EPOCH: "" }), undefined);
});

test("working and background-work reports hold a lease and match hmux-runtime-contract schemaVersion", async () => {
  const { managedFence, managedStateReport } = await import(reporter);
  const fence = managedFence(environment);
  assert.deepEqual(managedStateReport(fence, { request_id: "1", activity: "working" }), {
    schema: "hmux-managed-agent-state-report-v1", schemaVersion: 1, expectedFence: fence,
    report: { request_id: "1", identity_only: false, activity: "working", working_ttl_ms: "86400000" },
  });
  assert.deepEqual(
    managedStateReport(fence, { request_id: "1b", activity: "waiting", background_work: true }),
    {
      schema: "hmux-managed-agent-state-report-v1", schemaVersion: 3, expectedFence: fence,
      report: { request_id: "1b", identity_only: false, activity: "waiting", background_work: true, working_ttl_ms: "86400000" },
    },
  );
  const causality = { source_epoch: "epoch-1", source_sequence: "1" };
  assert.equal(
    managedStateReport(fence, { request_id: "1c", activity: "working", causality }).schemaVersion,
    2,
  );
  assert.equal(
    managedStateReport(fence, { request_id: "1d", activity: "waiting", background_work: true, causality }).schemaVersion,
    3,
  );
  assert.deepEqual(managedStateReport(fence, { request_id: "2", activity: "waiting" }), {
    schema: "hmux-managed-agent-state-report-v1", schemaVersion: 1, expectedFence: fence,
    report: { request_id: "2", identity_only: false, activity: "waiting" },
  });
  assert.deepEqual(managedStateReport(fence, { request_id: "3", identity_only: true }), {
    schema: "hmux-managed-agent-state-report-v1", schemaVersion: 1, expectedFence: fence,
    report: { request_id: "3", identity_only: true },
  });
});

test("broker refusal logs its validated refusal code without echoing message prose", () => {
  const secret = "REFUSAL-SECRET-4B2E";
  const dir = mkdtempSync(join(tmpdir(), "managed-hook-report-refused-"));
  try {
    const runWithReply = (reply) => {
      const runtime = join(dir, "runtime");
      const body = JSON.stringify(reply);
      writeFileSync(runtime, `#!/bin/sh\ncat >/dev/null\nprintf 'XXXX%s' ${JSON.stringify(body)}\n`);
      chmodSync(runtime, 0o755);
      const script = `
        const { reportManagedHook } = await import(${JSON.stringify(reporter)});
        await reportManagedHook(${JSON.stringify(runtime)}, () => ({ state: "report" }), "Fixture");
      `;
      return spawnSync(process.execPath, ["--input-type=module", "-e", script],
        { input: "{}", encoding: "utf8" });
    };
    const coded = runWithReply({
      state: "refused",
      payload: { code: "hmux_managed_agent_state_report_request_invalid", message: `${secret} unsupported` },
    });
    assert.equal(coded.status, 0);
    assert.equal(coded.stdout, "{}");
    assert.doesNotMatch(coded.stderr, new RegExp(secret));
    assert.match(coded.stderr, /Dure Fixture lifecycle: lifecycle report failed \(hmux_managed_agent_state_report_request_invalid\)/);

    const malformedCode = runWithReply({
      state: "refused",
      payload: { code: `${secret} bad code`, message: secret },
    });
    assert.equal(malformedCode.status, 0);
    assert.equal(malformedCode.stdout, "{}");
    assert.doesNotMatch(malformedCode.stderr, new RegExp(secret));
    assert.match(malformedCode.stderr, /Dure Fixture lifecycle: lifecycle report failed \(Error\)/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("Pi's extension reports in order, and a refused report stops neither Pi nor the next one", () => {
  const dir = mkdtempSync(join(tmpdir(), "managed-pi-extension-"));
  try {
    const runtime = join(dir, "runtime");
    const delivered = join(dir, "delivered");
    // Keeps each request without its frame header, and refuses every one.
    writeFileSync(runtime, `#!/bin/sh\ntail -c +5 >>'${delivered}'\necho >>'${delivered}'\nexit 1\n`);
    chmodSync(runtime, 0o755);
    copyFileSync(reporter, join(dir, "managed-hook-report.mjs"));
    const extension = join(dir, "managed-pi-extension.mjs");
    writeFileSync(extension, readFileSync(new URL("../../crates/dure-app/resources/managed-pi-extension.mjs", import.meta.url), "utf8")
      .replace('"__DURE_HMUX_RUNTIME_EXECUTABLE__"', JSON.stringify(runtime)));
    const script = `
      const { default: extension } = await import(${JSON.stringify(pathToFileURL(extension).href)});
      const handlers = {};
      extension({ on: (name, handler) => { handlers[name] = handler; } });
      const context = (idle) => ({ isIdle: () => idle, sessionManager: {
        getLeafEntry: () => ({ id: "leaf", type: "message", message: { role: "assistant", stopReason: "stop" } }),
        getSessionId: () => "conversation", getSessionFile: () => ${JSON.stringify(extension)},
      } });
      handlers.agent_start({ type: "agent_start" }, context(false));
      handlers.agent_settled({ type: "agent_settled" }, context(true));
      await handlers.session_shutdown();
    `;
    const result = spawnSync(process.execPath, ["--input-type=module", "-e", script],
      { env: { ...environment, PATH: process.env.PATH }, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    const reports = readFileSync(delivered, "utf8").trim().split("\n").map((line) => JSON.parse(line).report);
    assert.deepEqual(reports.map(({ activity, turn_completed, turn_completion_id, working_ttl_ms }) =>
      ({ activity, turn_completed, turn_completion_id, working_ttl_ms })), [
      { activity: "working", turn_completed: false, turn_completion_id: undefined, working_ttl_ms: "86400000" },
      { activity: "waiting", turn_completed: true, turn_completion_id: "conversation:leaf", working_ttl_ms: undefined },
    ]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

for (const [provider, variable, home, event] of [
  ["gemini", "DURE_GEMINI_HOOK_PATH", "GEMINI_CLI_HOME", "BeforeAgent"],
  ["qwen", "DURE_QWEN_HOOK_PATH", "QWEN_HOME", "Stop"],
]) {
  test(provider + " installs an immutable Windows extension and runs one command across shells", (t) => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "managed & windows ")));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const resources = dirname(reporter);
    const installer = join(root, "managed-" + provider + "-extension.mjs");
    copyFileSync(join(resources, "managed-" + provider + "-extension.mjs"), installer);
    copyFileSync(join(resources, "managed-hook-extension.mjs"), join(root, "managed-hook-extension.mjs"));
    const preload = join(root, "windows.cjs");
    writeFileSync(preload, "Object.defineProperty(process, 'platform', {value:'win32'}); delete process.getuid;"
      + "if (process.env.TEST_PROFILE) require('node:os').homedir = () => process.env.TEST_PROFILE;");
    const install = (environment = { [home]: root }) => spawnSync(process.execPath, ["--require", preload, installer],
      { env: { ...process.env, ...environment }, encoding: "utf8" });
    const installed = install();
    assert.equal(installed.status, 0, installed.stderr);
    const hook = join(root, "managed-" + provider + "-hook.mjs");
    assert.equal(installed.stdout, hook);
    const extensions = join(root, provider === "gemini" ? ".gemini" : "", "extensions");
    const directory = join(extensions, "dure-lifecycle-windows-v1");
    const hooks = join(directory, "hooks", "hooks.json");
    const original = readFileSync(hooks, "utf8");
    assert.equal(install().status, 0);
    assert.equal(readFileSync(hooks, "utf8"), original);
    const { command, env: own } = JSON.parse(original).hooks[event][0].hooks[0];
    // Gemini CLI always takes PowerShell, which never looks in the project's folder.
    assert.deepEqual(own, provider === "qwen" ? { NoDefaultCurrentDirectoryInExePath: "1" } : undefined);
    // The programs take the profile's folder on Windows, whatever HOME says.
    const [profile, elsewhere] = ["profile", "elsewhere"].map((name) => join(root, name));
    for (const folder of [profile, elsewhere]) mkdirSync(folder);
    const plain = install({ [home]: "", HOME: elsewhere, TEST_PROFILE: profile });
    assert.equal(plain.status, 0, plain.stderr);
    assert.deepEqual(readdirSync(elsewhere), []);
    assert.deepEqual(readdirSync(profile), [provider === "gemini" ? ".gemini" : ".qwen"]);
    assert.match(command, /^node\.exe -e "[^"$`%!^\\\r\n]+"$/u);
    assert.ok(command.includes(variable));
    writeFileSync(hook, "import fs from 'node:fs'; process.stdout.write(process.argv[1] + fs.readFileSync(0));");
    const bin = join(root, "bin");
    mkdirSync(bin);
    if (process.platform !== "win32") symlinkSync(process.execPath, join(bin, "node.exe"));
    const shells = [["bash", "-c"]];
    if (!spawnSync("pwsh", ["-NoProfile", "-Command", "exit"]).error) {
      shells.push(["pwsh", "-NoProfile", "-NonInteractive", "-Command"]);
    }
    for (const [shell, ...args] of shells) {
      for (const active of [false, true]) {
        const env = { ...process.env, PATH: [bin, dirname(process.execPath), process.env.PATH].join(delimiter) };
        if (active) env[variable] = hook;
        else delete env[variable];
        const result = spawnSync(shell, [...args, command], { env, encoding: "utf8", input: "stdin" });
        assert.equal(result.status, 0, result.stderr);
        assert.equal(result.stdout, active ? hook + "stdin" : "{}");
      }
    }
    const extra = join(directory, "foreign");
    writeFileSync(extra, "keep");
    assert.match(install().stderr, /unrecognized files/u);
    assert.equal(readFileSync(extra, "utf8"), "keep");
    rmSync(extra);
    writeFileSync(hooks, "modified");
    assert.match(install().stderr, /refusing to overwrite/u);
    assert.equal(readFileSync(hooks, "utf8"), "modified");
    rmSync(join(directory, "hooks"), { recursive: true });
    const linked = join(root, "linked");
    mkdirSync(linked);
    writeFileSync(join(linked, "hooks.json"), original);
    symlinkSync(linked, join(directory, "hooks"), "junction");
    assert.notEqual(install().status, 0);
  });
}

test("Windows reports model completion without getuid and never treats a shell as Qwen", async (t) => {
  const root = mkdtempSync(join(tmpdir(), "managed reports "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const { normalizeGeminiReport } = await import("../../crates/dure-app/resources/managed-gemini-hook.mjs");
  const { normalizeQwenReport } = await import("../../crates/dure-app/resources/managed-qwen-hook.mjs");
  const platform = Object.getOwnPropertyDescriptor(process, "platform");
  const getuid = Object.getOwnPropertyDescriptor(process, "getuid");
  t.after(() => {
    Object.defineProperty(process, "platform", platform);
    if (getuid) Object.defineProperty(process, "getuid", getuid);
  });
  Object.defineProperty(process, "platform", { value: "win32" });
  delete process.getuid;
  const session = "905bbb07-fb59-4cde-b9ae-ed4af5368299";
  const transcript = join(root, "main.jsonl");
  writeFileSync(transcript, JSON.stringify({ sessionId: session, kind: "main" }) + "\n");
  const event = (name) => ({ hook_event_name: name, session_id: session, transcript_path: transcript,
    timestamp: "2026-09-17T10:00:00.000Z" });
  const gemini = (name, fields) => normalizeGeminiReport({ ...event(name), ...fields }, environment, root);
  assert.equal(gemini("BeforeModel").report.activity, "working");
  gemini("AfterModel", { llm_response: { candidates: [{ finishReason: "STOP" }] } });
  assert.equal(gemini("AfterAgent", { prompt_response: "Done" }).report.turn_completed, true);
  mkdirSync(join(root, "sessions"));
  writeFileSync(join(root, "sessions", process.ppid + ".json"), JSON.stringify({ pid: process.ppid, kind: "headless" }));
  const qwen = (input) => normalizeQwenReport(input, { ...environment, QWEN_HOME: root });
  assert.equal(qwen(event("UserPromptSubmit")).report.activity, "working");
  const end = qwen({ ...event("Stop"), prompt_id: "prompt", last_assistant_message: "Done" });
  assert.equal(end.report.turn_completed, true);
  assert.equal(end.announcedByProcess, undefined);
});

test("two launches that publish the Windows extension at once both get it", async (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "managed twice ")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const { prepareHookExtension } = await import("../../crates/dure-app/resources/managed-hook-extension.mjs");
  const files = { "hooks/hooks.json": "{}" };
  const extensions = join(root, "home", "extensions");
  const rename = fs.renameSync;
  t.after(() => { fs.renameSync = rename; });
  let other = true;
  fs.renameSync = (from, to) => {
    if (other) rename(from, to);
    throw Object.assign(new Error("not permitted"), { code: "EPERM" });
  };
  prepareHookExtension(root, extensions, files);
  assert.equal(readFileSync(join(extensions, "dure-lifecycle-v1/hooks/hooks.json"), "utf8"), "{}");
  other = false;
  assert.throws(() => prepareHookExtension(root, extensions, files, "another"), /not permitted/u);
});

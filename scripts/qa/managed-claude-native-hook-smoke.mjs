#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:http";
import { mkdir, mkdtemp, readFile, realpath, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { runBoundedOwnedProcessGroup } from "./lib/bounded-owned-process-group.mjs";

const self = fileURLToPath(import.meta.url);
const prefix = "dure-managed-claude-native-hook-";
const quote = value => `'${value.replaceAll("'", "'\\''")}'`;

function environment(scope, port) {
  return {
    HOME: path.join(scope, "home"), DURE_HOME: path.join(scope, "dure"),
    CLAUDE_CONFIG_DIR: path.join(scope, "config"), PATH: path.join(scope, "bin"),
    HMUX_DISCOVERY_ROOT: path.join(scope, "discovery"), DURE_APP_CHANNEL: "stable",
    HMUX_SESSION_ID: "qa-only-session", HMUX_WORKSPACE_ID: "qa-only-workspace",
    HMUX_RUNNER_PRINCIPAL: "qa-only-principal", HMUX_RUNNER_INSTANCE: "qa-only-runner",
    HMUX_CHANNEL_EPOCH: "1", HMUX_HOST_INSTANCE_ID: "qa-only-host",
    HMUX_TERMINAL_EPOCH: "qa-only-terminal",
    ANTHROPIC_API_KEY: "qa-no-real-provider-access", ANTHROPIC_BASE_URL: `http://127.0.0.1:${port}`,
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1", DISABLE_AUTOUPDATER: "1",
    TERM: "dumb", CI: "1", LANG: "en_US.UTF-8", TMPDIR: scope,
  };
}

async function prepare(scope) {
  for (const directory of ["home", "dure", "config", "bin", "discovery"]) {
    await mkdir(path.join(scope, directory), { recursive: true, mode: 0o700 });
  }
}

// A stand-in for the Hmux runtime's state-report broker: it records each
// request it is handed and answers that the Host applied it.
async function fakeBroker(scope) {
  const runtime = path.join(scope, "hmux-runtime");
  const record = path.join(scope, "broker-requests.jsonl");
  await writeFile(runtime, `#!${process.execPath}
const fs = require("node:fs");
const chunks = [];
process.stdin.on("data", chunk => chunks.push(chunk));
process.stdin.on("end", () => {
  const framed = Buffer.concat(chunks);
  fs.appendFileSync(${JSON.stringify(record)}, JSON.stringify({
    argv: process.argv.slice(2), request: JSON.parse(framed.subarray(4).toString("utf8")),
  }) + "\\n");
  const body = Buffer.from(JSON.stringify({ state: "completed", payload: "applied" }));
  const header = Buffer.alloc(4);
  header.writeUInt32BE(body.length);
  process.stdout.write(Buffer.concat([header, body]));
});
`, { mode: 0o700 });
  const requests = async () => (await readFile(record, "utf8").catch(() => ""))
    .split("\n").filter(Boolean).map(line => JSON.parse(line));
  return { runtime, requests };
}

// The hook as the app publishes it (`claude_native_hook_shim_v1`): it names
// the runtime whose broker decides each event and runs the companion.
async function publishHook(scope, companion, runtime) {
  const hook = path.join(scope, "managed-hook.sh");
  await writeFile(hook, `#!/bin/sh\nexport DURE_HMUX_RUNTIME_EXECUTABLE=${quote(runtime)}\nexec ${quote(companion)} managed-claude-hook\n`, { mode: 0o700 });
  return hook;
}

// An Ultracode launch passes one settings document: the managed hooks with
// the selection's `ultracode` setting, never a second --settings, which would
// replace the managed hooks.
async function ultracodeLaunch(scope, settings) {
  const composed = path.join(scope, "ultracode-settings.json");
  const managed = JSON.parse(await readFile(settings, "utf8"));
  await writeFile(composed, JSON.stringify({ ...managed, ultracode: true }), { mode: 0o600 });
  return ["--settings", composed, "--effort", "xhigh"];
}

async function runProvider(scope, companion, claude, { existingHooks = false, ultracode = false }, publishedSettings) {
  await prepare(scope);
  const broker = await fakeBroker(scope);
  const hook = await publishHook(scope, companion, broker.runtime);
  // The app's published document, with each hook pointed at this probe's own
  // publication, whose broker the probe reads.
  const settings = path.join(scope, "managed-settings.json");
  const document = publishedSettings
    ? JSON.parse(await readFile(publishedSettings, "utf8"))
    : { hooks: { SessionStart: [{ hooks: [{
      type: "command", command: "managed-hook.sh",
      args: ["claude", "--managed-direct", "--terminal-events"], timeout: 30,
    }] }] } };
  for (const groups of Object.values(document.hooks)) {
    for (const group of groups) for (const handler of group.hooks) handler.command = hook;
  }
  await writeFile(settings, JSON.stringify(document), { mode: 0o600 });
  const originals = [];
  if (existingHooks) {
    for (const [name, directory] of [
      ["account", path.join(scope, "config")],
      ["project", path.join(scope, "home", ".claude")],
    ]) {
      await mkdir(directory, { recursive: true, mode: 0o700 });
      const marker = path.join(scope, `${name}-hook-count`);
      const command = path.join(scope, `${name}-hook.sh`);
      await writeFile(command, `#!/bin/sh\nprintf 'x' >> '${marker.replaceAll("'", "'\\''")}'\n`, { mode: 0o700 });
      const file = path.join(directory, "settings.json");
      const contents = `  ${JSON.stringify({ hooks: { SessionStart: [{ hooks: [{ type: "command", command }] }] } }, null, 2)}\n\n`;
      await writeFile(file, contents, { mode: 0o600 });
      originals.push({ file, contents, marker });
    }
  }
  // The provider's API: Claude reaches nothing beyond this machine.
  let providerRequests = 0;
  const server = createServer((request, response) => {
    providerRequests += 1;
    request.resume();
    response.writeHead(401).end("{}");
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const port = server.address().port;
  try {
    const launch = ultracode ? await ultracodeLaunch(scope, settings) : ["--settings", settings];
    const child = spawn(claude, [...launch, "--init-only"], {
      cwd: path.join(scope, "home"), env: environment(scope, port), stdio: ["pipe", "ignore", "ignore"],
    });
    child.stdin.end();
    const [code, signal] = await once(child, "close");
    assert.equal(code, 0, "Actual provider initialization failed");
    const sessionStarts = (await broker.requests())
      .filter(({ request }) => request.claudeHook?.event?.hook_event_name === "SessionStart");
    assert.equal(sessionStarts.length, 1, "No-Python native SessionStart must reach the broker exactly once");
    const [{ argv, request }] = sessionStarts;
    assert.deepEqual(argv, ["--no-autostart", "internal-hmux-managed-agent-state-report"]);
    const conversation = request.claudeHook.event.session_id;
    const hasConversation = typeof conversation === "string" && conversation.length > 0;
    const exactFence = JSON.stringify(request.expectedFence) === JSON.stringify({
      workspace_id: "qa-only-workspace", session_id: "qa-only-session",
      runner_principal: "qa-only-principal", runner_instance: "qa-only-runner", channel_epoch: "1",
      host_instance_id: "qa-only-host", terminal_epoch: "qa-only-terminal",
    });
    assert(exactFence && hasConversation, "Native identity or inherited fence is missing");
    // The broker tells the pane's own Claude process from another one that
    // inherits its fence (a background session) by this process.
    const reportingProcess = request.announcedByProcess;
    assert.equal(reportingProcess, child.pid, "The hook must name the Claude process that ran it");
    const reports = sessionStarts.length;
    for (const { file, contents, marker } of originals) {
      assert.equal(await readFile(file, "utf8"), contents, "Existing hook configuration changed");
      assert.equal(await readFile(marker, "utf8"), "x", "Existing hook must execute exactly once");
    }
    return { existingHooks, ultracode, code, signal, reports, exactFence, hasConversation, reportingProcess, providerRequests, preservedFiles: originals.length };
  } finally {
    await new Promise(resolve => server.close(resolve));
  }
}

export async function runNativeHookProbe(root, companion, claude, publishedSettings) {
  assert(path.isAbsolute(root) && path.basename(root).startsWith(prefix));
  const receipts = [];
  for (const [name, scenario] of [
    ["clean", {}], ["existing-hooks", { existingHooks: true }], ["ultracode", { ultracode: true }],
  ]) {
    const receipt = await runProvider(path.join(root, name), companion, claude, scenario, publishedSettings);
    receipts.push(receipt);
    console.log(JSON.stringify(receipt));
  }
  // Keep stdin open: the invocation must finish at its own deadline, including
  // runtime teardown, without relying on the supervisor to kill it. Input that
  // never arrives is a failed hook; only a late broker answer degrades.
  const scope = path.join(root, "held-stdin");
  await prepare(scope);
  const { runtime } = await fakeBroker(scope);
  const start = performance.now();
  const child = spawn(companion, ["managed-claude-hook"], {
    cwd: scope, env: { ...environment(scope, 1), DURE_HMUX_RUNTIME_EXECUTABLE: runtime },
    stdio: ["pipe", "ignore", "pipe"],
  });
  let error = "";
  child.stderr.on("data", chunk => { error = (error + chunk.toString()).slice(-1_024); });
  const [code, signal] = await once(child, "close");
  const elapsedMs = Math.round(performance.now() - start);
  assert.equal(code, 1);
  assert.equal(signal, null);
  assert(error.includes("managed_hook_input_unavailable"));
  assert(elapsedMs < 4_000, "Held stdin prevented bounded runtime teardown");
  receipts.push({ heldStdin: true, code, signal, elapsedMs });
  await writeFile(path.join(root, "receipt.json"), JSON.stringify(receipts, null, 2), { mode: 0o600 });
  console.log(JSON.stringify(receipts.at(-1)));
}

async function main() {
  const [operation, ...args] = process.argv.slice(2);
  if (operation === "--worker") {
    await runNativeHookProbe(...args);
    return;
  }
  assert(operation && args.length === 1, "Usage: node scripts/qa/managed-claude-native-hook-smoke.mjs <dure-control-plane> <claude>");
  const companion = await realpath(operation);
  const claude = await realpath(args[0]);
  const root = await mkdtemp(path.join(os.tmpdir(), prefix));
  const control = path.join(root, "control");
  await mkdir(control, { mode: 0o700 });
  console.log(`Managed Claude native hook QA root: ${root}`);
  process.exitCode = await runBoundedOwnedProcessGroup(control, "90", process.execPath, [self, "--worker", root, companion, claude]);
}

if (process.argv[1] && path.resolve(process.argv[1]) === self) await main();

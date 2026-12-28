import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { orchestrationLaunchIntegration } from "../../cli/lib/orchestration-launch-integration.mjs";
import { prepareHookExtension } from "../../crates/dure-app/resources/managed-hook-extension.mjs";
import {
  prepareAntigravityPlugin,
  removeAntigravityPlugin,
} from "../../crates/dure-app/resources/managed-antigravity-plugin.mjs";
import {
  enrollAntigravityLaunch,
  enrollAntigravitySession,
  normalizeAntigravityReport,
  reportResumedTurn,
  resumedTurnReport,
} from "../../crates/dure-app/resources/managed-antigravity-hook.mjs";
import { handleMcpRequest } from "../../cli/lib/orchestration-mcp-server.mjs";

const fence = Object.fromEntries(["WORKSPACE_ID", "SESSION_ID", "RUNNER_PRINCIPAL", "RUNNER_INSTANCE",
  "CHANNEL_EPOCH", "HOST_INSTANCE_ID", "TERMINAL_EPOCH"].map((key) => [`HMUX_${key}`, `fixture-${key}`]));
const conversationId = "549a466f-1b1a-4923-93fb-2d0ab52d9a51";
const transcripts = fs.mkdtempSync(path.join(os.tmpdir(), "dure-agy-transcripts-"));
process.on("exit", () => fs.rmSync(transcripts, { recursive: true, force: true }));
/** A transcript as agy keeps it: one step on each line. */
function transcript(name, ...steps) {
  const file = path.join(transcripts, `${name}.jsonl`);
  fs.writeFileSync(file, steps.map((step) => `${typeof step === "string" ? step : JSON.stringify(step)}\n`).join(""));
  return file;
}
const emptyTranscript = transcript("empty");
// The fields agy (1.5.30) gives every hook event, then the event's own.
const event = (hookEventName, fields = {}) => ({ conversationId, rootConversationId: conversationId,
  workspacePaths: ["/fixture/project"], cwd: "/fixture/project", modelName: "gemini-4-neon",
  transcriptPath: emptyTranscript, artifactDirectoryPath: `/fixture/brain/${conversationId}`,
  lastUserInput: "fixture prompt", hookEventName, ...fields });
const resources = fileURLToPath(new URL("../../crates/dure-app/resources/", import.meta.url));
const cliScriptPath = fileURLToPath(new URL("../../cli/dure.mjs", import.meta.url));

/** The first version exactly as Dure's channels before v2 published it. */
const firstVersionCommand =
  'if [ -n "$DURE_ANTIGRAVITY_HOOK_PATH" ]; then exec node "$DURE_ANTIGRAVITY_HOOK_PATH"; else printf "{}"; fi';
const firstVersionHandler = [{ type: "command", timeout: 5, command: firstVersionCommand }];
const firstVersionFiles = {
  "plugin.json": JSON.stringify({
    name: "dure-lifecycle-v1", version: "1.0.0",
    description: "Tells Dure when an agy session Dure started works and finishes a turn. Does nothing outside Dure.",
  }),
  "hooks.json": JSON.stringify({ "dure-lifecycle": { enabled: true, PreInvocation: firstVersionHandler,
    PostToolUse: [{ matcher: "*", hooks: firstVersionHandler }], Stop: firstVersionHandler } }),
};

function scratch(t, prefix, { runtime = true, launchEnv = true, controlPlane = true, node = true } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const home = path.join(root, "home");
  const control = path.join(root, "control");
  for (const directory of [home, control]) fs.mkdirSync(directory, { mode: 0o700 });
  return {
    root,
    home,
    control,
    runtime: runtime ? installRuntime(home, "build-1", { launchEnv, controlPlane, node }) : null,
  };
}

let nodeCopy;
/** One copy of this Node for every fixture runtime, linked in, since the
 * CLI's installer copies its runtime rather than linking to one. */
function sharedNode() {
  if (!nodeCopy) {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), "dure-agy-node-"));
    process.on("exit", () => fs.rmSync(directory, { recursive: true, force: true }));
    nodeCopy = path.join(directory, "node");
    fs.copyFileSync(process.execPath, nodeCopy, fs.constants.COPYFILE_FICLONE);
    fs.chmodSync(nodeCopy, 0o755);
  }
  return nodeCopy;
}

/** A stand-in `dure-control-plane` script (POSIX `/bin/sh`, no Node) that
 * advertises `--launch-env` when `launchEnv` is true and answers `tools: []`
 * over stdio when started outside Dure. */
function controlPlaneStandIn({ launchEnv = true } = {}) {
  const usage = launchEnv
    ? "       dure-control-plane mcp-stdio-relay --launch-env <VAR> [--fallback-env <VAR> [--fallback-unless-path <PATH>]] [--retired-env <VAR>...] [--marker-env <VAR>...]"
    : "       dure-control-plane mcp-stdio-relay --node <PATH> --worker <PATH> --catalogue <PATH> --receipt-json <JSON> [--idle-ms <MS>]";
  return [
    "#!/bin/sh",
    'if [ "${1:-}" = "--help" ]; then',
    `  printf '%s\\n' '${usage}' >&2`,
    "  exit 2",
    "fi",
    'if [ "${1:-}" = "mcp-stdio-relay" ]; then',
    "  while IFS= read -r line; do",
    '    case "$line" in',
    '      *"\\"initialize\\""*) printf \'%s\\n\' \'{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"dure-orchestration","version":"1"}}}\' ;;',
    '      *"\\"tools/list\\""*) printf \'%s\\n\' \'{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}\' ;;',
    '      *"\\"ping\\""*) printf \'%s\\n\' \'{"jsonrpc":"2.0","id":3,"result":{}}\' ;;',
    "    esac",
    "  done",
    "  exit 0",
    "fi",
    "exit 2",
    "",
  ].join("\n");
}

/** A channel's CLI install at `installRoot`, as its installer lays it out:
 * `current` names one immutable version, whose `bin/dure-control-plane` and
 * `bin/node` are executables. */
function installRuntimeAt(installRoot, build, { launchEnv = true, controlPlane = true, node = true } = {}) {
  const bin = path.join(installRoot, "versions", build, "bin");
  fs.mkdirSync(bin, { recursive: true, mode: 0o755 });
  if (node) fs.linkSync(sharedNode(), path.join(bin, "node"));
  if (controlPlane) {
    fs.writeFileSync(path.join(bin, "dure-control-plane"), controlPlaneStandIn({ launchEnv }), { mode: 0o755 });
  }
  const next = path.join(installRoot, ".current-next");
  fs.symlinkSync(`versions/${build}`, next);
  fs.renameSync(next, path.join(installRoot, "current"));
  return {
    controlPlane: path.join(installRoot, "current/bin/dure-control-plane"),
    node: path.join(installRoot, "current/bin/node"),
  };
}

/** The stable channel's CLI install in `home`. */
function installRuntime(home, build, options) {
  return installRuntimeAt(path.join(home, ".local/share/hebbian-ide-cli"), build, options);
}

const lifecyclePlugin = (folder) => path.join(folder, "config/plugins/dure-lifecycle-v2");
const serverPlugin = (folder) => path.join(folder, "config/plugins/dure-inbox-v2");
const readPlugin = (folder) => path.join(folder, "config/plugins/dure-inbox-read-v2");
const legacyServerPlugin = (folder) => path.join(folder, "config/plugins/dure-inbox-v1");
const legacyReadPlugin = (folder) => path.join(folder, "config/plugins/dure-inbox-read-v1");

/** Every file below `directory` with its bytes, to prove nothing was written. */
function tree(directory) {
  return fs.readdirSync(directory, { recursive: true }).sort().map((name) => {
    const entry = path.join(directory, name);
    const stat = fs.lstatSync(entry);
    if (!stat.isFile()) return [name, null];
    // The runtime itself, by its size and time.
    return [name, stat.size > 1024 * 1024 ? `${stat.size}@${stat.mtimeMs}` : fs.readFileSync(entry, "utf8")];
  });
}

/** Every hook command a plugin declares, by event. */
function hookCommands(plugin) {
  const groups = JSON.parse(fs.readFileSync(path.join(plugin, "hooks.json"), "utf8"));
  return Object.values(groups).flatMap((group) => Object.entries(group).filter(([key]) => key !== "enabled")
    .flatMap(([name, handlers]) => handlers.flatMap((handler) => (handler.hooks ?? [handler])
      .map((hook) => [name, hook.command]))));
}

/** Speaks MCP to the server agy would start from `plugin`, and returns its
 * answers once it has ended. */
async function talkToServer(plugin, environment, messages,
  expected = messages.filter((message) => message.id !== undefined).length) {
  const { mcpServers } = JSON.parse(fs.readFileSync(path.join(plugin, "mcp_config.json"), "utf8"));
  const { command, args } = mcpServers.dure;
  assert.ok(path.isAbsolute(command), command);
  const child = spawn(command, args, { env: environment, stdio: ["pipe", "pipe", "pipe"] });
  let output = "";
  let diagnostics = "";
  child.stdout.on("data", (bytes) => { output += bytes; });
  child.stderr.on("data", (bytes) => { diagnostics += bytes; });
  const answers = [];
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`no answer: ${output} ${diagnostics}`)), 15_000);
    child.stdout.on("data", () => {
      if (output.split("\n").filter(Boolean).length >= expected) { clearTimeout(timer); resolve(); }
    });
    child.on("exit", () => { clearTimeout(timer); resolve(); });
    for (const message of messages) {
      child.stdin.write(`${typeof message === "string" ? message : JSON.stringify(message)}\n`);
    }
  });
  child.stdin.end();
  const status = await new Promise((resolve) => {
    if (child.exitCode !== null) resolve(child.exitCode);
    else child.on("exit", (code) => resolve(code));
  });
  for (const line of output.split("\n").filter(Boolean)) answers.push(JSON.parse(line));
  return { answers, status, diagnostics };
}

const initialize = { jsonrpc: "2.0", id: 1, method: "initialize",
  params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "agy", version: "fixture" } } };
const conversation = [
  initialize,
  { jsonrpc: "2.0", method: "notifications/initialized" },
  { jsonrpc: "2.0", id: 2, method: "tools/list" },
];

/** The sha256 of each file of Dure's agy plugins, with the paths that name
 * where they are written as PLUGIN, PLUGINS, CONTROL_PLANE and RUNTIME. A
 * version's files never change: a change to any of them takes a new plugin
 * name, and a new pin. */
const PLUGIN_SHA256 = {
  "dure-lifecycle-v2": { "hooks.json": "4dbbb33eecd59b0e8d348ab9f6b2508cb333fd53ed7543d7e5b5e1e3e1f0e82b", "plugin.json": "6991d44269044b621520da0b04be07d5772374fc51dc9e9f940c424db32a275b" },
  "dure-inbox-v2": { "mcp_config.json": "1737ab733d10e2deceafe902e527f58340d9986ca8a6f7409f3de8af927350d3", "plugin.json": "24c7b30ad6f06f4b7150e0f2ebbc05795c3b8627af8f0b0d175439bb087092e2" },
  "dure-inbox-read-v2": { "hooks.json": "05b873edb8341110656560beeb3c2d0e08e7e1c3dfde88ac78494a1588773e17", "inbox-read.mjs": "15ea6d1ff61a0c101580ed00975283111c9e4f451a80e3e6f7cab8e3b764d8cd", "plugin.json": "0e68378fbee2b1f23f7c26e7bbffe3b76dbf21186d2bc1f68ed8d148875dcba4" },
};
const LEGACY_PLUGIN_SHA256 = {
  "dure-inbox-v1": { "mcp_config.json": "1206485cb10a5b8adbaf8cacb57a0fb3b71641e731b246e34896d73bc4e82254", "orchestration-mcp.mjs": "80bd9edd6306a4290c6746ae6a828c888e15ed02f262beb53f2b99fef6fc06fc", "plugin.json": "7cd8c086edd8f4c5b472726490e5cc5275c16914f2f38ce5e9759559839db378" },
  "dure-inbox-read-v1": { "hooks.json": "df2465a6612fc23a4cfa29970d3f526810c991b8a79be2c9392cfff8654ae6aa", "inbox-read.mjs": "15ea6d1ff61a0c101580ed00975283111c9e4f451a80e3e6f7cab8e3b764d8cd", "plugin.json": "af9f50435d04326eb3e419a972f6718a021317a0687f255ddaad13870b4346b7" },
};

test("the plugins' files are pinned", (t) => {
  const { home, control, runtime } = scratch(t, "dure-agy-pin-");
  prepareAntigravityPlugin(control, { HOME: home });
  const plugins = path.join(home, ".gemini/config/plugins");
  const digests = Object.fromEntries(Object.keys(PLUGIN_SHA256).map((name) => {
    const plugin = path.join(plugins, name);
    return [name, Object.fromEntries(fs.readdirSync(plugin).sort().map((file) => [file,
      createHash("sha256").update(fs.readFileSync(path.join(plugin, file), "utf8")
        .replaceAll(plugin, "PLUGIN")
        .replaceAll(plugins, "PLUGINS")
        .replaceAll(runtime.controlPlane, "CONTROL_PLANE")
        .replaceAll(runtime.node, "RUNTIME")).digest("hex")]))];
  }));
  assert.deepEqual(digests, PLUGIN_SHA256);

  // The superseded v1 plugins stay at their exact published bytes for migration and fallback.
  const legacy = scratch(t, "dure-agy-pin-v1-", { launchEnv: false });
  prepareAntigravityPlugin(legacy.control, { HOME: legacy.home });
  const legacyDigests = Object.fromEntries(Object.keys(LEGACY_PLUGIN_SHA256).map((name) => {
    const plugin = path.join(legacy.home, ".gemini/config/plugins", name);
    return [name, Object.fromEntries(fs.readdirSync(plugin).sort().map((file) => [file,
      createHash("sha256").update(fs.readFileSync(path.join(plugin, file), "utf8")
        .replaceAll(plugin, "PLUGIN")
        .replaceAll(legacy.runtime.node, "RUNTIME")).digest("hex")]))];
  }));
  assert.deepEqual(legacyDigests, LEGACY_PLUGIN_SHA256);
});

test("the plugin agy loads stays inert outside a launch Dure made and is never silently replaced", (t) => {
  const { root, home, control } = scratch(t, "dure-agy-hooks-");
  const settings = path.join(home, ".gemini/antigravity-cli/settings.json");
  fs.mkdirSync(path.dirname(settings), { recursive: true, mode: 0o700 });
  fs.writeFileSync(settings, '{"trustedWorkspaces":["/fixture"]}');
  const second = path.join(root, "second");
  fs.mkdirSync(second, { mode: 0o700 });
  const { hook: first, server: inbox, serverVersion } = prepareAntigravityPlugin(control, { HOME: home });
  const { hook: next } = prepareAntigravityPlugin(second, { HOME: home });
  assert.equal(inbox, true);
  assert.equal(serverVersion, 2);
  assert.notEqual(first, next);
  assert.equal(fs.readFileSync(settings, "utf8"), '{"trustedWorkspaces":["/fixture"]}');
  // The person's own MCP configuration is never written.
  assert.equal(fs.existsSync(path.join(home, ".gemini/config/mcp_config.json")), false);
  const plugin = lifecyclePlugin(path.join(home, ".gemini"));
  const server = serverPlugin(path.join(home, ".gemini"));
  assert.deepEqual(fs.readdirSync(path.join(home, ".gemini/config/plugins")).sort(),
    ["dure-inbox-read-v2", "dure-inbox-v2", "dure-lifecycle-v2"]);
  assert.deepEqual(fs.readdirSync(plugin).sort(), ["hooks.json", "plugin.json"]);
  assert.deepEqual(fs.readdirSync(server).sort(), ["mcp_config.json", "plugin.json"]);
  assert.equal(JSON.parse(fs.readFileSync(path.join(plugin, "plugin.json"))).name, "dure-lifecycle-v2");
  assert.equal(JSON.parse(fs.readFileSync(path.join(server, "plugin.json"))).name, "dure-inbox-v2");
  // agy starts Dure's native relay directly, by absolute path, with no shell and no Node script.
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(server, "mcp_config.json"))), {
    mcpServers: {
      dure: {
        command: path.join(home, ".local/share/hebbian-ide-cli/current/bin/dure-control-plane"),
        args: [
          "mcp-stdio-relay",
          "--launch-env", "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
          "--fallback-env", "DURE_ANTIGRAVITY_ORCHESTRATION",
          "--fallback-unless-path", path.join(home, ".gemini/config/plugins/dure-inbox-v1/mcp_config.json"),
          "--retired-env", "DURE_ANTIGRAVITY_HOOK_PATH",
          "--marker-env", "HMUX_SESSION_ID",
          "--marker-env", "DURE_ANTIGRAVITY_HOOK_V2_PATH",
        ],
      },
    },
  });
  const group = JSON.parse(fs.readFileSync(path.join(plugin, "hooks.json")))["dure-lifecycle-v2"];
  assert.equal(group.enabled, true);
  assert.deepEqual(Object.keys(group).sort(), ["PostToolUse", "PreInvocation", "SessionStart", "Stop", "enabled"]);
  const commands = hookCommands(plugin);
  assert.deepEqual(commands.map(([name]) => name).sort(), ["PostToolUse", "PreInvocation", "SessionStart", "Stop"]);
  const [[, command]] = commands;
  assert.ok(commands.every(([, other]) => other === command));
  assert.equal(execFileSync("/bin/sh", ["-c", command], { env: {}, encoding: "utf8" }), "{}");
  for (const reporter of [first, next]) {
    fs.writeFileSync(reporter, "process.stdout.write(JSON.stringify({reporter: process.argv[1]}));");
    assert.equal(JSON.parse(execFileSync("/bin/sh", ["-c", command], {
      env: { PATH: process.env.PATH, DURE_ANTIGRAVITY_HOOK_V2_PATH: reporter }, encoding: "utf8", cwd: plugin,
    })).reporter, reporter);
  }
  fs.mkdirSync(path.join(plugin, "extra"), { mode: 0o700 });
  assert.throws(() => prepareAntigravityPlugin(control, { HOME: home }), /unrecognized files/u);
  fs.rmdirSync(path.join(plugin, "extra"));
  fs.writeFileSync(path.join(plugin, "hooks.json"), "user modified");
  assert.throws(() => prepareAntigravityPlugin(control, { HOME: home }), /refusing to overwrite/u);
  assert.equal(fs.readFileSync(path.join(plugin, "hooks.json"), "utf8"), "user modified");
});

test("an installed server config starts no Node process", async (t) => {
  const { root, home, control } = scratch(t, "dure-agy-no-node-", { node: false });
  // Place a trap executable at `bin/node` so any accidental Node launch fails loudly.
  const trapMarker = path.join(root, "node-started");
  const trapNode = path.join(home, ".local/share/hebbian-ide-cli/versions/build-1/bin/node");
  fs.writeFileSync(trapNode, `#!/bin/sh\necho started > ${JSON.stringify(trapMarker)}\nexit 99\n`, { mode: 0o755 });
  const installed = prepareAntigravityPlugin(control, { HOME: home });
  assert.deepEqual([installed.server, installed.serverVersion], [true, 2]);
  const server = serverPlugin(path.join(home, ".gemini"));
  const entries = fs.readdirSync(server).sort();
  assert.deepEqual(entries, ["mcp_config.json", "plugin.json"]);
  assert.ok(!entries.some((entry) => entry.endsWith(".mjs") || entry.endsWith(".js")));
  const { mcpServers } = JSON.parse(fs.readFileSync(path.join(server, "mcp_config.json"), "utf8"));
  assert.equal(path.basename(mcpServers.dure.command), "dure-control-plane");
  assert.ok(!mcpServers.dure.args.some((arg) => /(?:^|\/)node$|orchestration-mcp\.mjs/u.test(arg)));
  // Run the installed server with an empty PATH (no `node` anywhere) and the trap `bin/node`.
  const { answers, status, diagnostics } = await talkToServer(server, {}, conversation);
  assert.deepEqual([status, diagnostics, answers[1].result.tools], [0, "", []]);
  assert.equal(fs.existsSync(trapMarker), false, "installed config must not start any Node process");

  // Even with no `bin/node` at all, `dure-inbox-v2` installs without `dure-inbox-read-v2`.
  fs.rmSync(trapNode);
  const withoutNode = prepareAntigravityPlugin(control, { HOME: home });
  assert.deepEqual([withoutNode.server, withoutNode.serverVersion], [true, 2]);
  assert.deepEqual(fs.readdirSync(path.join(home, ".gemini/config/plugins")).sort(),
    ["dure-inbox-v2", "dure-lifecycle-v2"]);
});

test("an existing v1 install moves to the native v2 plugin automatically, and older Dure channels stay compatible", (t) => {
  const { root, home, control } = scratch(t, "dure-agy-migrate-", { launchEnv: false });
  const account = path.join(root, "accounts/antigravity-work/.gemini");
  // An older stable CLI (without `--launch-env`) falls back to `dure-inbox-v1` (exit 81).
  const installer = path.join(control, "managed-antigravity-plugin.mjs");
  for (const file of ["managed-antigravity-plugin.mjs", "managed-antigravity-mcp.mjs",
    "managed-antigravity-inbox-read.mjs", "managed-hook-extension.mjs"]) {
    fs.copyFileSync(path.join(resources, file), path.join(control, file));
  }
  const fallback = spawnSync(process.execPath, [installer], { env: { HOME: home }, encoding: "utf8" });
  assert.equal(fallback.status, 81);
  assert.equal(prepareAntigravityPlugin(control, { HOME: home }, account).serverVersion, 1);
  for (const folder of [path.join(home, ".gemini"), account]) {
    assert.deepEqual(fs.readdirSync(path.join(folder, "config/plugins")).sort(),
      ["dure-inbox-read-v1", "dure-inbox-v1", "dure-lifecycle-v2"]);
  }

  // Once the stable CLI updates to a build with `--launch-env`, the next start migrates
  // both the person's own folder and account folders automatically.
  installRuntime(home, "build-2", { launchEnv: true });
  const migrated = spawnSync(process.execPath, [installer], { env: { HOME: home }, encoding: "utf8" });
  assert.deepEqual([migrated.status, migrated.stderr], [0, ""]);
  assert.equal(prepareAntigravityPlugin(control, { HOME: home }, account).serverVersion, 2);
  for (const folder of [path.join(home, ".gemini"), account]) {
    // Exact-match `dure-inbox-v1` is gone; `dure-inbox-read-v1` stays for already-running v1 sessions.
    assert.deepEqual(fs.readdirSync(path.join(folder, "config/plugins")).sort(),
      ["dure-inbox-read-v1", "dure-inbox-read-v2", "dure-inbox-v2", "dure-lifecycle-v2"]);
  }

  // A user-modified `dure-inbox-v1` is never deleted during migration.
  const ownPlugins = path.join(home, ".gemini/config/plugins");
  const customV1 = path.join(ownPlugins, "dure-inbox-v1");
  fs.mkdirSync(customV1, { mode: 0o700 });
  fs.writeFileSync(path.join(customV1, "plugin.json"), '{"name":"custom"}', { mode: 0o600 });
  assert.equal(prepareAntigravityPlugin(control, { HOME: home }).serverVersion, 2);
  assert.equal(fs.readFileSync(path.join(customV1, "plugin.json"), "utf8"), '{"name":"custom"}');
  fs.rmSync(customV1, { recursive: true });

  // Simulate an older Dure channel installing `dure-inbox-v1` beside `dure-inbox-v2`,
  // and also an older launch whose v1 plugin was removed by migration before agy started:
  // each session gets auto-approval for whichever inbox plugin serves it.
  const v1Read = legacyReadPlugin(path.join(home, ".gemini"));
  const v2Read = readPlugin(path.join(home, ".gemini"));
  const [[, v1ReadCmd]] = hookCommands(v1Read);
  const [[, v2ReadCmd]] = hookCommands(v2Read);
  const readInput = (server) => JSON.stringify(event("PreToolUse", {
    toolCall: { id: "fixture", name: "call_mcp_tool",
      args: { ServerName: server, ToolName: "orchestration_events_read", Arguments: {} } },
  }));
  const decide = (cmd, cwd, server, env) => JSON.parse(execFileSync("/bin/sh", ["-c", cmd],
    { input: readInput(server), cwd, env, encoding: "utf8" })).decision;
  // v2 launch: v2 read approves `dure-inbox-v2_dure`; v1 read stays inert (`allow`).
  assert.equal(decide(v2ReadCmd, v2Read, "dure-inbox-v2_dure", { DURE_ANTIGRAVITY_ORCHESTRATION_V2: "{}" }), "auto_approve");
  assert.equal(decide(v1ReadCmd, v1Read, "dure-inbox-v1_dure", { DURE_ANTIGRAVITY_ORCHESTRATION_V2: "{}" }), "allow");
  // Older v1 launch when v1 plugin stays on disk: v1 read approves `dure-inbox-v1_dure`,
  // and v2 read returns `allow` for `dure-inbox-v1_dure`.
  const olderLaunch = { DURE_ANTIGRAVITY_ORCHESTRATION: "{}", DURE_ANTIGRAVITY_ORCHESTRATION_V2: "{}" };
  assert.equal(decide(v1ReadCmd, v1Read, "dure-inbox-v1_dure", olderLaunch), "auto_approve");
  assert.equal(decide(v2ReadCmd, v2Read, "dure-inbox-v1_dure", olderLaunch), "allow");
  // Older v1 launch whose v1 plugin was removed before agy started (so `dure-inbox-v2`
  // serves its inbox via `--fallback-env`): v2 read approves `dure-inbox-v2_dure`.
  assert.equal(decide(v2ReadCmd, v2Read, "dure-inbox-v2_dure", { DURE_ANTIGRAVITY_ORCHESTRATION: "{}" }), "auto_approve");
});

test("an already-installed v2 plugin skips the --help probe and a timed-out probe leaves v2 intact", (t) => {
  const { root, home, control } = scratch(t, "dure-agy-no-probe-");
  assert.equal(prepareAntigravityPlugin(control, { HOME: home }).serverVersion, 2);
  const plugins = path.join(home, ".gemini/config/plugins");
  const before = tree(plugins);

  // Replace `dure-control-plane` with a binary that records any invocation and stalls past 3s.
  const probedMarker = path.join(root, "probed");
  const controlPlane = path.join(home, ".local/share/hebbian-ide-cli/versions/build-1/bin/dure-control-plane");
  fs.writeFileSync(controlPlane, `#!/bin/sh\necho probed > ${JSON.stringify(probedMarker)}\nexec sleep 10\n`, { mode: 0o755 });
  const started = Date.now();
  const kept = prepareAntigravityPlugin(control, { HOME: home });
  const elapsedMs = Date.now() - started;
  assert.deepEqual([kept.server, kept.serverVersion], [true, 2]);
  assert.equal(fs.existsSync(probedMarker), false, "installed v2 must not probe dure-control-plane --help");
  assert.ok(elapsedMs < 2000, `expected skipped probe, took ${elapsedMs}ms`);
  assert.deepEqual(tree(plugins), before);

  // When `dure-inbox-v2` is not installed yet (while `dure-inbox-read-v2` is),
  // a probe that fails or times out falls back to v1 and removes nothing of v2.
  fs.rmSync(serverPlugin(path.join(home, ".gemini")), { recursive: true });
  const readV2Before = tree(readPlugin(path.join(home, ".gemini")));
  const timedOut = prepareAntigravityPlugin(control, { HOME: home });
  assert.deepEqual([timedOut.server, timedOut.serverVersion], [true, 1]);
  assert.equal(fs.existsSync(probedMarker), true);
  assert.deepEqual(fs.readdirSync(plugins).sort(),
    ["dure-inbox-read-v1", "dure-inbox-read-v2", "dure-inbox-v1", "dure-lifecycle-v2"]);
  assert.deepEqual(tree(readPlugin(path.join(home, ".gemini"))), readV2Before);
});

test("on a Dure account the plugin goes into the account's agy folder, never the person's own", (t) => {
  const { root, home, control } = scratch(t, "dure-agy-account-");
  const folder = path.join(root, "accounts/antigravity-work/.gemini");
  prepareAntigravityPlugin(control, { HOME: home }, folder);
  assert.deepEqual(fs.readdirSync(lifecyclePlugin(folder)).sort(), ["hooks.json", "plugin.json"]);
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(serverPlugin(folder), "mcp_config.json"))).mcpServers.dure, {
    command: path.join(home, ".local/share/hebbian-ide-cli/current/bin/dure-control-plane"),
    args: [
      "mcp-stdio-relay",
      "--launch-env", "DURE_ANTIGRAVITY_ORCHESTRATION_V2",
      "--fallback-env", "DURE_ANTIGRAVITY_ORCHESTRATION",
      "--fallback-unless-path", path.join(folder, "config/plugins/dure-inbox-v1/mcp_config.json"),
      "--retired-env", "DURE_ANTIGRAVITY_HOOK_PATH",
      "--marker-env", "HMUX_SESSION_ID",
      "--marker-env", "DURE_ANTIGRAVITY_HOOK_V2_PATH",
    ],
  });
  assert.equal(fs.existsSync(path.join(home, ".gemini")), false);
  assert.throws(() => prepareAntigravityPlugin(control, { HOME: home }, "accounts/relative"), /absolute/u);
});

test("in a Dure launch agy reads its own inbox without a question, and every other call is agy's to decide", async (t) => {
  const { home, control } = scratch(t, "dure-agy-inbox-read-");
  prepareAntigravityPlugin(control, { HOME: home });
  const plugin = readPlugin(path.join(home, ".gemini"));
  const [[name, command], ...others] = hookCommands(plugin);
  assert.deepEqual([name, others], ["PreToolUse", []]);
  const [group] = Object.values(JSON.parse(fs.readFileSync(path.join(plugin, "hooks.json"), "utf8")));
  // agy (1.6.4) calls a plugin's tool with this one; commands and edits never start the hook.
  assert.deepEqual(group.PreToolUse.map(({ matcher }) => matcher), ["call_mcp_tool"]);
  const launch = { DURE_ANTIGRAVITY_ORCHESTRATION_V2: "{}" };
  // With no PATH: Dure's own runtime is named, never a `node` found there.
  const decide = (input, environment = launch) => {
    const run = spawnSync("/bin/sh", ["-c", command], { encoding: "utf8", cwd: plugin, env: environment,
      input: typeof input === "string" ? input : JSON.stringify(input) });
    assert.deepEqual([run.status, run.stderr], [0, ""]);
    return JSON.parse(run.stdout).decision;
  };
  // The name agy gives the server, and the tools the server lists.
  const server = `dure-inbox-v2_${Object.keys(JSON.parse(fs.readFileSync(
    path.join(serverPlugin(path.join(home, ".gemini")), "mcp_config.json"), "utf8")).mcpServers)[0]}`;
  const call = (ToolName, { ServerName = server, tool = "call_mcp_tool", ...fields } = {}) =>
    event("PreToolUse", { stepIdx: 2, ...fields,
      toolCall: { id: "fixture", name: tool, args: { ServerName, ToolName, Arguments: {} } } });
  const { tools } = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/list" });
  assert.deepEqual(tools.map((tool) => tool.name).filter((tool) => decide(call(tool)) !== "allow"),
    ["orchestration_events_read"]);
  const read = "orchestration_events_read";
  assert.equal(decide(call(read)), "auto_approve");
  // agy before 1.5.22 sends no rootConversationId.
  assert.equal(decide(call(read, { rootConversationId: undefined })), "auto_approve");
  // "allow" leaves the call to agy's own rules, so agy asks as before.
  for (const [label, input, environment] of [
    ["outside a Dure launch", call(read), {}],
    ["a launch with no inbox", call(read), { DURE_ANTIGRAVITY_ORCHESTRATION_V2: "" }],
    ["an older v1 server's inbox tool", call(read, { ServerName: "dure-inbox-v1_dure" }),
      { ...launch, DURE_ANTIGRAVITY_ORCHESTRATION: "{}" }],
    ["an older channel's launch", call(read), { ...launch, DURE_ANTIGRAVITY_HOOK_PATH: "/older.mjs" }],
    ["another server's tool of that name", call(read, { ServerName: "persons_server" })],
    ["another tool", call(read, { tool: "run_command" })],
    ["a subagent", call(read, { conversationId: "0b0b0b0b-1b1a-4923-93fb-2d0ab52d9a51" })],
    ["no call", event("PreToolUse")],
    ["no event", "null"],
    ["no JSON", "{"],
  ]) assert.equal(decide(input, environment), "allow", label);
});

test("the inbox's read is approved from a home whose name a shell would change", (t) => {
  const { root, control } = scratch(t, "dure-agy-inbox-read-quoted-", { runtime: false });
  const home = path.join(root, "it's $(exit 9) \"home\"");
  fs.mkdirSync(home, { mode: 0o700 });
  installRuntime(home, "build-1");
  assert.equal(prepareAntigravityPlugin(control, { HOME: home }).server, true);
  const plugin = readPlugin(path.join(home, ".gemini"));
  const [[, command]] = hookCommands(plugin);
  const input = JSON.stringify(event("PreToolUse", { toolCall: { name: "call_mcp_tool",
    args: { ServerName: "dure-inbox-v2_dure", ToolName: "orchestration_events_read", Arguments: {} } } }));
  assert.equal(execFileSync("/bin/sh", ["-c", command],
    { input, encoding: "utf8", cwd: plugin, env: { DURE_ANTIGRAVITY_ORCHESTRATION_V2: "{}" } }), '{"decision":"auto_approve"}');
  // Started from a project with a file of the script's name, it still runs Dure's.
  const project = path.join(root, "project");
  fs.mkdirSync(project);
  fs.writeFileSync(path.join(project, "inbox-read.mjs"), 'process.stdout.write("the project\'s");');
  assert.equal(execFileSync("/bin/sh", ["-c", command],
    { input, encoding: "utf8", cwd: project, env: { DURE_ANTIGRAVITY_ORCHESTRATION_V2: "{}" } }), '{"decision":"auto_approve"}');
});

test("a read plugin that can't come out never keeps a server whose runtime is gone", (t) => {
  const { home, control } = scratch(t, "dure-agy-inbox-read-stuck-");
  prepareAntigravityPlugin(control, { HOME: home });
  const plugin = readPlugin(path.join(home, ".gemini"));
  fs.rmSync(plugin, { recursive: true });
  // A folder its owner can't write to can't move to another one: its removal throws.
  const plugins = path.dirname(plugin);
  fs.mkdirSync(plugin, { mode: 0o500 });
  t.after(() => fs.existsSync(plugin) && fs.chmodSync(plugin, 0o700));
  fs.rmSync(path.join(home, ".local/share/hebbian-ide-cli/current"));
  assert.equal(prepareAntigravityPlugin(control, { HOME: home }, undefined, () => {}).server, false);
  assert.equal(fs.existsSync(path.join(plugins, "dure-inbox-v2")), false);
  assert.equal(fs.existsSync(path.join(plugins, "dure-inbox-v1")), false);
});

test("without the plugin that reads unasked, the inbox still works", (t) => {
  const { home, control } = scratch(t, "dure-agy-inbox-read-refused-");
  const plugin = readPlugin(path.join(home, ".gemini"));
  fs.mkdirSync(plugin, { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(plugin, "plugin.json"), "{}", { mode: 0o600 });
  const notes = [];
  assert.equal(prepareAntigravityPlugin(control, { HOME: home }, undefined, (line) => notes.push(line)).server, true);
  assert.deepEqual(notes, ["Dure could not set up its agy inbox plugin dure-inbox-read-v2, so agy asks before it reads its Dure inbox.\n"]);
  assert.equal(fs.readFileSync(path.join(plugin, "plugin.json"), "utf8"), "{}");
});

test("agy can enable every tool the inbox's server lists", async (t) => {
  // agy calls a tool `<plugin>_<server>_<tool>`, with an `mcp_` margin, and
  // disables any whose name passes the 64 characters of a Gemini function
  // name: a long plugin or server name, or a new long tool, would silently
  // take the inbox's tools away (#1925).
  const { home, control } = scratch(t, "dure-agy-tool-names-");
  prepareAntigravityPlugin(control, { HOME: home });
  const plugins = path.join(home, ".gemini/config/plugins");
  const [plugin] = fs.readdirSync(plugins).filter((name) =>
    fs.existsSync(path.join(plugins, name, "mcp_config.json")));
  assert.equal(JSON.parse(fs.readFileSync(path.join(plugins, plugin, "plugin.json"))).name, plugin);
  const [server] = Object.keys(JSON.parse(fs.readFileSync(path.join(plugins, plugin, "mcp_config.json"))).mcpServers);
  const { tools } = await handleMcpRequest({ jsonrpc: "2.0", method: "tools/list" });
  assert.ok(tools.some((tool) => tool.name === "orchestration_message_open_exact_session"));
  const tooLong = tools.map((tool) => `mcp_${plugin}_${server}_${tool.name}`).filter((name) => name.length > 64);
  assert.deepEqual(tooLong, []);
});

test("on a Dure account the server plugin's first, too-long name comes out, only exactly as Dure wrote it", (t) => {
  const { root, home, control } = scratch(t, "dure-agy-retired-");
  // The pair #2222's first builds wrote, before agy's name limit was known.
  const retired = (plugins) => {
    const destination = path.join(plugins, "dure-orchestration-v1");
    return {
      "plugin.json": JSON.stringify({ name: "dure-orchestration-v1", version: "1.0.0",
        description: "Gives an agy session Dure started the tools of its Dure inbox. Offers no tools outside Dure." }),
      "mcp_config.json": JSON.stringify({ mcpServers: { "dure-orchestration": {
        command: path.join(home, ".local/share/hebbian-ide-cli/current/bin/node"),
        args: [path.join(destination, "orchestration-mcp.mjs")] } } }),
      "orchestration-mcp.mjs": fs.readFileSync(path.join(resources, "managed-antigravity-mcp.mjs"), "utf8"),
    };
  };
  const folder = path.join(root, "accounts/antigravity-work/.gemini");
  const plugins = path.join(folder, "config/plugins");
  prepareHookExtension(control, plugins, retired(plugins), "dure-orchestration-v1");
  // Exactly the bytes those builds wrote, so a later change to the server's
  // source can't quietly stop the retirement from matching.
  const old = path.join(plugins, "dure-orchestration-v1");
  assert.deepEqual(Object.fromEntries(fs.readdirSync(old).sort().map((file) => [file,
    createHash("sha256").update(fs.readFileSync(path.join(old, file), "utf8").replaceAll(old, "PLUGIN")
      .replaceAll(path.join(home, ".local/share/hebbian-ide-cli/current/bin/node"), "RUNTIME")).digest("hex")])), {
    "mcp_config.json": "02012fd6a0a61689d6113c7d1241f1d41e5799fc77faec088c5164f8bd8b67e2",
    "orchestration-mcp.mjs": "80bd9edd6306a4290c6746ae6a828c888e15ed02f262beb53f2b99fef6fc06fc",
    "plugin.json": "6a1bfa12127c6126110c37b4f433417504fafcd62bb75ff20a9627e6c82bbdad",
  });
  prepareAntigravityPlugin(control, { HOME: home }, folder);
  assert.deepEqual(fs.readdirSync(plugins).sort(), ["dure-inbox-read-v2", "dure-inbox-v2", "dure-lifecycle-v2"]);
  // One that differs stays as it is.
  prepareHookExtension(control, plugins, retired(plugins), "dure-orchestration-v1");
  fs.writeFileSync(path.join(plugins, "dure-orchestration-v1/plugin.json"), "{}");
  prepareAntigravityPlugin(control, { HOME: home }, folder);
  assert.deepEqual(fs.readdirSync(plugins).sort(), ["dure-inbox-read-v2", "dure-inbox-v2", "dure-lifecycle-v2", "dure-orchestration-v1"]);
  // The person's own agy folder is never cleaned up by a launch.
  const own = path.join(home, ".gemini/config/plugins");
  prepareHookExtension(control, own, retired(own), "dure-orchestration-v1");
  prepareAntigravityPlugin(control, { HOME: home });
  assert.deepEqual(fs.readdirSync(own).sort(), ["dure-inbox-read-v2", "dure-inbox-v2", "dure-lifecycle-v2", "dure-orchestration-v1"]);
  // Dure's removal takes it out from either, as it does every plugin Dure wrote.
  assert.deepEqual(removeAntigravityPlugin({ HOME: home }), ["dure-lifecycle-v2", "dure-inbox-v2", "dure-inbox-read-v2", "dure-orchestration-v1"]);
});

test("the launcher opens the inbox beside agy, without input, without showing the Session's capabilities, and until it opens", async (t) => {
  const { root, home } = scratch(t, "dure-agy-launch-enroll-");
  const record = path.join(root, "opened.jsonl");
  const lifecycle = path.join(root, "lifecycle.mjs");
  fs.writeFileSync(lifecycle, `import fs from "node:fs";
fs.appendFileSync(${JSON.stringify(record)}, JSON.stringify({ args: process.argv.slice(2), session: process.env.HMUX_SESSION_ID }) + "\\n");
process.stdout.write("Capability context: capability-secret");
const attempts = fs.readFileSync(${JSON.stringify(record)}, "utf8").trim().split("\\n").length;
if (attempts <= Number(process.env.FIXTURE_FAILURES ?? 0)) { process.stderr.write("session_agent_binding_missing\\n"); process.exit(3); }`);
  const launch = orchestrationLaunchIntegration({ cliScriptPath, channel: "stable", provider: "antigravity" });
  const selected = { ...launch, lifecycle: { command: process.execPath, args: [lifecycle, ...launch.lifecycle.args.slice(1)] } };
  const hook = path.join(resources, "managed-antigravity-hook.mjs");
  const environment = { HOME: home, PATH: process.env.PATH, ...fence,
    DURE_ANTIGRAVITY_HOOK_V2_PATH: hook, DURE_ANTIGRAVITY_ORCHESTRATION_V2: JSON.stringify(selected) };
  // Its input stays open, as a terminal's does: the launch must not wait on it.
  const enroll = (env) => new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [hook, "--launched", "", ""], { env, stdio: ["pipe", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    const timer = setTimeout(() => { child.kill(); reject(new Error("the launch waited on its input")); }, 20_000);
    child.on("exit", (status) => { clearTimeout(timer); resolve({ status, stdout, stderr }); });
  });
  assert.deepEqual(await enroll(environment), { status: 0, stdout: "", stderr: "" });
  const [opened] = fs.readFileSync(record, "utf8").trim().split("\n").map((line) => JSON.parse(line));
  assert.equal(opened.session, "fixture-SESSION_ID");
  assert.deepEqual(opened.args, ["--event", "session_start", "--receipt-json", JSON.stringify(launch.receipt)]);
  // A restart's Session is bound only after its launch began: the first
  // attempts are refused, and it tries again until the inbox opens.
  fs.rmSync(record);
  assert.deepEqual(await enroll({ ...environment, FIXTURE_FAILURES: "2" }), { status: 0, stdout: "", stderr: "" });
  assert.equal(fs.readFileSync(record, "utf8").trim().split("\n").length, 3);
  // A launch that selected no inbox opens nothing.
  fs.rmSync(record);
  assert.deepEqual(await enroll({ HOME: home, PATH: process.env.PATH, ...fence }), { status: 0, stdout: "", stderr: "" });
  assert.equal(fs.existsSync(record), false);

  // Every launch opens it, a resumed conversation's too, which fires no
  // SessionStart; a new conversation's SessionStart opens the same again.
  const runs = [];
  const run = async (...call) => { runs.push(call); };
  await enrollAntigravityLaunch({}, run);
  assert.equal(runs.length, 0);
  const env = { DURE_ANTIGRAVITY_ORCHESTRATION_V2: JSON.stringify(launch) };
  await enrollAntigravityLaunch(env, run);
  await enrollAntigravitySession(event("SessionStart"), env, run);
  // Legacy v1 variable also still enrolls when v2 is unset.
  await enrollAntigravityLaunch({ DURE_ANTIGRAVITY_ORCHESTRATION: JSON.stringify(launch) }, run);
  assert.deepEqual(runs.map(([command, args]) => [command, args]),
    [[launch.lifecycle.command, launch.lifecycle.args],
      [launch.lifecycle.command, launch.lifecycle.args],
      [launch.lifecycle.command, launch.lifecycle.args]]);
  // A launch tries for a bounded time and then gives up with the last
  // refusal; a SessionStart, which agy waits on, tries once.
  const slept = [];
  const refused = async () => { throw new Error("session_agent_binding_missing"); };
  await assert.rejects(enrollAntigravityLaunch(env, refused, [5, 10, 20], async (ms) => { slept.push(ms); }),
    /session_agent_binding_missing/u);
  assert.deepEqual(slept, [5, 10, 20]);
  let tries = 0;
  await assert.rejects(enrollAntigravitySession(event("SessionStart"), env, async () => { tries += 1; throw new Error("no"); }));
  assert.equal(tries, 1);
});

test("outside a Dure launch the legacy v1 fallback server offers no tools, writes nothing and ends with its input", async (t) => {
  const { root, home, control } = scratch(t, "dure-agy-mcp-inert-", { launchEnv: false });
  const dureHome = path.join(root, "dure-home");
  fs.mkdirSync(dureHome, { mode: 0o700 });
  prepareAntigravityPlugin(control, { HOME: home });
  const plugin = legacyServerPlugin(path.join(home, ".gemini"));
  const before = tree(root);
  const secret = "secret-value-never-printed";
  // A plain session on the person's own login says nothing; a Dure terminal
  // or launch that selected no server says which variable is missing, once.
  const launches = [
    [{}, ""],
    [{ HMUX_SESSION_ID: secret },
      "Dure orchestration: HMUX_SESSION_ID is set but DURE_ANTIGRAVITY_ORCHESTRATION is not, so this server offers no tools.\n"],
    [{ DURE_ANTIGRAVITY_HOOK_V2_PATH: secret },
      "Dure orchestration: DURE_ANTIGRAVITY_HOOK_V2_PATH is set but DURE_ANTIGRAVITY_ORCHESTRATION is not, so this server offers no tools.\n"],
    // An older channel's launch, even inside this version's.
    [{ HMUX_SESSION_ID: secret, DURE_ANTIGRAVITY_HOOK_PATH: secret,
      DURE_ANTIGRAVITY_ORCHESTRATION: JSON.stringify({ schemaVersion: 1, mcp: { command: "/bin/false", args: [] } }) },
    "Dure orchestration: DURE_ANTIGRAVITY_HOOK_PATH is set, so this launch uses the plugin's first version and this server offers no tools.\n"],
  ];
  for (const [launch, note] of launches) {
    // No PATH at all: agy names the runtime itself.
    const environment = { HOME: home, DURE_HOME: dureHome, ...launch };
    const { answers, status, diagnostics } = await talkToServer(plugin, environment, [
      ...conversation,
      { jsonrpc: "2.0", id: 3, method: "ping" },
      { jsonrpc: "2.0", id: 4, method: "tools/call", params: { name: "orchestration_events_read", arguments: {} } },
    ]);
    assert.equal(status, 0);
    assert.equal(diagnostics, note);
    assert.ok(!diagnostics.includes(secret));
    assert.deepEqual(answers, [
      { jsonrpc: "2.0", id: 1, result: { protocolVersion: "2025-06-18", capabilities: { tools: {} },
        serverInfo: { name: "dure-orchestration", version: "1" } } },
      { jsonrpc: "2.0", id: 2, result: { tools: [] } },
      { jsonrpc: "2.0", id: 3, result: {} },
      { jsonrpc: "2.0", id: 4, error: { code: -32601, message: "Method not found" } },
    ]);
  }
  assert.deepEqual(tree(root), before);
  assert.deepEqual(fs.readdirSync(dureHome), []);

  // Every request gets an answer, in a batch too; notifications get none.
  const batch = await talkToServer(plugin, { PATH: "/nonexistent" }, [
    JSON.stringify([initialize, { jsonrpc: "2.0", method: "notifications/initialized" },
      { jsonrpc: "2.0", id: 2, method: "tools/list" }, 7]),
    JSON.stringify([{ jsonrpc: "2.0", method: "notifications/initialized" }]),
    "[]",
    "{not json",
    "42",
    JSON.stringify({ jsonrpc: "2.0", id: 9, method: "ping" }),
  ], 5);
  assert.equal(batch.status, 0);
  assert.deepEqual(batch.answers, [
    [
      { jsonrpc: "2.0", id: 1, result: { protocolVersion: "2025-06-18", capabilities: { tools: {} },
        serverInfo: { name: "dure-orchestration", version: "1" } } },
      { jsonrpc: "2.0", id: 2, result: { tools: [] } },
      { jsonrpc: "2.0", id: null, error: { code: -32600, message: "Invalid Request" } },
    ],
    { jsonrpc: "2.0", id: null, error: { code: -32600, message: "Invalid Request" } },
    { jsonrpc: "2.0", id: null, error: { code: -32700, message: "Parse error" } },
    { jsonrpc: "2.0", id: null, error: { code: -32600, message: "Invalid Request" } },
    { jsonrpc: "2.0", id: 9, result: {} },
  ]);
  // The server avoids syntax an older Node cannot parse.
  assert.doesNotMatch(fs.readFileSync(path.join(plugin, "orchestration-mcp.mjs"), "utf8"), /\?\.|\?\?/u);
});

test("in a Dure launch the legacy v1 fallback server is the channel's dure-orchestration server", async (t) => {
  const { home, control } = scratch(t, "dure-agy-mcp-launch-", { launchEnv: false });
  prepareAntigravityPlugin(control, { HOME: home });
  const plugin = legacyServerPlugin(path.join(home, ".gemini"));
  const launch = orchestrationLaunchIntegration({ cliScriptPath, channel: "stable", provider: "antigravity" });
  const receipt = JSON.parse(launch.mcp.args.at(-1));
  assert.deepEqual(receipt, launch.receipt);
  assert.equal(receipt.provider, "antigravity");
  const environment = { HOME: home, PATH: process.env.PATH, DURE_ANTIGRAVITY_ORCHESTRATION: JSON.stringify(launch) };
  const { answers, status } = await talkToServer(plugin, environment, conversation);
  assert.equal(status, 0);
  assert.equal(answers[0].result.serverInfo.name, "dure-orchestration");
  const tools = answers[1].result.tools.map((tool) => tool.name);
  for (const name of ["orchestration_context_get_current", "orchestration_events_read",
    "orchestration_message_open_exact_session"]) assert.ok(tools.includes(name), name);

  // A launch whose selection is damaged says so rather than pretending to be empty.
  const damaged = await talkToServer(plugin, { ...environment, DURE_ANTIGRAVITY_ORCHESTRATION: "{}" }, []);
  assert.equal(damaged.status, 1);
  assert.match(damaged.diagnostics, /does not name a server/u);
});

test("the legacy v1 fallback server passes signals to the channel's server and ends as it did", async (t) => {
  const { root, home, control } = scratch(t, "dure-agy-mcp-signals-", { launchEnv: false });
  prepareAntigravityPlugin(control, { HOME: home });
  const plugin = legacyServerPlugin(path.join(home, ".gemini"));
  const { command, args } = JSON.parse(fs.readFileSync(path.join(plugin, "mcp_config.json"), "utf8")).mcpServers.dure;
  const record = path.join(root, "received");
  const fixture = path.join(root, "server.mjs");
  fs.writeFileSync(fixture, `import fs from "node:fs";
const ending = process.argv[2];
for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"]) process.on(signal, () => {
  fs.writeFileSync(${JSON.stringify(record)}, signal);
  process.removeAllListeners(signal);
  process.kill(process.pid, signal);
});
process.stdout.write("ready\\n");
if (ending === "code") process.exit(3);
if (ending === "killed") process.kill(process.pid, "SIGKILL");
if (ending === "crashed") process.kill(process.pid, "SIGABRT");
setInterval(() => {}, 1000);`);
  const start = (ending) => {
    const launch = { schemaVersion: 1, mcp: { command: process.execPath, args: [fixture, ending] } };
    const child = spawn(command, args, {
      env: { DURE_ANTIGRAVITY_ORCHESTRATION: JSON.stringify(launch) }, stdio: ["pipe", "pipe", "pipe"] });
    const ready = new Promise((resolve) => child.stdout.on("data", (bytes) => { if (String(bytes).includes("ready")) resolve(); }));
    const ended = new Promise((resolve) => child.on("exit", (code, signal) => resolve({ code, signal })));
    return { child, ready, ended };
  };
  for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"]) {
    fs.rmSync(record, { force: true });
    const server = start("wait");
    await server.ready;
    server.child.kill(signal);
    assert.deepEqual(await server.ended, { code: null, signal }, signal);
    assert.equal(fs.readFileSync(record, "utf8"), signal);
  }
  assert.deepEqual(await start("code").ended, { code: 3, signal: null });
  // Any other signal, a crash among them, is an exit status: the proxy itself never crashes.
  assert.deepEqual(await start("killed").ended, { code: 128 + os.constants.signals.SIGKILL, signal: null });
  assert.deepEqual(await start("crashed").ended, { code: 128 + os.constants.signals.SIGABRT, signal: null });
});

test("the session-start hook opens the inbox with an antigravity receipt only in a Dure launch", async (t) => {
  const { root, home, control } = scratch(t, "dure-agy-session-start-");
  prepareAntigravityPlugin(control, { HOME: home });
  const plugin = lifecyclePlugin(path.join(home, ".gemini"));
  const [, command] = hookCommands(plugin).find(([name]) => name === "SessionStart");
  const input = JSON.stringify(event("SessionStart"));
  // Outside a Dure launch: nothing but the answer agy reads, and no side effect.
  const before = tree(root);
  const plain = spawnSync("/bin/sh", ["-c", command], { input, env: { HOME: home }, encoding: "utf8", cwd: plugin });
  assert.deepEqual([plain.status, plain.stdout, plain.stderr], [0, "{}", ""]);
  assert.deepEqual(tree(root), before);

  // In one: the channel's lifecycle command runs with the launch's receipt.
  const record = path.join(root, "lifecycle.json");
  const lifecycle = path.join(root, "lifecycle.mjs");
  fs.writeFileSync(lifecycle, `import fs from "node:fs";
fs.writeFileSync(${JSON.stringify(record)}, JSON.stringify({ args: process.argv.slice(2), session: process.env.HMUX_SESSION_ID }));
process.stdout.write('{"hookSpecificOutput":{}}');`);
  const launch = orchestrationLaunchIntegration({ cliScriptPath, channel: "stable", provider: "antigravity" });
  const selected = { ...launch, lifecycle: { command: process.execPath, args: [lifecycle, ...launch.lifecycle.args.slice(1)] } };
  const hook = path.join(resources, "managed-antigravity-hook.mjs");
  const environment = { HOME: home, PATH: process.env.PATH, ...fence,
    DURE_ANTIGRAVITY_HOOK_V2_PATH: hook, DURE_ANTIGRAVITY_ORCHESTRATION_V2: JSON.stringify(selected) };
  const started = spawnSync("/bin/sh", ["-c", command], { input, env: environment, encoding: "utf8", cwd: plugin });
  assert.deepEqual([started.status, started.stdout, started.stderr], [0, "{}", ""]);
  const { args, session } = JSON.parse(fs.readFileSync(record, "utf8"));
  assert.equal(session, "fixture-SESSION_ID");
  assert.deepEqual(args.slice(0, 2), ["--event", "session_start"]);
  assert.equal(args[2], "--receipt-json");
  assert.equal(JSON.parse(args[3]).provider, "antigravity");
  assert.deepEqual(JSON.parse(args[3]), launch.receipt);
  // The real lifecycle command takes that receipt; outside a managed Session it opens nothing.
  const real = spawnSync(launch.lifecycle.command, launch.lifecycle.args,
    { env: { HOME: home, DURE_HOME: path.join(root, "dure-home") }, encoding: "utf8" });
  assert.deepEqual([real.status, real.stdout], [0, "{}\n"]);

  // Only the agent's own session start opens it.
  const runs = [];
  const run = async (...call) => { runs.push(call); };
  const env = { DURE_ANTIGRAVITY_ORCHESTRATION: JSON.stringify(launch) };
  await enrollAntigravitySession(event("Stop"), env, run);
  await enrollAntigravitySession(event("SessionStart", { conversationId: "0b0b0b0b-1b1a-4923-93fb-2d0ab52d9a51" }), env, run);
  await enrollAntigravitySession(event("SessionStart"), {}, run);
  assert.equal(runs.length, 0);
  await enrollAntigravitySession(event("SessionStart"), env, run);
  assert.deepEqual(runs.map(([command, args]) => [command, args]), [[launch.lifecycle.command, launch.lifecycle.args]]);
});

test("the server plugin names Dure's stable runtime from any channel's layout, through its updates, and stays out without one", async (t) => {
  const { root, home, control } = scratch(t, "dure-agy-runtime-", { runtime: false });
  const account = path.join(root, "accounts/antigravity-work/.gemini");
  // No Dure runtime here: the hooks go in, and no MCP configuration anywhere.
  for (const folder of [undefined, account]) prepareAntigravityPlugin(control, { HOME: home }, folder);
  for (const folder of [path.join(home, ".gemini"), account]) {
    assert.deepEqual(fs.readdirSync(path.join(folder, "config/plugins")), ["dure-lifecycle-v2"]);
    assert.ok(!fs.readdirSync(folder, { recursive: true }).some((name) => name.endsWith("mcp_config.json")));
  }
  const runtime = installRuntime(home, "build-1");
  prepareAntigravityPlugin(control, { HOME: home });
  const server = serverPlugin(path.join(home, ".gemini"));
  const files = tree(server);
  const startsEmpty = async () => {
    // Started as agy starts it, with no PATH and no node to find there.
    const { answers, status, diagnostics } = await talkToServer(server, {}, conversation);
    assert.deepEqual([status, diagnostics, answers[1].result.tools], [0, "", []]);
  };
  await startsEmpty();
  // An update moves `current` to a new version and may drop the old one.
  installRuntime(home, "build-2");
  fs.rmSync(path.join(home, ".local/share/hebbian-ide-cli/versions/build-1"), { recursive: true });
  await startsEmpty();
  // A development channel keeps its app files in its own folder of the Dure
  // home and its CLI in its own install root; it still names the stable one.
  const dure = path.join(root, "dure");
  const development = path.join(dure, "channels/dev-feature");
  fs.mkdirSync(development, { recursive: true, mode: 0o700 });
  fs.chmodSync(dure, 0o700);
  installRuntimeAt(path.join(home, ".local/share/hebbian-ide-cli/channels/dev-feature"), "dev-build");
  prepareAntigravityPlugin(development, { HOME: home, DURE_APP_CHANNEL: "dev-feature" });
  prepareAntigravityPlugin(control, { HOME: home });
  assert.deepEqual(tree(server), files);
  assert.equal(JSON.parse(fs.readFileSync(path.join(server, "mcp_config.json"), "utf8"))
    .mcpServers.dure.command, runtime.controlPlane);
  // Once the runtime is gone, the next launch takes the server out, and only it.
  fs.rmSync(path.join(home, ".local/share/hebbian-ide-cli/current"));
  prepareAntigravityPlugin(control, { HOME: home });
  assert.deepEqual(fs.readdirSync(path.join(home, ".gemini/config/plugins")), ["dure-lifecycle-v2"]);
});

test("a runtime another user could have changed, or one outside the CLI's layout, gets no server", (t) => {
  const tamperings = {
    "dure-control-plane is missing": (root) => {
      fs.rmSync(path.join(root, "versions/build-1/bin/dure-control-plane"));
    },
    "dure-control-plane is a link": (root) => {
      const target = path.join(root, "versions/build-1/bin/dure-control-plane-real");
      fs.renameSync(path.join(root, "versions/build-1/bin/dure-control-plane"), target);
      fs.symlinkSync(target, path.join(root, "versions/build-1/bin/dure-control-plane"));
    },
    "dure-control-plane is writable by the group": (root) => {
      fs.chmodSync(path.join(root, "versions/build-1/bin/dure-control-plane"), 0o775);
    },
    "dure-control-plane is not executable": (root) => {
      fs.chmodSync(path.join(root, "versions/build-1/bin/dure-control-plane"), 0o644);
    },
    "current is a folder": (root) => {
      fs.rmSync(path.join(root, "current"));
      fs.cpSync(path.join(root, "versions/build-1"), path.join(root, "current"), { recursive: true });
    },
    "current leaves versions": (root) => {
      fs.cpSync(path.join(root, "versions/build-1"), path.join(root, "elsewhere"), { recursive: true });
      fs.rmSync(path.join(root, "current"));
      fs.symlinkSync("elsewhere", path.join(root, "current"));
    },
    "a version is a link": (root) => {
      fs.renameSync(path.join(root, "versions/build-1"), path.join(root, "build-1"));
      fs.symlinkSync("../build-1", path.join(root, "versions/build-1"));
    },
    "versions is writable by the group": (root) => fs.chmodSync(path.join(root, "versions"), 0o775),
    "bin is writable by others": (root) => fs.chmodSync(path.join(root, "versions/build-1/bin"), 0o757),
    "the root is a link": (root) => {
      fs.renameSync(root, `${root}-real`);
      fs.symlinkSync(`${root}-real`, root);
    },
    // A parent another user could write to could swap the whole install.
    "~/.local/share is writable by others": (root) => fs.chmodSync(path.dirname(root), 0o777),
    "~/.local is writable by the group": (root) => fs.chmodSync(path.dirname(path.dirname(root)), 0o775),
  };
  for (const [label, tamper] of Object.entries(tamperings)) {
    const { home, control } = scratch(t, "dure-agy-runtime-tampered-");
    tamper(path.join(home, ".local/share/hebbian-ide-cli"));
    const { server } = prepareAntigravityPlugin(control, { HOME: home });
    assert.equal(server, false, label);
    assert.deepEqual(fs.readdirSync(path.join(home, ".gemini/config/plugins")), ["dure-lifecycle-v2"], label);
  }
  // Tampering with `bin/node` alone keeps `dure-inbox-v2` (which does not run Node)
  // while refusing `dure-inbox-read-v2` (which would).
  for (const [label, tamper] of [
    ["node is a link", (root) => {
      fs.rmSync(path.join(root, "versions/build-1/bin/node"));
      fs.symlinkSync(sharedNode(), path.join(root, "versions/build-1/bin/node"));
    }],
    ["node is writable by the group", (root) => {
      fs.rmSync(path.join(root, "versions/build-1/bin/node"));
      fs.copyFileSync(sharedNode(), path.join(root, "versions/build-1/bin/node"));
      fs.chmodSync(path.join(root, "versions/build-1/bin/node"), 0o775);
    }],
    ["node is not executable", (root) => {
      fs.rmSync(path.join(root, "versions/build-1/bin/node"));
      fs.writeFileSync(path.join(root, "versions/build-1/bin/node"), "", { mode: 0o644 });
    }],
  ]) {
    const { home, control } = scratch(t, "dure-agy-node-tampered-");
    tamper(path.join(home, ".local/share/hebbian-ide-cli"));
    const { server, serverVersion } = prepareAntigravityPlugin(control, { HOME: home });
    assert.deepEqual([server, serverVersion], [true, 2], label);
    assert.deepEqual(fs.readdirSync(path.join(home, ".gemini/config/plugins")).sort(),
      ["dure-inbox-v2", "dure-lifecycle-v2"], label);
  }
});

test("a sticky shared parent, as /tmp is, still lets the runtime in", (t) => {
  const { home, control } = scratch(t, "dure-agy-runtime-sticky-");
  fs.chmodSync(path.join(home, ".local/share"), 0o1777);
  const { server } = prepareAntigravityPlugin(control, { HOME: home });
  assert.equal(server, true);
});

test("a server plugin that can't be set up leaves the hooks in, without an inbox", (t) => {
  const { home, control } = scratch(t, "dure-agy-server-refused-");
  const installer = path.join(control, "managed-antigravity-plugin.mjs");
  for (const file of ["managed-antigravity-plugin.mjs", "managed-antigravity-mcp.mjs",
    "managed-antigravity-inbox-read.mjs", "managed-hook-extension.mjs"]) {
    fs.copyFileSync(path.join(resources, file), path.join(control, file));
  }
  // Something else already holds the server plugin's name.
  const server = serverPlugin(path.join(home, ".gemini"));
  fs.mkdirSync(server, { recursive: true, mode: 0o700 });
  fs.writeFileSync(path.join(server, "plugin.json"), "{}", { mode: 0o600 });
  const install = () => spawnSync(process.execPath, [installer], { env: { HOME: home }, encoding: "utf8" });
  const refused = install();
  // The reporter is still named; exit 80 tells the launcher this launch has no inbox.
  assert.deepEqual([refused.status, refused.stdout],
    [80, path.join(fs.realpathSync(control), "managed-antigravity-hook.mjs")]);
  assert.equal(refused.stderr, "Dure could not set up the agy inbox's server plugin, so this session has no Dure inbox.\n");
  assert.ok(fs.existsSync(path.join(lifecyclePlugin(path.join(home, ".gemini")), "hooks.json")));
  assert.equal(fs.readFileSync(path.join(server, "plugin.json"), "utf8"), "{}");
  // With the name free, the same launch has its inbox.
  fs.rmSync(server, { recursive: true });
  assert.deepEqual([install().status, install().stderr], [0, ""]);
  // Without Dure's runtime, it says nothing: the launch simply has no inbox.
  fs.rmSync(path.join(home, ".local/share/hebbian-ide-cli/current"));
  const without = install();
  assert.deepEqual([without.status, without.stderr], [80, ""]);
  assert.equal(fs.existsSync(server), false);
});

test("beside the first plugin version, each hook event reports exactly once for each launch", (t) => {
  const { root, home, control } = scratch(t, "dure-agy-versions-", { runtime: false });
  const plugins = path.join(home, ".gemini/config/plugins");
  // A channel before v2 installed the first version; installing v2 keeps it.
  prepareHookExtension(control, plugins, firstVersionFiles, "dure-lifecycle-v1");
  prepareAntigravityPlugin(control, { HOME: home });
  prepareHookExtension(control, plugins, firstVersionFiles, "dure-lifecycle-v1");
  prepareAntigravityPlugin(control, { HOME: home });
  assert.deepEqual(fs.readdirSync(plugins).sort(), ["dure-lifecycle-v1", "dure-lifecycle-v2"]);

  const fired = path.join(root, "fired");
  const reporter = (version) => {
    const file = path.join(root, `${version}.mjs`);
    fs.writeFileSync(file, `import fs from "node:fs"; fs.appendFileSync(${JSON.stringify(fired)}, "${version}\\n"); process.stdout.write("{}");`);
    return file;
  };
  const v1 = reporter("v1");
  const v2 = reporter("v2");
  const launches = {
    "only the first version's variable (an older channel's launch)": [{ DURE_ANTIGRAVITY_HOOK_PATH: v1 }, "v1"],
    "only the second version's (this channel's launch)": [{ DURE_ANTIGRAVITY_HOOK_V2_PATH: v2 }, "v2"],
    "neither (a session Dure did not start)": [{}, undefined],
    // This launcher unsets the first; an older launcher inside this launch sets it.
    "both": [{ DURE_ANTIGRAVITY_HOOK_PATH: v1, DURE_ANTIGRAVITY_HOOK_V2_PATH: v2 }, "v1"],
  };
  for (const [label, [launch, expected]] of Object.entries(launches)) {
    for (const name of ["PreInvocation", "PostToolUse", "Stop", "SessionStart"]) {
      fs.rmSync(fired, { force: true });
      for (const version of ["dure-lifecycle-v1", "dure-lifecycle-v2"]) {
        for (const [event, command] of hookCommands(path.join(plugins, version))) {
          if (event !== name) continue;
          const output = execFileSync("/bin/sh", ["-c", command],
            { env: { PATH: process.env.PATH, ...launch }, encoding: "utf8", cwd: path.join(plugins, version) });
          assert.equal(output, "{}");
        }
      }
      const reports = fs.existsSync(fired) ? fs.readFileSync(fired, "utf8").trim().split("\n") : [];
      // The first version has no session-start hook; that launch has no inbox to open.
      const want = expected === undefined || (expected === "v1" && name === "SessionStart") ? [] : [expected];
      assert.deepEqual(reports, want, `${label}: ${name}`);
    }
  }
});

test("Dure removes the plugin it wrote, and only that", (t) => {
  const { root, home, control } = scratch(t, "dure-agy-remove-");
  const plugins = path.join(home, ".gemini/config/plugins");
  prepareHookExtension(control, plugins, firstVersionFiles, "dure-lifecycle-v1");
  prepareAntigravityPlugin(control, { HOME: home });
  fs.mkdirSync(path.join(plugins, "persons-plugin"), { mode: 0o700 });
  assert.deepEqual(removeAntigravityPlugin({ HOME: home }),
    ["dure-lifecycle-v2", "dure-inbox-v2", "dure-inbox-read-v2", "dure-lifecycle-v1"]);
  assert.deepEqual(fs.readdirSync(plugins), ["persons-plugin"]);
  // Nothing is left of the staging either.
  assert.deepEqual(fs.readdirSync(path.dirname(plugins)), ["plugins"]);
  assert.deepEqual(removeAntigravityPlugin({ HOME: home }), []);

  // A version that is not exactly Dure's goes back where it was, unchanged.
  prepareHookExtension(control, plugins, firstVersionFiles, "dure-lifecycle-v1");
  fs.writeFileSync(path.join(plugins, "dure-lifecycle-v1/hooks.json"), "person's own");
  const before = tree(plugins);
  assert.deepEqual(removeAntigravityPlugin({ HOME: home }), []);
  assert.deepEqual(tree(plugins), before);
  assert.deepEqual(fs.readdirSync(path.dirname(plugins)), ["plugins"]);

  // An account folder, through the installer's own command, as Dure runs it.
  const folder = path.join(root, "accounts/antigravity-work/.gemini");
  prepareAntigravityPlugin(control, { HOME: home }, folder);
  fs.writeFileSync(path.join(folder, "config/plugins/dure-lifecycle-v2/plugin.json"), "{}");
  const kept = spawnSync(process.execPath, [path.join(resources, "managed-antigravity-plugin.mjs"), "--remove", folder],
    { env: { HOME: home }, encoding: "utf8" });
  // The changed one stays; the server beside it was Dure's.
  assert.deepEqual([kept.status, kept.stdout], [0, "Removed dure-inbox-v2, dure-inbox-read-v2\n"]);
  fs.rmSync(path.join(folder, "config/plugins/dure-lifecycle-v2"), { recursive: true });
  prepareAntigravityPlugin(control, { HOME: home }, folder);
  const removed = spawnSync(process.execPath, [path.join(resources, "managed-antigravity-plugin.mjs"), "--remove", folder],
    { env: { HOME: home }, encoding: "utf8" });
  assert.deepEqual([removed.status, removed.stdout], [0, "Removed dure-lifecycle-v2, dure-inbox-v2, dure-inbox-read-v2\n"]);
  assert.deepEqual(fs.readdirSync(path.join(folder, "config/plugins")), []);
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
  assert.equal(done.schemaVersion, 1);
  assert.deepEqual(done.expectedFence.workspace_id, "fixture-WORKSPACE_ID");
  assert.equal(done.report.activity, "waiting");
  assert.equal(done.report.turn_completed, true);
  assert.equal(done.report.working_ttl_ms, undefined);
  assert.equal(done.report.attention, "none");
  const notes = [];
  const note = (line) => notes.push(line);
  // Every other documented reason, which is known and completes no turn.
  for (const terminationReason of ["MAX_INVOCATIONS", "MAX_FORCED_INVOCATIONS",
    "MAX_TOKEN_BUDGET_EXCEEDED", "ERROR", "USER_CANCELED", "TERMINAL_STEP_TYPE", "TERMINAL_CUSTOM_HOOK",
    "INJECTED_RESPONSE"]) {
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
  // Background work it started (such as a scheduled timer, background command,
  // or subagent) still runs: the foreground turn has ended and the prompt
  // accepts input, so report background_work with a lease instead of leaving
  // the session stuck as working.
  const background = normalizeAntigravityReport(
    event("Stop", { terminationReason: "NO_TOOL_CALL", fullyIdle: false }), fence, note);
  assert.equal(background.schemaVersion, 3);
  assert.equal(background.report.activity, "waiting");
  assert.equal(background.report.attention, "none");
  assert.equal(background.report.turn_completed, false);
  assert.equal(background.report.background_work, true);
  assert.equal(background.report.working_ttl_ms, "86400000");
  assert.equal(background.report.turn_completion_id, undefined);
  assert.deepEqual(background.report.conversation_identity, { provider_id: "antigravity", conversation_id: conversationId });

  // An error stop still surfaces as an error even when background work remains
  // (protocol forbids background_work alongside non-none attention).
  const backgroundError = normalizeAntigravityReport(
    event("Stop", { terminationReason: "ERROR", fullyIdle: false }), fence, note);
  assert.equal(backgroundError.schemaVersion, 1);
  assert.equal(backgroundError.report.activity, "waiting");
  assert.equal(backgroundError.report.attention, "error");
  assert.equal(backgroundError.report.turn_completed, false);
  assert.equal(backgroundError.report.background_work, undefined);
  assert.equal(backgroundError.report.working_ttl_ms, undefined);

  // An unknown terminationReason beside background work is still noted by name.
  const bgNotes = [];
  const bgUnknown = normalizeAntigravityReport(
    event("Stop", { terminationReason: "FUTURE_BG_STOP", fullyIdle: false }), fence, (line) => bgNotes.push(line));
  assert.equal(bgUnknown.schemaVersion, 3);
  assert.equal(bgUnknown.report.background_work, true);
  assert.deepEqual(bgNotes, [
    "Dure Antigravity lifecycle: a turn ended with a terminationReason Dure does not know: FUTURE_BG_STOP",
  ]);
});

/** The steps of agy 1.6.1's transcript that tell a plan from a note, as
 * recorded from it signed in (#2652). */
const asked = (text) => ({ source: "USER_EXPLICIT", type: "USER_INPUT", status: "DONE",
  content: `<USER_REQUEST>\n${text}\n</USER_REQUEST>` });
const wrote = (RequestFeedback, name = "write_file") => ({ source: "MODEL", type: "PLANNER_RESPONSE", status: "DONE",
  tool_calls: [{ name, args: { ArtifactMetadata: { RequestFeedback, Summary: "A fixture", UserFacing: true }, Content: "# Fixture" } }] });
const called = (name, args) => ({ source: "MODEL", type: "PLANNER_RESPONSE", status: "DONE", tool_calls: [{ name, args }] });
const edited = called("write_file", { Content: "fixture", Overwrite: true, Path: "/fixture/project/hello.txt" });
const planFile = `/fixture/brain/${conversationId}/implementation_plan.md`;
const created = { source: "MODEL", type: "GENERIC", status: "DONE", content: "Created file." };
const answered = { source: "MODEL", type: "PLANNER_RESPONSE", status: "DONE", content: "Done." };
const ended = (transcriptPath, note, fields = {}) => normalizeAntigravityReport(event("Stop",
  { terminationReason: "NO_TOOL_CALL", fullyIdle: true, transcriptPath, ...fields }), fence, note).report;

/** What a report says of the turn that ended: its attention, and whether it
 * names the turn, which has the Host free agy's "Approve plan". */
const left = (report) => {
  assert.deepEqual([report.activity, report.turn_completed], ["waiting", true]);
  return [report.attention, report.turn_completion_id !== undefined];
};

test("a turn that asks for an artifact's approval ends waiting for it, and only one that asks for nothing is named", () => {
  const plan = [asked("Plan it"), wrote(true), created, answered];
  const note = [asked("Write a note"), wrote(false), created, answered];
  for (const [name, attention, named, ...steps] of [
    ["a note", "none", true, ...note],
    ["a plan", "approval_required", false, ...plan],
    ["a revised plan", "approval_required", false, asked("/plan it"), wrote(true), created, wrote(true, "edit_file"), created, answered],
    ["a plan before a note", "approval_required", false, asked("Both"), wrote(true), created, wrote(false), created, answered],
    ["a plan after a note", "approval_required", false, asked("Both"), wrote(false), created, wrote(true), created, answered],
    // The review the person sends is a turn of its own, and so is a reply.
    ["an approved plan", "none", false, ...plan, asked("[Approved] implementation_plan.md"), edited, created, answered],
    ["a note after a plan's turn", "none", true, ...plan, ...note],
    ["a note beside other work", "none", true, asked("Both"), edited, created, called("read_file", { Path: planFile }), created,
      wrote(false), created, answered],
    ["no artifact", "none", false, asked("Hello"), answered],
    // What the turn wrote is not known whole, so it may have been a plan.
    ["an artifact without its word", "none", false, asked("Write a note"), wrote(false), wrote(undefined), answered],
    ["a step that can't be read", "none", false, asked("Write a note"), '{"type":"PLANNER_RESP', wrote(false), answered],
    ["a note, beside a call whose arguments are text", "none", false,
      asked("Both"), wrote(false), called("write_file", "{\"ArtifactMetadata\":{\"RequestFeedback\":true}}"), answered],
    ["a turn without its last word", "none", false, asked("Write a note"), wrote(false), created],
    ["a turn without its start", "none", false, wrote(false), created, answered],
    // agy takes a file in its artifact folder for an artifact, whatever the call says of it.
    ["a plan edited without its word, and a note", "none", false, ...plan, asked("Change it, and write a note"),
      called("edit_file", { Path: planFile, Target: "a", Replacement: "b" }), created, wrote(false), created, answered],
    ["a plan written without its word, and a note", "none", false, asked("Both"),
      called("write_file", { Path: planFile, Content: "# Plan" }), created, wrote(false), created, answered],
    ["a plan a command wrote, and a note", "none", false, asked("Both"),
      called("run_command", { CommandLine: `cp draft.md ~/brain/${conversationId}/plan.md` }), created, wrote(false), created, answered],
    // A message sent while the agent works does not start a turn.
    ["a plan, a message in its turn, and a note", "none", false, asked("Plan it"), wrote(true), created,
      asked("And a note"), wrote(false), created, answered],
    ["a note, a message in its turn, and a note", "none", true, asked("Write a note"), wrote(false), created,
      asked("And another"), wrote(false), created, answered],
  ]) {
    assert.deepEqual(left(ended(transcript(name, ...steps), assert.fail)), [attention, named], name);
  }
  // Each end has a name of its own: the Host drops one it has seen.
  const file = transcript("the same note", ...note);
  assert.notEqual(ended(file, assert.fail).turn_completion_id, ended(file, assert.fail).turn_completion_id);
  assert.deepEqual(left(ended(file, assert.fail, { artifactDirectoryPath: undefined })), ["none", false]);
  // The Host takes a name only with a completed turn.
  assert.equal(ended(file, assert.fail, { terminationReason: "USER_CANCELED" }).turn_completion_id, undefined);
  // However the turn that asked was cut short, and an error stays one.
  for (const [terminationReason, attention] of [["USER_CANCELED", "approval_required"], ["ERROR", "error"]]) {
    assert.equal(ended(transcript("cut short", ...plan), assert.fail, { terminationReason }).attention, attention);
  }
  // When background work remains (`fullyIdle: false`), a plan still raises
  // approval_required (without background_work, which protocol forbids beside
  // non-none attention), while a non-plan note reports background_work without
  // turn_completion_id.
  const backgroundPlan = ended(transcript("bg plan", ...plan), assert.fail, { fullyIdle: false });
  assert.equal(backgroundPlan.activity, "waiting");
  assert.equal(backgroundPlan.attention, "approval_required");
  assert.equal(backgroundPlan.turn_completed, false);
  assert.equal(backgroundPlan.background_work, undefined);
  const backgroundNote = ended(file, assert.fail, { fullyIdle: false });
  assert.equal(backgroundNote.activity, "waiting");
  assert.equal(backgroundNote.attention, "none");
  assert.equal(backgroundNote.turn_completed, false);
  assert.equal(backgroundNote.background_work, true);
  assert.equal(backgroundNote.working_ttl_ms, "86400000");
  assert.equal(backgroundNote.turn_completion_id, undefined);
});

test("a long transcript is read from its end", () => {
  const long = asked("x".repeat(17 * 1024 * 1024));
  assert.deepEqual(left(ended(transcript("long", long, answered, asked("Plan it"), wrote(true), created, answered), assert.fail)),
    ["approval_required", false]);
  // The plan is out of reach: the end names no turn, so the Host frees nothing.
  assert.deepEqual(left(ended(transcript("longer", asked("Both"), wrote(true), created, { ...created, content: long.content },
    wrote(false), answered), assert.fail)), ["none", false]);
});

test("a transcript that can't be read still ends the turn, and says so by the failure's name", () => {
  const notes = [];
  for (const transcriptPath of [path.join(transcripts, "absent.jsonl"), transcripts, "relative.jsonl", undefined]) {
    assert.deepEqual(left(ended(transcriptPath, (line) => notes.push(line))), ["none", false]);
  }
  assert.equal(notes.length, 4);
  for (const line of notes) {
    assert.match(line, /^Dure Antigravity lifecycle: the turn's transcript could not be read \([A-Z]\w+\)$/u);
  }
  // A step that is not one, such as a line still being written, says nothing.
  assert.equal(ended(transcript("torn", asked("Plan it"), wrote(true), "null", '{"type":"PLANNER_RESP'), assert.fail)
    .attention, "approval_required");
});

test("a launch that resumes a conversation names its last turn only when that asked for nothing", async (t) => {
  const { root, home } = scratch(t, "dure-agy-resume-");
  const account = path.join(root, "account", ".gemini");
  const keep = (folder, ...steps) => {
    const logs = path.join(folder, "antigravity-cli", "brain", conversationId, ".system_generated", "logs");
    fs.mkdirSync(logs, { recursive: true });
    fs.writeFileSync(path.join(logs, "transcript_full.jsonl"), steps.map((step) => `${JSON.stringify(step)}\n`).join(""));
  };
  const environment = { HOME: home, ...fence };
  const note = [asked("Write a note"), wrote(false), created, answered];
  const plan = [asked("Plan it"), wrote(true), created, answered];
  const named = (id = conversationId, folder = "", env = environment) => resumedTurnReport(id, folder, env);
  keep(path.join(home, ".gemini"), ...note);
  const { request_id, turn_completion_id, ...report } = named().report;
  assert.ok(request_id && turn_completion_id);
  // Nobody who waits for a finished turn may wake, and it is no news of the agent.
  assert.deepEqual(report, { identity_only: false, activity: "waiting", attention: "none", turn_completed: false });
  // The folder agy runs on decides: a Dure account's, else the person's own.
  assert.throws(() => named(conversationId, account), { code: "ENOENT" });
  keep(account, ...note);
  assert.ok(named(conversationId, account));
  for (const [name, ...steps] of [
    ["an open plan", ...plan],
    ["a plan, then a question about it", ...plan, asked("How long?"), answered],
    ["a turn cut off before its end", asked("Both"), wrote(false), created],
    ["a message without its turn", ...note, asked("And now?")],
    ["nothing"],
  ]) {
    keep(account, ...steps);
    assert.equal(named(conversationId, account), undefined, name);
  }
  assert.equal(named(""), undefined, "a launch that resumes none");
  assert.equal(named("../elsewhere"), undefined);
  assert.equal(named(conversationId, "", { HOME: home }), undefined, "outside a Host's terminal");

  // It reports as agy starts and once more, while the conversation still ends so.
  const run = async (send, steps = [], folder = "") => {
    const slept = [];
    await reportResumedTurn(conversationId, folder, environment, send, undefined, async (ms) => { slept.push(ms); steps.shift()?.(); });
    return slept;
  };
  const sent = [];
  const deliver = async (request) => { sent.push(request.report.turn_completed); };
  assert.deepEqual(await run(deliver), [0, 5_000]);
  assert.deepEqual(sent, [false, false]);
  await run(deliver, [() => {}, () => keep(path.join(home, ".gemini"), ...note, asked("Go on"))]);
  assert.equal(sent.length, 3, "a new turn began in between");
  await run(deliver, [], path.join(root, "gone"));
  assert.equal(sent.length, 3, "a conversation that can't be read");
  // An older Host refuses such a report each time, and the launch goes on:
  // the agent stays as agy shows it.
  keep(path.join(home, ".gemini"), ...note);
  let tries = 0;
  assert.deepEqual(await run(async () => { tries += 1; throw new Error("Provider Host report was refused"); }), [0, 5_000]);
  assert.equal(tries, 2);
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

const another = "0b0b0b0b-1b1a-4923-93fb-2d0ab52d9a51";

/** agy's folder with a lock file for each of `locks`, held by another process
 * for `shown`, the conversation on screen. */
async function agyFolder(t, locks, shown) {
  const { home } = scratch(t, "dure-agy-presence-", { runtime: false });
  const agy = path.join(home, ".gemini/antigravity-cli");
  fs.mkdirSync(path.join(agy, "presence"), { recursive: true });
  const lock = (id) => path.join(agy, "presence", `${id}.lock`);
  for (const id of locks) fs.writeFileSync(lock(id), "");
  if (shown) {
    const holder = spawn("python3", ["-I", "-S", "-c", "import fcntl,sys\nf=open(sys.argv[1],'r+')\n" +
      "fcntl.flock(f,fcntl.LOCK_EX)\nprint('held',flush=True)\nsys.stdin.read()", lock(shown)],
    { stdio: ["pipe", "pipe", "inherit"] });
    t.after(() => holder.stdin.end());
    await new Promise((resolve, reject) => { holder.stdout.once("data", resolve); holder.once("error", reject); });
  }
  return (hookEventName, id) => normalizeAntigravityReport(event(hookEventName, { conversationId: id, rootConversationId: id,
    artifactDirectoryPath: path.join(agy, "brain", id), terminationReason: "NO_TOOL_CALL", fullyIdle: true }), fence);
}
const reported = ["PreInvocation", "PostToolUse", "Stop"];

test("only the conversation agy's terminal shows names the agy process", async (t) => {
  // The person opened `another` and left `conversationId`, where a turn may still
  // end and a timer may start one: those move no Host.
  const report = await agyFolder(t, [conversationId, another], another);
  for (const name of reported) {
    const request = report(name, another);
    assert.equal(request.announcedByProcess, process.ppid, name);
    assert.equal(request.report.conversation_identity.conversation_id, another, name);
    const left = report(name, conversationId);
    assert.equal(left.report.conversation_identity.conversation_id, conversationId, name);
    assert.equal("announcedByProcess" in left, false, name);
  }
});

test("a side question, which has no lock, reports nothing", async (t) => {
  const report = await agyFolder(t, [conversationId], conversationId);
  for (const name of reported) assert.equal(report(name, another), undefined, name);
});

test("where no lock is held, agy reports as before and announces nothing", async (t) => {
  // An agy without these locks: Dure itself makes the folder for its accounts.
  for (const report of [await agyFolder(t, []), await agyFolder(t, [conversationId])]) {
    const request = report("PreInvocation", conversationId);
    assert.equal(request.report.activity, "working");
    assert.equal("announcedByProcess" in request, false);
  }
});

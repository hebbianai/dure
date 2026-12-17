// A real Claude Code conversation that moves between accounts reaches a ready
// prompt with nobody answering anything (#1348).
//
// Claude Code records the login a conversation began on. Resumed under another
// login it first opens "This session belongs to another account" and waits,
// when the login has that check on. Each step here starts Claude on such a
// login through Dure's own launch path: a person's account switch, a restart
// and a wake on the account it was switched to, automatic recovery from a
// usage limit, and `dure runs resume --account`. The stand-in logins are backed
// by no account
// (scripts/qa/lib/claude-login-standin.mjs).
//
// Run with run-hmux-tests.mjs, with `claude` on PATH, DURE_QA_HMUX_BIN,
// DURE_QA_HMUX_RUNTIME and DURE_QA_CONTROL_PLANE_BIN.
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { startClaudeLoginStandin } from "./lib/claude-login-standin.mjs";
import { replyClaudeMessage } from "./lib/claude-messages-reply.mjs";
import { until } from "./lib/until.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const stateRoot = fs.realpathSync(process.env.DURE_HMUX_TEST_STATE_ROOT);
const discoveryRoot = fs.realpathSync(process.env.HMUX_DISCOVERY_ROOT);
const hmux = fs.realpathSync(process.env.DURE_QA_HMUX_BIN);
const runtime = fs.realpathSync(process.env.DURE_QA_HMUX_RUNTIME);
const claude = fs.realpathSync(execFileSync("/bin/sh", ["-c", "command -v claude"], { encoding: "utf8" }).trim());

const DIALOG = "belongs to another account";
const LIMITED = "QA_LIMITED_PROMPT";
const CHANNEL = "qa-account-move";
const root = fs.mkdtempSync(path.join(stateRoot, "move-"));
const home = path.join(root, "home");
const dureHome = path.join(home, ".dure");
const channel = path.join(dureHome, "channels", CHANNEL);
const project = path.join(home, "project");
for (const directory of [project, path.join(home, ".claude"), channel, path.join(root, "bin"), path.join(root, "commands")]) {
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
}

// The Messages API: one short answer, except that the marked prompt hits bo's
// usage limit.
const requests = [];
const standin = await startClaudeLoginStandin({
  root,
  features: { tengu_serene_hammock: true },
  answer(body, login, response) {
    const last = JSON.stringify(body.messages?.findLast((message) => message.role === "user") ?? "");
    const main = body.tools?.some((tool) => tool.name === "Read") === true;
    if (main) requests.push({ login, last });
    if (main && login === "bo" && last.includes(LIMITED)) {
      const resetsAt = String(Math.floor(Date.now() / 1000) + 86_400);
      response.writeHead(429, { "content-type": "application/json",
        "anthropic-ratelimit-unified-status": "rejected", "anthropic-ratelimit-unified-reset": resetsAt,
        "anthropic-ratelimit-unified-representative-claim": "seven_day" });
      return response.end(JSON.stringify({ type: "error",
        error: { type: "rate_limit_error", message: "This request would exceed your account's rate limit." } }));
    }
    const id = `msg_${randomUUID()}`;
    const content = [{ type: "text", text: "Noted." }];
    if (body.stream) return replyClaudeMessage(response, body.model, content, "end_turn", id);
    response.writeHead(200, { "content-type": "application/json" });
    return response.end(JSON.stringify({ id, type: "message", role: "assistant", model: body.model, content,
      stop_reason: "end_turn", stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } }));
  },
});
for (const name of ["ada", "bo", "cy"]) {
  standin.signIn(path.join(dureHome, "accounts", `claude-${name}`), name, [project]);
}
fs.chmodSync(path.join(dureHome, "accounts"), 0o700);
// Ada also uses Claude outside Dure, with the same login and shared history.
// Claude run in an account's own folder would leave copies Dure refuses.
const outside = path.join(home, "outside-dure");
standin.signIn(outside, "ada", [project]);
fs.mkdirSync(path.join(home, ".claude", "projects"), { mode: 0o700 });
fs.symlinkSync(path.join(home, ".claude", "projects"), path.join(outside, "projects"));
// Accounts follow the provider default's settings; no auto mode, no offer of it.
fs.writeFileSync(path.join(home, ".claude", "settings.json"), JSON.stringify({ permissions: { disableAutoMode: "disable" } }));

// The managed hooks as the app publishes them, reporting through the runtime.
const quote = (value) => `'${value.replaceAll("'", "'\\''")}'`;
const hook = path.join(root, "managed-claude-hook.py");
fs.writeFileSync(hook, fs.readFileSync(path.join(repository, "src-tauri/resources/managed-claude-hook.py"), "utf8")
  .replace('"__DURE_HMUX_RUNTIME_EXECUTABLE__"', JSON.stringify(runtime)), { mode: 0o600 });
const settings = path.join(channel, "qa-managed-claude-settings.json");
fs.writeFileSync(settings, JSON.stringify({ hooks: Object.fromEntries(
  ["SessionStart", "UserPromptSubmit", "PreToolUse", "PermissionRequest", "Stop", "StopFailure", "Notification"].map((event) =>
    [event, [{ hooks: [{ type: "command", timeout: 4,
      command: `python3 ${quote(hook)} claude --managed-direct --terminal-events` }] }]])) }), { mode: 0o600 });
fs.writeFileSync(path.join(channel, "managed-provider-integrations-v1.json"), JSON.stringify({ schemaVersion: 1,
  channel: CHANNEL, integrations: { claude: { kind: "settings_file", path: settings } } }), { mode: 0o600 });

// The backend finds the agents' `dure` beside its own directory.
const controlPlane = path.join(root, "bin", "dure-control-plane");
fs.copyFileSync(fs.realpathSync(process.env.DURE_QA_CONTROL_PLANE_BIN), controlPlane);
fs.chmodSync(controlPlane, 0o755);
fs.writeFileSync(path.join(root, "commands", "dure"),
  `#!/bin/sh\nexec ${quote(process.execPath)} ${quote(path.join(repository, "cli/dure.mjs"))} "$@"\n`, { mode: 0o755 });

const searchPath = [path.dirname(process.execPath), path.dirname(claude), "/usr/bin", "/bin", "/usr/sbin", "/sbin"].join(":");
const environment = {
  PATH: searchPath, HOME: home, DURE_HOME: dureHome, HMUX_DISCOVERY_ROOT: discoveryRoot, SHELL: "/bin/sh",
  DURE_HMUX_TEST_STATE_ROOT: stateRoot, TERM: "xterm-256color", LANG: "en_US.UTF-8", DURE_APP_CHANNEL: CHANNEL,
  DISABLE_AUTOUPDATER: "1", CLAUDE_CODE_MAX_RETRIES: "0", PYTHONDONTWRITEBYTECODE: "1",
  DURE_CONTROL_PLANE_BIN: controlPlane, DURE_HMUX_BIN: hmux, DURE_HMUX_RUNTIME_BIN: runtime, ...standin.environment,
};
// The backend finds providers on the login shell's PATH.
fs.writeFileSync(path.join(home, ".profile"), `export PATH=${quote(searchPath)}\n`, { mode: 0o600 });
fs.writeFileSync(path.join(project, "AGENTS.md"), "Disposable QA project.\n");
for (const args of [["init", "--quiet"], ["add", "."],
  ["-c", "user.name=QA", "-c", "user.email=qa@example.test", "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "QA"]]) {
  execFileSync("git", args, { cwd: project, env: { ...withoutLocalGitOverrides(), HOME: home }, stdio: "ignore" });
}

// Claude waits for the stand-in in this process, so nothing here blocks it.
const execute = promisify(execFile);
const cli = path.join(repository, "cli/dure.mjs");
async function dure(...args) {
  const { stdout } = await execute(process.execPath, [cli, ...args, "--json"],
    { env: environment, cwd: project, timeout: 120_000, maxBuffer: 16 * 1024 * 1024 })
    .catch((error) => { throw new Error(`dure ${args.join(" ")}\n${error.stdout}${error.stderr}`); });
  return JSON.parse(stdout);
}
const hmuxJson = async (...args) => JSON.parse((await execute(hmux,
  ["--discovery-root", discoveryRoot, "--json", ...args],
  { env: environment, cwd: root, timeout: 10_000, maxBuffer: 16 * 1024 * 1024 })).stdout);

/** The Agent's selected runtime: its Session and the revision that picked it. */
async function selected(agentId) {
  const { receipt } = (await dure("runtime", "get", agentId)).result;
  const { binding, runtimeWorkspaceId } = receipt.authority.authority;
  return { sessionId: binding.sessionId, workspaceId: runtimeWorkspaceId, revision: receipt.selectionRevision };
}

/** What its Host sees there now: the agent's state, conversation and screen. */
async function observe(agentId) {
  const { sessionId, workspaceId } = await selected(agentId);
  const snapshot = await hmuxJson("session", "snapshot", sessionId, "--workspace", workspaceId);
  const screen = Buffer.from(snapshot.data, "base64").toString("utf8")
    .replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/gu, " ").replace(/\s+/gu, " ");
  const { providerConversationIdentity: identity } = await hmuxJson("session", "show", sessionId, "--workspace", workspaceId);
  return { screen, state: snapshot.agentRuntimeState, conversation: identity?.conversation_id };
}

/** Waits until the Agent's Claude rests at its prompt, unless it asks whose
 * conversation this is, and checks the conversation stayed the same one. */
async function ready(agentId, conversation, step) {
  let seen;
  await until(async () => {
    seen = await observe(agentId);
    assert.ok(!seen.screen.includes(DIALOG), `${step}: Claude asks who continues the conversation`);
    // Claude reports its session start before it draws a dialog over it, so
    // its own status says whether it rests at the prompt.
    return seen.state?.activity === "waiting" && seen.state.attention === "none" && seen.conversation &&
      ["idle", "done"].includes(seen.state.program_status?.state);
  }, `${step}: Claude did not reach its prompt`, { timeoutMs: 60_000, intervalMs: 500 })
    .catch((error) => { throw new Error(`${error.message}\n${JSON.stringify(seen?.state)}\n${seen?.screen.slice(-1500)}`); });
  assert.equal(seen.conversation, conversation, `${step}: the conversation changed`);
}

/** Sends a prompt and checks which login's request carried it. */
async function ask(agentId, prompt, login) {
  const { sessionId, workspaceId } = await selected(agentId);
  await dure("send", sessionId, "--workspace", workspaceId, prompt);
  const request = await until(() => requests.find(({ last }) => last.includes(prompt)),
    `${prompt} never reached the API`, { timeoutMs: 30_000 });
  assert.equal(request.login, login);
}

/** A conversation Ada began in Claude itself, which no Agent holds. */
async function begin() {
  const conversation = randomUUID();
  const started = execute(claude, ["-p", "--session-id", conversation, "Say hi."],
    { env: { ...environment, CLAUDE_CONFIG_DIR: outside }, cwd: project, timeout: 60_000 });
  started.child.stdin.end();
  await started;
  return conversation;
}

/** `dure runs resume` of that conversation on an account; returns the Agent. */
async function resume(conversation, login) {
  const { conversationResume: { agentId } } = await dure("runs", "resume", "--conversation", conversation, "--provider", "claude",
    "--project", "qa", "--account", `claude-${login}`, "--confirm-restart");
  agents.push(agentId);
  return agentId;
}

const passed = (step, evidence) => console.log(JSON.stringify({ step, ...evidence }));

let backendPid;
const agents = [];
try {
  // The first command starts the backend, which can answer "retry" meanwhile.
  await until(() => dure("projects", "register", "qa", "--path", project).catch((error) => {
    if (!error.message.includes('"retryable":true')) throw error;
  }), "the backend did not start", { timeoutMs: 60_000, intervalMs: 1_000 });
  backendPid = JSON.parse(fs.readFileSync(path.join(dureHome, "backend", "control-plane.json"), "utf8")).processId;
  const profiles = {};
  for (const name of ["ada", "bo", "cy"]) {
    profiles[name] = (await dure("accounts", "register", "claude", "--dir", `claude-${name}`)).profile;
  }

  const conversation = await begin();
  const agentId = await resume(conversation, "ada");
  await ready(agentId, conversation, "start on ada");
  passed("started on its own account", { login: "ada", conversation });

  await dure("runs", "switch-account", agentId, "--account", "claude-bo", "--confirm-restart");
  await ready(agentId, conversation, "switch to bo");
  await ask(agentId, "QA_AFTER_SWITCH", "bo");
  passed("switched by a person", { login: "bo" });

  // Claude still records ada as the owner, so every later launch on bo asks
  // again: a restart in place, and a wake of the runtime that restart left.
  await ready(agentId, conversation, "before restart");
  const moved = await selected(agentId);
  await dure("runs", "resume", agentId, "--confirm-restart");
  await ready(agentId, conversation, "restart on bo");
  const restarted = await selected(agentId);
  assert.notEqual(restarted.sessionId, moved.sessionId, "the restart did not replace the runtime");
  passed("restarted on the same account", { login: "bo" });
  await dure("runtime", "hibernate", agentId, "--expected-revision", String(restarted.revision));
  await dure("runs", "resume", agentId, "--confirm-restart");
  await ready(agentId, conversation, "wake on bo");
  passed("woke on the same account", { login: "bo" });

  await dure("recovery", "put", "claude", "--enabled", "true", "--expected-revision", "0", "--idempotency-key", "qa-policy",
    "--accounts", JSON.stringify(["bo", "cy"].map((name) => ({ profile: profiles[name], name }))));
  await ask(agentId, LIMITED, "bo");
  const continued = await until(() => requests.find(({ last }) => last.includes("Dure moved this conversation")),
    "recovery sent no continuation", { timeoutMs: 120_000, intervalMs: 500 })
    .catch(async (error) => { throw new Error(`${error.message}\n${JSON.stringify(await dure("recovery", "status", agentId))}`); });
  assert.equal(continued.login, "cy");
  await ready(agentId, conversation, "recovery to cy");
  passed("recovered from a limit", { login: "cy" });

  const elsewhere = await begin();
  const resumed = await resume(elsewhere, "bo");
  await ready(resumed, elsewhere, "runs resume --account bo");
  await ask(resumed, "QA_AFTER_RESUME", "bo");
  passed("resumed on a chosen account", { login: "bo" });
} finally {
  for (const agentId of agents) {
    await execute(process.execPath, [cli, "remove", agentId, "--yes"], { env: environment, cwd: project, timeout: 60_000 })
      .catch((error) => console.error(`dure remove ${agentId}: ${error.message}`));
  }
  if (backendPid) process.kill(backendPid, "SIGTERM");
  standin.close();
}

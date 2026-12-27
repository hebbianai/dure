// A real Claude Code agent's brief never sits on a process command line, and
// reaches Claude exactly once, or is reported held, whatever stands between
// the start and its prompt (#865).
//
// Each scenario starts one Claude Terminal agent with `dure run`, through
// Dure's own launch path and managed hooks, on a login the stand-in backs
// (scripts/qa/lib/claude-login-standin.mjs). While it runs, every process
// line on this computer is read for the brief's marker: that is what
// `pkill -f` and `pgrep -f` match. Where Claude stops at a first-run dialog,
// the receipt must report the brief held and nothing may reach Claude until a
// person answers the dialog in the terminal; the brief then arrives once.
//
// An account that was never signed in stops Claude at its onboarding, which
// says nothing (#4102). A start with a brief and a resume without one must both
// say that the agent waits for a sign-in, and a message must not be typed into
// that screen.
//
// Run with run-hmux-tests.mjs, with `claude` on PATH, DURE_QA_HMUX_BIN,
// DURE_QA_HMUX_RUNTIME and DURE_QA_CONTROL_PLANE_BIN. Arguments name the
// scenarios to run (default: all of them).
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { executeAtTerminal } from "./lib/at-terminal.mjs";
import { startClaudeLoginStandin } from "./lib/claude-login-standin.mjs";
import { replyClaudeMessage } from "./lib/claude-messages-reply.mjs";
import { until } from "./lib/until.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const stateRoot = fs.realpathSync(process.env.DURE_HMUX_TEST_STATE_ROOT);
const discoveryRoot = fs.realpathSync(process.env.HMUX_DISCOVERY_ROOT);
const hmux = fs.realpathSync(process.env.DURE_QA_HMUX_BIN);
const runtime = fs.realpathSync(process.env.DURE_QA_HMUX_RUNTIME);
const claude = fs.realpathSync(execFileSync("/bin/sh", ["-c", "command -v claude"], { encoding: "utf8" }).trim());

const CHANNEL = "qa-first-prompt";
const root = fs.mkdtempSync(path.join(stateRoot, "first-prompt-"));
const home = path.join(root, "home");
const dureHome = path.join(home, ".dure");
const channel = path.join(dureHome, "channels", CHANNEL);
const projects = { trusted: path.join(home, "trusted"), untrusted: path.join(home, "untrusted") };
for (const directory of [...Object.values(projects), path.join(home, ".claude"), channel,
  path.join(root, "bin"), path.join(root, "commands")]) {
  fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
}

// The Messages API: one short answer to every request. A turn is a request
// that offers Claude its tools; the turns that carry a brief are counted by
// its marker, and the refused login's turns fail at sign-in.
const turns = [];
const standin = await startClaudeLoginStandin({
  root,
  answer(body, login, response) {
    const last = JSON.stringify(body.messages?.findLast((message) => message.role === "user") ?? "");
    if (body.tools?.length) turns.push({ login, last });
    if (login === "refused") {
      response.writeHead(401, { "content-type": "application/json" });
      return response.end(JSON.stringify({ type: "error",
        error: { type: "authentication_error", message: "OAuth token has been revoked." } }));
    }
    const id = `msg_${randomUUID()}`;
    const content = [{ type: "text", text: "Noted." }];
    if (body.stream) return replyClaudeMessage(response, body.model, content, "end_turn", id);
    response.writeHead(200, { "content-type": "application/json" });
    return response.end(JSON.stringify({ id, type: "message", role: "assistant", model: body.model, content,
      stop_reason: "end_turn", stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } }));
  },
});
const accountFolder = (name) => path.join(dureHome, "accounts", `claude-${name}`);
const ACCOUNTS = ["ada", "codemode", "firstbypass", "refused"];
for (const name of ACCOUNTS) standin.signIn(accountFolder(name), name, [projects.trusted]);
fs.chmodSync(path.join(dureHome, "accounts"), 0o700);
// Code Mode is on, as a person who set its variable by hand has it. Every
// login but `codemode` answered its one-time prompt.
for (const name of ACCOUNTS.filter((account) => account !== "codemode")) {
  const file = path.join(accountFolder(name), ".claude.json");
  const state = JSON.parse(fs.readFileSync(file, "utf8"));
  fs.writeFileSync(file, JSON.stringify({ ...state, codeModeCaveatsAcceptedV1: true,
    codeModeAutoModeCaveatAcceptedV1: true }), { mode: 0o600 });
}
// The person asks before each command; Dure repeats that stored mode in its
// launch settings, so Claude does not offer to make auto mode the default
// (#925). Accounts take these settings at each start.
const personSettings = path.join(home, ".claude", "settings.json");
const writeSettings = (extra = {}) => fs.writeFileSync(personSettings,
  JSON.stringify({ permissions: { defaultMode: "default" }, ...extra }));
writeSettings();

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
  CLAUDE_CODE_EXPERIMENTAL_CODE_MODE: "1",
  DURE_CONTROL_PLANE_BIN: controlPlane, DURE_HMUX_BIN: hmux, DURE_HMUX_RUNTIME_BIN: runtime, ...standin.environment,
};
// The backend finds providers on the login shell's PATH.
fs.writeFileSync(path.join(home, ".profile"), `export PATH=${quote(searchPath)}\n`, { mode: 0o600 });
for (const project of Object.values(projects)) {
  fs.writeFileSync(path.join(project, "AGENTS.md"), "Disposable QA project.\n");
  for (const args of [["init", "--quiet"], ["add", "AGENTS.md"],
    ["-c", "user.name=QA", "-c", "user.email=qa@example.test", "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "QA"]]) {
    execFileSync("git", args, { cwd: project, env: { ...withoutLocalGitOverrides(), HOME: home }, stdio: "ignore" });
  }
}

const execute = promisify(execFile);
const cli = path.join(repository, "cli/dure.mjs");
const dure = (...args) => runDure(execute, args);
async function runDure(runs, args) {
  const { stdout } = await runs(process.execPath, [cli, ...args, "--json"],
    { env: environment, cwd: root, timeout: 180_000, maxBuffer: 16 * 1024 * 1024 })
    .catch((error) => {
      if (error.stdout?.trim().startsWith("{")) return { stdout: error.stdout };
      throw new Error(`dure ${args.join(" ")}\n${error.stdout}${error.stderr}`);
    });
  return JSON.parse(stdout);
}
const hmuxJson = async (...args) => JSON.parse((await execute(hmux,
  ["--discovery-root", discoveryRoot, "--json", ...args],
  { env: environment, cwd: root, timeout: 10_000, maxBuffer: 16 * 1024 * 1024 })).stdout);

/** Every process line that holds one of the live markers, read all along. */
const exposures = [];
const markers = new Set();
let watching = true;
const watcher = (async () => {
  while (watching) {
    const { stdout } = await execute("/bin/ps", ["-axww", "-o", "pid=,command="], { maxBuffer: 64 * 1024 * 1024 });
    for (const line of stdout.split("\n")) {
      for (const marker of markers) {
        if (!line.includes(marker) || line.includes("/bin/ps")) continue;
        exposures.push({ marker, line: line.trim().slice(0, 400) });
      }
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
})();

const FENCE_KEYS = ["workspace_id", "session_id", "runner_principal", "runner_instance", "channel_epoch",
  "host_instance_id", "terminal_epoch"];
/** What the agent's Host shows: its state and its screen. */
async function observe({ sessionId, workspaceId }) {
  const snapshot = await hmuxJson("session", "snapshot", sessionId, "--workspace", workspaceId);
  const screen = Buffer.from(snapshot.data, "base64").toString("utf8")
    .replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/gu, " ").replace(/\s+/gu, " ");
  const state = snapshot.agentRuntimeState ?? {};
  return { screen, activity: state.activity, attention: state.attention, inputReason: state.input_reason,
    startupGate: state.startup_gate, program: state.program_status?.state, source: state.source, inputPending: snapshot.controllerInputPending };
}
/** Keys a person presses in the agent's terminal, one write each. */
async function press({ sessionId, workspaceId }, ...keys) {
  const session = await hmuxJson("session", "show", sessionId, "--workspace", workspaceId);
  const fence = Object.fromEntries(FENCE_KEYS.map((key) => [key, session[key]]));
  for (const key of keys) {
    await execute(hmux, ["--discovery-root", discoveryRoot, "send-keys", "-t", sessionId, "--workspace", workspaceId,
      "--expected-fence-json", JSON.stringify(fence), key], { env: environment, cwd: root, timeout: 10_000 });
    await new Promise((resolve) => setTimeout(resolve, 600));
  }
}
const briefTurns = (marker) => turns.filter(({ last }) => last.includes(marker));

/** Starts the scenario's agent and returns its receipt and identities. */
async function start(name, { project, account, permission }) {
  const marker = `QA865-${name}-${randomUUID().slice(0, 8)}`;
  markers.add(marker);
  const brief = `Release check ${marker}. Run corepack pnpm exec vitest run src/release.test.ts and report.`;
  const briefPath = path.join(root, `brief-${name}.txt`);
  fs.writeFileSync(briefPath, brief, { mode: 0o600 });
  const started = Date.now();
  // A person starts each, so Claude asks what it asks once.
  const run = await runDure(executeAtTerminal, ["run", "--project", path.basename(project), "--runtime", "terminal",
    ...(account === "default" ? ["--provider", "claude", "--account", "default"] : ["--account", `claude-${account}`]), "--no-parent", "--name", `qa-${name}`,
    ...(permission ? ["--permission-override", permission] : []), "--prompt-file", briefPath]);
  const summary = run.summary ?? {};
  agents.push(summary.agentId);
  return { marker, started, summary, sessionId: summary.sessionId, workspaceId: summary.workspaceId,
    receipt: { startWait: run.startWait?.on, state: run.receipt?.state, recovery: run.receipt?.recovery?.kind,
      error: run.error ?? run.receipt?.recovery?.error_code, startupGate: summary.startupGate } };
}

/** A brief Claude takes at once: one turn carries it. */
async function takenAtOnce(name, options) {
  const agent = await start(name, options);
  await until(() => briefTurns(agent.marker).length > 0, `${name}: the brief never reached Claude`,
    { timeoutMs: 60_000, intervalMs: 200 })
    .catch(async (error) => {
      const seen = await observe(agent).catch((failure) => ({ screen: failure.message }));
      throw new Error(`${error.message}\n${JSON.stringify(agent.receipt)}\n${seen.screen.slice(-1500)}`);
    });
  const arrivedAfterMs = Date.now() - agent.started;
  await new Promise((resolve) => setTimeout(resolve, 3_000));
  return { ...agent.receipt, arrivedAfterMs, briefTurns: briefTurns(agent.marker).length,
    host: await observe(agent) };
}

/** A brief held behind a first-run dialog until a person answers it with
 * `keys`; `onScreen` is the dialog's text. */
async function heldBehind(name, options, onScreen, keys) {
  const agent = await start(name, options);
  const shown = await until(async () => {
    const seen = await observe(agent);
    return seen.screen.includes(onScreen) && seen;
  }, `${name}: the dialog did not show`, { timeoutMs: 30_000, intervalMs: 300 })
    .catch(async (error) => {
      const seen = await observe(agent).catch((failure) => ({ screen: failure.message }));
      throw new Error(`${error.message}\n${JSON.stringify(agent.receipt)}\n${seen.screen.slice(-1500)}`);
    });
  await new Promise((resolve) => setTimeout(resolve, 3_000));
  const whileOpen = { briefTurns: briefTurns(agent.marker).length, host: await observe(agent) };
  // The Host as the answer reaches it, for a failure's account.
  const afterAnswer = [];
  let tracing = true;
  const trace = (async () => {
    while (tracing) {
      const { screen: _screen, ...seen } = await observe(agent).catch((error) => ({ error: error.message }));
      if (JSON.stringify(seen) !== JSON.stringify(afterAnswer.at(-1)?.seen)) afterAnswer.push({ at: Date.now(), seen });
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
  })();
  await press(agent, ...keys);
  await until(() => briefTurns(agent.marker).length > 0, `${name}: the held brief never reached Claude`,
    { timeoutMs: 30_000, intervalMs: 200 })
    .catch(async (error) => {
      tracing = false;
      await trace;
      throw new Error(`${error.message}\n${JSON.stringify({ receipt: agent.receipt, whileOpen: { ...whileOpen,
        host: { ...whileOpen.host, screen: whileOpen.host.screen.slice(-400) } }, afterAnswer })}\n${(await observe(agent)).screen.slice(-800)}`);
    });
  tracing = false;
  await trace;
  await new Promise((resolve) => setTimeout(resolve, 3_000));
  return { ...agent.receipt, dialogShown: shown.screen.includes(onScreen), whileOpen,
    briefTurnsAfterAnswer: briefTurns(agent.marker).length, host: await observe(agent) };
}

/** An agent on an account never signed in: what its Host and `dure ls` say, and
 * what becomes of a message sent to it. */
async function behindSignIn(agent) {
  const host = await until(async () => {
    const seen = await observe(agent);
    return seen.startupGate === "login" && seen;
  }, "the Host never raised the sign-in", { timeoutMs: 30_000, intervalMs: 300 });
  const listed = (await dure("ls")).sessions.find(({ sessionId }) => sessionId === agent.sessionId);
  const sent = await dure("send", agent.summary.agentId, "--draft-wait", "0", "--", "are you there")
    .catch((error) => ({ ok: false, error: { message: error.message } }));
  return { host, listedGate: listed?.runtime?.agentRuntimeState?.startupGate, sent: sent.ok !== false,
    screenKept: (await observe(agent)).screen === host.screen };
}

/** Signs in as `login` at Claude's own sign-in, as a person does: Enter
 * through its screens, up to its prompt, and the code from the browser pasted. */
async function signInAt(agent, login) {
  const seen = [];
  let pasted = false;
  for (let step = 0; step < 12 && briefTurns(agent.marker).length === 0; step += 1) {
    const { screen, ...host } = await observe(agent);
    seen.push(`${JSON.stringify(host)} ${screen.slice(-120)}`);
    if (screen.includes("Paste code here") && !pasted) {
      const state = /state=([\w-]{43})/u.exec(screen.replaceAll(" ", ""))?.[1] ?? "state";
      await press(agent, `${standin.signInCode(login)}#${state}`);
      pasted = true;
    }
    if (screen.includes("for shortcuts")) break;
    await press(agent, "Enter");
    await new Promise((resolve) => setTimeout(resolve, 2_000));
  }
  if (!pasted) throw new Error(`Claude never asked for the code\n${seen.join("\n--\n")}`);
  return seen;
}

/** The provider's own ID of the conversation that carried `marker`. */
function conversationWith(configDirectory, marker) {
  const folder = path.join(configDirectory, "projects");
  const file = fs.readdirSync(folder, { recursive: true }).map(String)
    .find((name) => name.endsWith(".jsonl") && fs.readFileSync(path.join(folder, name), "utf8").includes(marker));
  return path.basename(file, ".jsonl");
}

const SCENARIOS = {
  default: () => takenAtOnce("default", { project: projects.trusted, account: "ada" }),
  accept_edits: () => takenAtOnce("accept-edits", { project: projects.trusted, account: "ada", permission: "auto_edit" }),
  untrusted_folder: () => heldBehind("untrusted", { project: projects.untrusted, account: "ada" },
    "trust this folder", ["Down", "Enter"]),
  bypass_warning: () => heldBehind("bypass-warning",
    { project: projects.trusted, account: "firstbypass", permission: "bypass_approvals" },
    "Bypass Permissions mode", ["Down", "Enter"]),
  code_mode_prompt: () => heldBehind("code-mode", { project: projects.trusted, account: "codemode" },
    "Yes, turn on Code Mode", ["Enter"]),
  // Once the person has accepted Bypass Permissions mode's warning.
  bypass: () => {
    writeSettings({ skipDangerousModePermissionPrompt: true });
    return takenAtOnce("bypass", { project: projects.trusted, account: "ada", permission: "bypass_approvals" });
  },
  // The provider's own folder, which nobody signed in.
  signed_out: async () => {
    const agent = await start("signed-out", { project: projects.trusted, account: "default" });
    return { ...agent.receipt, briefTurns: briefTurns(agent.marker).length, ...await behindSignIn(agent) };
  },
  signed_out_resume: async () => {
    const source = await start("source", { project: projects.trusted, account: "ada" });
    await until(() => briefTurns(source.marker).length > 0, "the source took no turn", { timeoutMs: 60_000, intervalMs: 200 });
    const conversation = await until(() => {
      try { return conversationWith(accountFolder("ada"), source.marker); } catch { return undefined; }
    }, "the source left no conversation", { timeoutMs: 10_000, intervalMs: 200 });
    await dure("remove", source.summary.agentId, "--yes");
    const { ok, conversationResume: resumed, startWait } = await dure("runs", "resume", "--conversation", conversation,
      "--provider", "claude", "--new-agent", "--account", "default", "--path", projects.trusted, "--confirm-restart");
    agents.push(resumed.agentId);
    return { ok, startWait, ...await behindSignIn({ summary: { agentId: resumed.agentId }, sessionId: resumed.sessionId,
      workspaceId: startWait?.workspaceId }) };
  },
  // Claude takes the brief, then ends that turn at sign-in. It asks the API
  // again with the refused login, so its transcript counts what was typed.
  login_gate: async () => {
    const agent = await start("login", { project: projects.trusted, account: "refused" });
    await new Promise((resolve) => setTimeout(resolve, 3_000));
    return { ...agent.receipt, briefTurns: briefTurns(agent.marker).length,
      typed: transcriptPrompts(accountFolder("refused"), agent.marker), host: await observe(agent) };
  },
  // Account switching is on and `ada` could take the agent. Nothing ran yet
  // that could move there, so the person sees the sign-in alone, and signing
  // in still sends the brief. It comes last, as it leaves the provider's own
  // folder signed in.
  signed_out_switching: async () => {
    const { profiles } = await dure("recovery", "get", "claude");
    const profileOf = (id) => profiles.find((profile) => JSON.stringify(profile).includes(id));
    const policy = await dure("recovery", "put", "claude", "--enabled", "true", "--expected-revision", "0", "--accounts",
      JSON.stringify([{ profile: profileOf("claude-ada"), name: "ada" }]),
      "--groups", JSON.stringify([{ name: "QA", accounts: ["claude-ada", "default"] }]));
    assert.equal(policy.policy?.enabled, true, JSON.stringify(policy));
    const agent = await start("switching", { project: projects.trusted, account: "default" });
    // What the app's row reads a switch from, through three of the backend's
    // passes over its Hosts.
    const switches = [];
    const listSwitches = async () => {
      const { signedOutSwitches } = await dure("recovery", "waits");
      switches.push(...signedOutSwitches.filter(({ agentId }) => agentId === agent.summary.agentId));
    };
    await listSwitches();
    const waiting = await behindSignIn(agent);
    for (let pass = 0; pass < 9; pass += 1) {
      await listSwitches();
      await new Promise((resolve) => setTimeout(resolve, 5_000));
    }
    const later = { startupGate: (await observe(agent)).startupGate, briefTurns: briefTurns(agent.marker).length };
    const signInScreens = await signInAt(agent, "newcomer");
    await until(() => briefTurns(agent.marker).length > 0, "the held brief never reached Claude",
      { timeoutMs: 60_000, intervalMs: 200 })
      .catch(async (error) => { throw new Error([error.message, JSON.stringify(agent.receipt),
        JSON.stringify(await observe(agent)), ...signInScreens.slice(-6)].join("\n--\n")); });
    await new Promise((resolve) => setTimeout(resolve, 3_000));
    return { ...agent.receipt, ...waiting, switches, later, briefTurnsAfterSignIn: briefTurns(agent.marker).length,
      signedInAs: briefTurns(agent.marker)[0].login };
  },
};

/** How many of Claude's recorded user prompts carry `marker`. */
function transcriptPrompts(configDirectory, marker) {
  const files = fs.readdirSync(path.join(configDirectory, "projects"), { recursive: true })
    .filter((file) => String(file).endsWith(".jsonl"));
  return files.flatMap((file) => fs.readFileSync(path.join(configDirectory, "projects", String(file)), "utf8")
    .split("\n").filter(Boolean).map((line) => JSON.parse(line)))
    .filter((record) => record.type === "user" && JSON.stringify(record.message ?? "").includes(marker)).length;
}

/** What each scenario must show; an empty list passes. */
function failures(name, result) {
  if (result.failed) return [result.failed];
  const held = result.recovery === "do_not_replay_prompt";
  const unread = [result.listedGate === "login" || `dure ls says ${result.listedGate}`,
    !result.sent || "a message was sent into the sign-in", result.screenKept || "a message changed the sign-in's screen"];
  const expected = {
    taken: () => [result.state === "succeeded" || "the Run did not succeed",
      result.briefTurns === 1 || `the brief reached Claude ${result.briefTurns} times`],
    held: () => [held || "the receipt allows sending the brief again",
      result.whileOpen.briefTurns === 0 || "the brief reached Claude while the dialog was open",
      result.briefTurnsAfterAnswer === 1 || `the brief reached Claude ${result.briefTurnsAfterAnswer} times`],
    login: () => [result.error === "agent_spawn_prompt_behind_login" || `the receipt says ${result.error}`,
      held || "the receipt allows sending the brief again",
      result.typed === 1 || `Claude recorded the brief ${result.typed} times`],
    signedOut: () => [result.startupGate === "login" || `the start's answer names ${result.startupGate}`,
      held || "the receipt allows sending the brief again", result.briefTurns === 0 || "the brief reached Claude", ...unread],
    signedOutSwitching: () => [result.startupGate === "login" || `the start's answer names ${result.startupGate}`,
      result.switches.length === 0 || `a switch shows beside the sign-in: ${JSON.stringify(result.switches)}`,
      result.later.startupGate === "login" || `the wait became ${result.later.startupGate}`,
      result.later.briefTurns === 0 || "the brief reached Claude before the sign-in",
      result.briefTurnsAfterSignIn === 1 || `the brief reached Claude ${result.briefTurnsAfterSignIn} times`,
      result.signedInAs === "newcomer" || `the brief ran as ${result.signedInAs}`, ...unread],
    signedOutResume: () => [result.ok === true || "the resume did not succeed",
      result.startWait?.on === "login" || `the resume says it waits on ${result.startWait?.on}`, ...unread],
  }[{ untrusted_folder: "held", bypass_warning: "held", code_mode_prompt: "held", login_gate: "login", signed_out: "signedOut",
    signed_out_switching: "signedOutSwitching", signed_out_resume: "signedOutResume" }[name] ?? "taken"]();
  return expected.filter((check) => check !== true);
}

let backendPid;
const agents = [];
const results = {};
try {
  await until(() => dure("projects", "register", "trusted", "--path", projects.trusted).then(() => true, (error) => {
    if (!error.message.includes('"retryable":true')) throw error;
  }), "the backend did not start", { timeoutMs: 60_000, intervalMs: 1_000 });
  await dure("projects", "register", "untrusted", "--path", projects.untrusted);
  backendPid = JSON.parse(fs.readFileSync(path.join(dureHome, "backend", "control-plane.json"), "utf8")).processId;
  for (const name of ACCOUNTS) await dure("accounts", "register", "claude", "--dir", `claude-${name}`);

  const selected = process.argv.slice(2);
  for (const name of selected.length ? selected : Object.keys(SCENARIOS)) {
    try {
      results[name] = await SCENARIOS[name]();
    } catch (error) {
      results[name] = { failed: error.message.slice(0, 3_000) };
    }
    results[name].problems = failures(name, results[name]);
    console.log(JSON.stringify({ scenario: name, ...results[name] }));
  }
} finally {
  watching = false;
  await watcher;
  for (const agentId of agents.filter(Boolean)) {
    await execute(process.execPath, [cli, "remove", agentId, "--yes"], { env: environment, cwd: root, timeout: 60_000 })
      .catch((error) => console.error(`dure remove ${agentId}: ${error.message}`));
  }
  if (backendPid) process.kill(backendPid, "SIGTERM");
  standin.close();
}
console.log(JSON.stringify({ claude: execFileSync(claude, ["--version"], { encoding: "utf8" }).trim(),
  exposures: exposures.slice(0, 20), exposureCount: exposures.length }));
assert.equal(exposures.length, 0, "a brief was on a process command line");
assert.deepEqual(Object.entries(results).filter(([, result]) => result.problems.length)
  .map(([name, result]) => [name, result.problems]), [], "a scenario failed");

// Acceptance run for an account switch (#2675): an agent with an unfinished
// task, a background job and an unread inbox message is switched to another
// account with `dure runs switch-account --when-idle`, and nobody touches it.
// It passes only on what the agent then does (switch-acceptance-verdict.mjs).
//
// Usage: node scripts/qa/account-switch-acceptance.mjs <backend bundle> [case...]
//   <backend bundle>: a Dure_backend_<version>_<os>_<arch>.tar.gz, or the
//   folder it unpacks to (the one holding dure-cli/).
//   case: claude-terminal, claude-chat, codex-terminal, codex-chat, and
//   claude-terminal-limit and claude-chat-limit, where the old account reaches
//   its usage limit as the job ends (default all).
// Reads DURE_QA_CLAUDE_BIN and DURE_QA_CODEX_BIN (default: claude and codex on
// PATH), DURE_QA_CLAUDE_CHAT_RUNTIME (a Dure home whose runtimes/claude-code
// holds the runtime the bundle pins, as `dure backend prepare` leaves it; a
// run without network needs it) and DURE_QA_OUT (where each case keeps its home and
// report; default a new temporary folder). Prints the provider versions and
// one line per case, writes them to results.json in DURE_QA_OUT, and exits 1
// unless all passed. account-switch-acceptance-container.sh runs it as the
// release check does.
//
// Each case installs the bundle in a home of its own, starts a backend and
// stand-in models there (no sign-in, nothing leaves the computer), and runs
// a manager, the agent and the agent's child on one account. Run it where
// nothing else runs as this user, such as a disposable container: Linux, or
// macOS untested.
import { execFile, spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { BackendTransportError } from "../../cli/lib/backend-transport-error.mjs";
import { normalizeBundlePermissions, restrictQaUmask } from "./lib/bundle-permissions.mjs";
import { stopDisposableRoot } from "./lib/disposable-root-processes.mjs";
import { jobCommands, messageText, taskMarks, taskPrompt } from "./lib/switch-acceptance-agent.mjs";
import { CASES } from "./lib/switch-acceptance-cases.mjs";
import { ScriptedAgent, startClaudeModel, startCodexModel } from "./lib/switch-acceptance-models.mjs";
import { verdict, verdictLine } from "./lib/switch-acceptance-verdict.mjs";
import { until } from "./lib/until.mjs";

const execute = promisify(execFile);

/** How long the job runs: longer than the first turn, shorter than the wait. */
const JOB_SECONDS = 60;
/** The switch's own --timeout. */
const SWITCH_TIMEOUT_SECONDS = 300;
/** How long a case watches after it asks for the switch, then ends by itself. */
const CASE_SECONDS = 420;
/** How long the agent's first turn waits for the switch to meet it. */
const FIRST_WAIT_SECONDS = 60;
/** How long a case still watches once the switch and the task have ended,
 * for anything delivered twice. */
const SETTLE_SECONDS = 45;
/** How often a `dure run` that failed before its receipt is tried. */
const RUN_ATTEMPTS = 4;
const FROM = "ada";
const TO = "bea";

class Stop extends Error {
  constructor(said) {
    super(said);
    this.said = said;
  }
}

/** The JSON document a command printed, also after lines of text before it. */
function jsonOf(text) {
  const start = text.search(/^\{/mu);
  try {
    return start < 0 ? null : JSON.parse(text.slice(start));
  } catch {
    return null;
  }
}

const quote = (value) => `'${String(value).replaceAll("'", "'\\''")}'`;
const writePrivate = (file, text) => fs.writeFileSync(file, text, { mode: 0o600 });

async function which(name, variable) {
  const configured = process.env[variable];
  if (configured) return fs.realpathSync(configured);
  const { stdout } = await execute("/bin/sh", ["-c", `command -v ${name}`]).catch(() => ({ stdout: "" }));
  if (!stdout.trim()) throw new Error(`${name} is not on PATH; set ${variable}`);
  return fs.realpathSync(stdout.trim());
}

/** The bundle's install folder (`dure-cli`), unpacked into `out` if needed. */
async function unpackedBundle(bundle, out) {
  let folder = path.resolve(bundle);
  if (fs.statSync(folder).isFile()) {
    folder = fs.mkdtempSync(path.join(out, "bundle-"));
    await execute("tar", ["-xzf", path.resolve(bundle), "-C", folder]);
    normalizeBundlePermissions(folder);
  }
  const install = path.join(folder, "dure-cli");
  const bin = path.join(fs.realpathSync(path.join(install, "current")), "bin");
  if (!fs.existsSync(path.join(bin, "dure.mjs"))) throw new Error(`${bundle} holds no dure-cli/current/bin/dure.mjs`);
  return bin;
}

/** The hooks Codex finds for `cwd`, as its app-server lists them. */
async function codexHooks(codex, { cwd, env }) {
  const server = spawn(codex, ["app-server"], { cwd, env, stdio: ["pipe", "pipe", "ignore"] });
  const replies = new Map();
  readline.createInterface({ input: server.stdout }).on("line", (line) => {
    try {
      const reply = JSON.parse(line);
      if (reply.id !== undefined) replies.set(reply.id, reply);
    } catch {}
  });
  const ask = (id, method, params) => {
    server.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    return until(() => replies.get(id), `codex app-server did not answer ${method}`, { timeoutMs: 30_000 });
  };
  try {
    await ask(1, "initialize", { clientInfo: { name: "qa", version: "1" }, capabilities: { experimentalApi: true } });
    server.stdin.write(`${JSON.stringify({ method: "initialized" })}\n`);
    const listed = await ask(2, "hooks/list", { cwds: [cwd] });
    if (listed.error) throw new Error(`codex hooks/list: ${JSON.stringify(listed.error)}`);
    return (listed.result?.data ?? []).flatMap((entry) => entry.hooks ?? []);
  } finally {
    server.kill();
  }
}

/** What differs between providers: how a person signs in, which accounts
 * exist, and what the agent's job and approvals are. */
const PROVIDERS = {
  claude: {
    variable: "DURE_QA_CLAUDE_BIN",
    // Claude tells the agent when its background shell ends.
    polls: 0,
    detached: false,
    permission: "auto_edit",
    async prepare({ root, home, project, agent }) {
      const model = await startClaudeModel({ root, agent });
      for (const login of [FROM, TO]) model.signIn(path.join(home, ".dure", "accounts", `claude-${login}`), login, [project]);
      model.signIn(path.join(home, ".claude"), FROM, [project]);
      // Claude reads the default login's settings beside the home folder.
      fs.renameSync(path.join(home, ".claude", ".claude.json"), path.join(home, ".claude.json"));
      writePrivate(path.join(home, ".claude", "settings.json"), JSON.stringify({ permissions: { disableAutoMode: "disable" } }));
      // The job and the inbox need no approval, as a person who set the
      // agent to work alone would allow them.
      fs.mkdirSync(path.join(project, ".claude"));
      fs.writeFileSync(path.join(project, ".claude", "settings.json"),
        JSON.stringify({ permissions: { allow: ["Bash", "mcp__dure-orchestration"] } }));
      return { environment: model.environment, close: model.close };
    },
  },
  codex: {
    variable: "DURE_QA_CODEX_BIN",
    // Codex keeps no background shell of its own: the job runs detached and
    // the agent looks again while it waits for it.
    polls: 24,
    detached: true,
    permission: "bypass_approvals",
    async prepare({ home, project, agent }) {
      const model = await startCodexModel({ agent });
      const signIn = (folder, login) => {
        fs.mkdirSync(folder, { recursive: true, mode: 0o700 });
        writePrivate(path.join(folder, "auth.json"), JSON.stringify({ auth_mode: "apikey", OPENAI_API_KEY: model.apiKey(login) }));
        writePrivate(path.join(folder, "config.toml"), [
          'model_provider = "qa"', 'model = "qa-model"', "",
          "[model_providers.qa]", 'name = "qa"', `base_url = "${model.baseUrl}"`, 'wire_api = "responses"',
          // The login's API key, from auth.json, is what tells accounts apart.
          "requires_openai_auth = true", "", `[projects.${JSON.stringify(project)}]`, 'trust_level = "trusted"', "",
        ].join("\n"));
      };
      for (const login of [FROM, TO]) signIn(path.join(home, ".dure", "accounts", `codex-${login}`), login);
      signIn(path.join(home, ".codex"), FROM);
      return { environment: {}, close: model.close };
    },
    // Codex asks once about hooks that are new, Dure's own among them; a
    // person who has used Dure here has answered. Codex keeps that answer in
    // its own settings, and Dure carries it to the account folders.
    async answerFirstRun({ home, project, environment, binary }) {
      const codexHome = path.join(home, ".codex");
      const hooks = await codexHooks(binary, { cwd: project, env: { ...environment, CODEX_HOME: codexHome } });
      const answers = hooks.filter((hook) => hook.trustStatus !== "trusted")
        .map((hook) => `\n[hooks.state.${JSON.stringify(hook.key)}]\nenabled = true\ntrusted_hash = ${JSON.stringify(hook.currentHash)}\n`);
      fs.appendFileSync(path.join(codexHome, "config.toml"), answers.join(""));
      return answers.length;
    },
  },
};

/** Runs `dure` in the case's home; resolves with its JSON, or throws a Stop
 * with what Dure said. */
function dureCommand(context) {
  return async (args, { timeout = 180_000, allowFailure = false, caller } = {}) => {
    // `caller` runs the command as that agent's own tools do.
    const env = caller ? { ...context.environment, DURE_AGENT_ID: caller } : context.environment;
    const result = await execute(path.join(context.home, ".local/bin/dure"), [...args, "--json"],
      { env, cwd: context.project, timeout, maxBuffer: 32 << 20 })
      .then(({ stdout, stderr }) => ({ code: 0, stdout, stderr }))
      .catch((error) => ({ code: error.code ?? 1, stdout: error.stdout ?? "", stderr: error.stderr ?? String(error) }));
    const json = jsonOf(result.stdout);
    context.log({ dure: args.slice(0, 3), code: result.code,
      ...(result.code === 0 ? {} : { stdout: result.stdout.slice(-3000), stderr: result.stderr.slice(-3000) }) });
    if (result.code !== 0 && !allowFailure) throw failure(args, { ...result, json });
    return { ...result, json };
  };
}

/** What Dure said when `dure args` failed, as a Stop. */
function failure(args, { code, stdout, stderr, json }) {
  const error = json?.error ?? json?.summary?.error;
  return new Stop(error ? `${error.message ?? error.detail} [${error.remoteCode ?? error.code}]`
    : stderr.trim() || stdout.trim() || `dure ${args[0]} exited ${code}`);
}

/** Sets up one case's home: the bundle installed as a person installs it,
 * the provider signed in on both accounts, a project, and the backend. */
async function prepareCase(spec, context, setup) {
  const { root, home, project } = context;
  const provider = PROVIDERS[spec.provider];
  for (const folder of [home, project, context.tools, context.tmp, path.join(home, ".dure", "accounts")]) {
    fs.mkdirSync(folder, { recursive: true, mode: 0o700 });
  }
  fs.mkdirSync(context.discovery, { mode: 0o700 });
  fs.symlinkSync(setup.binaries[spec.provider], path.join(context.tools, spec.provider));
  if (spec.provider === "claude" && spec.runtime === "chat" && setup.claudeChatRuntime) {
    // Kept as it is: the runtime refuses folders others may write to.
    await execute("cp", ["-a", path.join(setup.claudeChatRuntime, "runtimes"), path.join(home, ".dure", "runtimes")]);
  }
  const model = await provider.prepare({ root, home, project, agent: context.agent });
  context.closers.push(model.close);
  const searchPath = [path.join(home, ".local/bin"), context.tools, path.dirname(process.execPath), "/usr/local/bin", "/usr/bin", "/bin"].join(":");
  context.environment = {
    HOME: home, DURE_HOME: path.join(home, ".dure"), PATH: searchPath, SHELL: "/bin/bash", TERM: "xterm-256color",
    LANG: "C.UTF-8", TZ: "UTC", TMPDIR: context.tmp, HMUX_DISCOVERY_ROOT: context.discovery, USER: process.env.USER ?? "qa",
    DISABLE_AUTOUPDATER: "1", CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1", CLAUDE_CODE_MAX_RETRIES: "0", ...model.environment,
  };
  // The backend starts providers with the login shell's environment.
  const profile = [`export PATH=${quote(searchPath)}`, ...Object.entries(model.environment).map(([name, value]) => `export ${name}=${quote(value)}`), ""].join("\n");
  for (const file of [".profile", ".bash_profile"]) writePrivate(path.join(home, file), profile);
  fs.writeFileSync(path.join(project, "AGENTS.md"), "Disposable QA project.\n");
  for (const args of [["init", "-q"], ["add", "."], ["-c", "user.name=QA", "-c", "user.email=qa@example.test", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "QA"]]) {
    await execute("git", args, { cwd: project, env: context.environment });
  }
  await execute(path.join(setup.bin, "node"), [path.join(setup.bin, "dure.mjs"), "install", "--global", "--json"],
    { env: context.environment, cwd: home, timeout: 180_000 })
    .catch((error) => { throw new Stop(`the bundle did not install: ${error.stderr || error.stdout || error.message}`); });
  const dure = context.dure;
  if (spec.runtime === "terminal") {
    await dure(["integration", "install", "--global", "--approve-global-config", "--provider", spec.provider]);
    const answered = await provider.answerFirstRun?.({ home, project, environment: context.environment, binary: setup.binaries[spec.provider] });
    context.log({ firstRunAnswers: answered ?? 0 });
  }
  // The first command starts the backend, which answers "retry" meanwhile.
  for (let attempt = 0; ; attempt += 1) {
    const registered = await dure(["projects", "register", "qa", "--path", project], { allowFailure: true });
    if (registered.code === 0) break;
    if (attempt >= 30 || registered.json?.error?.retryable !== true) throw new Stop(registered.json?.error?.message ?? registered.stderr);
    await delay(2000);
  }
  for (const login of [FROM, TO]) await dure(["accounts", "register", spec.provider, "--dir", `${spec.provider}-${login}`]);
}

/** Starts an agent of the case's provider and runtime on the first account;
 * with `parent`, as that agent's own `dure run` does. A request that failed
 * before a receipt (exit 2) is tried again with its key, as `dure run` says;
 * exit 3 is a Run that started without a pane, which a headless case has. */
async function startAgent(spec, context, name, parent, prompt) {
  const args = ["run", "--project", "qa", "--provider", spec.provider, "--runtime", spec.runtime, "--name", name,
    "--account", `${spec.provider}-${FROM}`, "--permission-override", PROVIDERS[spec.provider].permission,
    "--idempotency-key", `qa-${name}-${randomUUID().slice(0, 8)}`,
    ...(parent ? [] : ["--no-parent"]), ...(spec.runtime === "terminal" ? ["--send-delivery", "inbox"] : []), prompt];
  let result;
  for (let attempt = 1; ; attempt += 1) {
    result = await context.dure(args, { caller: parent, allowFailure: true });
    if (result.code !== 2 || attempt === RUN_ATTEMPTS) break;
    await delay(2000);
  }
  if (result.code !== 0 && result.code !== 3) throw failure(args, result);
  const agentId = result.json?.summary?.agentId;
  if (!agentId) throw new Stop(result.json?.summary?.error?.detail ?? `dure run ${name} named no agent`);
  return agentId;
}

/** The account and manager the backend records for `agent`. */
async function recorded(context, agent) {
  const { json } = await context.dure(["runs", "show", agent], { allowFailure: true });
  context.log({ shown: agent, manager: json?.manager, managerLink: json?.managerLink, error: json?.error });
  const reference = json?.runtime?.receipt?.executionProfile?.reference_id ?? null;
  return {
    account: reference?.replace(/^[a-z]+-/u, "") ?? null,
    manager: json?.manager?.agentId ?? null,
  };
}

/** Whether `error` says no more than the CLI's own words for its code: the
 * cause stays unnamed, and no next step follows. */
function bareError(error) {
  const generic = new BackendTransportError(error.code).message;
  return typeof error.message === "string" && error.message.startsWith(generic) &&
    !error.message.slice(generic.length).includes(". ");
}

/** `dure runs switch-account --when-idle`, watched: what it printed last and
 * how it ended, while it runs. `waited` resolves when it first says it waits. */
function startSwitch(context, agent, account) {
  const started = Date.now();
  const watch = { state: "waiting", said: "", bare: false, waitedFor: null, waitedSaying: "", exit: null, seconds: 0 };
  let waits;
  watch.waited = new Promise((resolve) => { waits = resolve; });
  const child = spawn(path.join(context.home, ".local/bin/dure"), ["runs", "switch-account", agent, "--account", account,
    "--confirm-restart", "--when-idle", "--timeout", String(SWITCH_TIMEOUT_SECONDS), "--json"],
  { env: context.environment, cwd: context.project, stdio: ["ignore", "pipe", "pipe"] });
  let stdout = "";
  // With --json, every line it prints while it waits is a JSON object.
  const said = (line) => {
    const parsed = jsonOf(line);
    return parsed?.error?.message ?? parsed?.message ?? line.trim();
  };
  child.stdout.on("data", (bytes) => { stdout += bytes; });
  child.stderr.on("data", (bytes) => {
    for (const line of String(bytes).split("\n").filter((text) => text.trim())) {
      watch.said = said(line);
      const event = jsonOf(line);
      if (event?.kind === "dure.runs.switch_account.waiting") {
        Object.assign(watch, { waitedFor: event.error?.reasonCode ?? null, waitedSaying: watch.said });
        waits();
      }
      context.log({ switching: line.slice(0, 1000) });
    }
  });
  watch.ended = new Promise((resolve) => child.on("close", (code) => {
    watch.exit = code;
    watch.seconds = Math.round((Date.now() - started) / 1000);
    const result = jsonOf(stdout);
    // Stopped by the case at its time limit: still waiting, whatever it exits with.
    if (!watch.interrupted) watch.state = code === 0 && result?.ok !== false ? "switched" : code === 124 ? "timed_out" : "refused";
    const error = result?.error;
    if (error) {
      watch.said = `${error.message} [${error.remoteCode ?? error.code}]`;
      watch.bare = bareError(error);
    } else if (stdout.trim()) {
      watch.said = stdout.trim().slice(0, 600);
    }
    context.log({ switched: watch.state, exit: code, stdout: stdout.slice(0, 4000) });
    resolve();
  }));
  watch.stop = async () => {
    if (watch.exit !== null) return;
    watch.interrupted = true;
    child.kill("SIGINT");
    await watch.ended;
  };
  return watch;
}

async function runCase(spec, setup) {
  const root = fs.mkdtempSync(path.join(setup.out, `${spec.name}-`));
  const nonce = randomUUID().slice(0, 8);
  const marks = taskMarks(nonce);
  const reportFile = path.join(root, "case.jsonl");
  const context = {
    root, home: path.join(root, "home"), project: path.join(root, "home", "project"), tools: path.join(root, "tools"),
    tmp: path.join(root, "tmp"), discovery: path.join(root, "discovery"), closers: [],
    log: (entry) => fs.appendFileSync(reportFile, `${JSON.stringify({ at: new Date().toISOString(), ...entry })}\n`),
  };
  const provider = PROVIDERS[spec.provider];
  const jobResult = path.join(context.project, `.qa-job-${nonce}.out`);
  context.agent = new ScriptedAgent({ marks, polls: provider.polls, onStep: (step) => context.log({ step }),
    commands: jobCommands(marks, jobResult, { seconds: JOB_SECONDS, detached: provider.detached }),
    limit: spec.limit ? { account: FROM, after: () => fs.existsSync(jobResult) } : null });
  context.dure = dureCommand(context);
  const observation = {
    accounts: { from: FROM, to: TO }, stopped: null, switch: { state: "waiting", seconds: 0, said: "" },
    finalAccount: null, done: null, steps: [], reads: { message: 0, task: 0 }, limit: null,
    links: { managerKept: false, childKept: false },
  };
  let stage = "setup";
  const agents = [];
  let move;
  try {
    await prepareCase(spec, context, setup);
    stage = "start";
    const manager = await startAgent(spec, context, "manager", null, "QA-QUIET: you are the manager.");
    agents.push(manager);
    const worker = await startAgent(spec, context, "worker", manager, taskPrompt(marks));
    agents.push(worker);
    stage = "task";
    if (!await context.agent.step((step) => step.kind === "end first turn", 180_000)) {
      throw new Stop(`the agent never started its job; its steps: ${context.agent.steps.map((step) => step.kind).join(", ") || "none"}`);
    }
    stage = "start";
    const child = await startAgent(spec, context, "helper", worker, "QA-QUIET: you are the helper.");
    agents.push(child);
    const before = { worker: await recorded(context, worker), child: await recorded(context, child) };
    context.log({ before });
    stage = "message";
    await context.dure(["send", worker, "--track", "--from", "manager", messageText(marks)]);
    stage = "switch";
    move = startSwitch(context, worker, `${spec.provider}-${TO}`);
    // The switch's first try meets the running turn; then the turn ends.
    const met = await Promise.race([move.waited.then(() => "it waited"), move.ended.then(() => "it ended"),
      delay(FIRST_WAIT_SECONDS * 1000, `${FIRST_WAIT_SECONDS} s without a wait`, { ref: false })]);
    context.log({ turnReleased: met });
    context.agent.release();
    const deadline = Date.now() + CASE_SECONDS * 1000;
    await Promise.race([move.ended, delay(CASE_SECONDS * 1000, undefined, { ref: false })]);
    await context.agent.step((step) => step.kind === "finish", Math.max(0, deadline - Date.now()));
    await move.stop();
    // Anything delivered twice arrives now, with the agent idle on its account.
    await delay(SETTLE_SECONDS * 1000);
    const after = { worker: await recorded(context, worker), child: await recorded(context, child) };
    context.log({ after });
    observation.finalAccount = after.worker.account;
    observation.links = {
      managerKept: after.worker.manager === manager && before.worker.manager === manager, manager: after.worker.manager,
      childKept: after.child.manager === worker && before.child.manager === worker, childManager: after.child.manager,
    };
  } catch (error) {
    if (!(error instanceof Stop)) context.log({ error: String(error?.stack ?? error) });
    observation.stopped = { stage, said: error.said ?? String(error?.message ?? error) };
  } finally {
    await move?.stop();
    if (move) {
      const { state, seconds, said, bare, waitedFor, waitedSaying } = move;
      observation.switch = { state, seconds, said, bare, waitedFor, waitedSaying };
    }
    // What the agent did by now; stopping its agents below may wake it again.
    observation.steps = [...context.agent.steps];
    if (spec.limit) observation.limit = { hits: observation.steps.filter((step) => step.kind === "limit").length };
    const done = observation.steps.find((step) => step.kind === "finish");
    observation.done = done ? { account: done.account } : null;
    for (const step of observation.steps) {
      observation.reads.message = Math.max(observation.reads.message, step.reads.message);
      observation.reads.task = Math.max(observation.reads.task, step.reads.task);
    }
    for (const agent of agents.reverse()) await context.dure?.(["stop", agent, "--yes"], { allowFailure: true, timeout: 60_000 });
    await stopDisposableRoot({ root, dureHome: path.join(context.home, ".dure"),
      marks: [`HOME=${context.home}`, `HMUX_DISCOVERY_ROOT=${context.discovery}`] });
    for (const close of context.closers) close();
  }
  const result = verdict(observation);
  context.log({ observation, result });
  return { name: spec.name, root, result };
}

/** What `binary --version` says, on one line. */
async function providerVersion(binary) {
  const { stdout } = await execute(binary, ["--version"], { timeout: 30_000 }).catch(() => ({ stdout: "" }));
  return stdout.trim().split("\n")[0] || "unknown";
}

async function main() {
  restrictQaUmask();
  const [bundle, ...names] = process.argv.slice(2);
  if (!bundle) throw new Error("usage: node scripts/qa/account-switch-acceptance.mjs <backend bundle> [case...]");
  const cases = names.length > 0 ? names.map((name) => CASES.find((spec) => spec.name === name) ?? (() => {
    throw new Error(`unknown case ${name}; cases: ${CASES.map((spec) => spec.name).join(", ")}`);
  })()) : CASES;
  const out = process.env.DURE_QA_OUT ? path.resolve(process.env.DURE_QA_OUT) : fs.mkdtempSync(path.join(os.tmpdir(), "dure-switch-acceptance-"));
  fs.mkdirSync(out, { recursive: true });
  const binaries = {};
  for (const provider of new Set(cases.map((spec) => spec.provider))) {
    binaries[provider] = await which(provider, PROVIDERS[provider].variable);
  }
  const setup = {
    out, binaries, bin: await unpackedBundle(bundle, out),
    claudeChatRuntime: process.env.DURE_QA_CLAUDE_CHAT_RUNTIME ? path.resolve(process.env.DURE_QA_CLAUDE_CHAT_RUNTIME) : null,
  };
  const dure = path.basename(path.dirname(setup.bin));
  const providers = Object.fromEntries(await Promise.all(Object.entries(binaries).map(async ([provider, binary]) =>
    [provider, await providerVersion(binary)])));
  const versions = Object.entries(providers).map(([provider, version]) => `${provider} ${version}`).join(", ");
  console.log(`Account switch acceptance: ${dure} with ${versions}, records in ${out}`);
  const results = await Promise.all(cases.map((spec) => runCase(spec, setup)));
  for (const { name, result } of results) console.log(verdictLine(name, result));
  fs.writeFileSync(path.join(out, "results.json"), `${JSON.stringify({ schemaVersion: 1, dure, providers,
    cases: results.map(({ name, result }) => ({ name, ...result })) }, null, 2)}\n`);
  // A detached job may still run; it ends by itself and keeps nothing open here.
  process.exit(results.every(({ result }) => result.outcome === "passed") ? 0 : 1);
}

await main();

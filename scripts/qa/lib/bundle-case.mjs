// A person's home for one QA case, set up from a backend bundle: the bundle
// installed as a person installs it, a provider signed in to stand-in logins on
// two accounts, a project, and the backend; and how its agents start and all of
// it stops. The account-switch acceptance run and the Chat restart smoke use it.
// Each case has a home of its own, and nothing it runs leaves the computer.
import { execFile, spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import readline from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { normalizeBundlePermissions } from "./bundle-permissions.mjs";
import { stopDisposableRoot } from "./disposable-root-processes.mjs";
import { startClaudeModel, startCodexModel } from "./switch-acceptance-models.mjs";
import { until } from "./until.mjs";

export const execute = promisify(execFile);

/** How often a `dure run` that failed before its receipt is tried. */
const RUN_ATTEMPTS = 4;
/** The two accounts each provider is signed in on; agents start on the first. */
export const FROM = "ada";
export const TO = "bea";

/** An end the run reports as it is, with what Dure said. */
export class Stop extends Error {
  constructor(said) {
    super(said);
    this.said = said;
  }
}

/** The JSON document a command printed, also after lines of text before it. */
export function jsonOf(text) {
  const start = text.search(/^\{/mu);
  try {
    return start < 0 ? null : JSON.parse(text.slice(start));
  } catch {
    return null;
  }
}

const quote = (value) => `'${String(value).replaceAll("'", "'\\''")}'`;
const writePrivate = (file, text) => fs.writeFileSync(file, text, { mode: 0o600 });

export async function which(name, variable) {
  const configured = process.env[variable];
  if (configured) return fs.realpathSync(configured);
  const { stdout } = await execute("/bin/sh", ["-c", `command -v ${name}`]).catch(() => ({ stdout: "" }));
  if (!stdout.trim()) throw new Error(`${name} is not on PATH; set ${variable}`);
  return fs.realpathSync(stdout.trim());
}

/** The bundle's install folder (`dure-cli`), unpacked into `out` if needed. */
export async function unpackedBundle(bundle, out) {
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
export const PROVIDERS = {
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
export function dureCommand(context) {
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
export async function prepareCase(spec, context, setup) {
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
export async function startAgent(spec, context, name, parent, prompt) {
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

/** One case's folders under `out` and its log. Its `agent`, which the stand-in
 * models ask for each step, is the caller's to set. */
export function caseContext(out, name) {
  const root = fs.mkdtempSync(path.join(out, `${name}-`));
  const reportFile = path.join(root, "case.jsonl");
  const context = {
    root, home: path.join(root, "home"), project: path.join(root, "home", "project"), tools: path.join(root, "tools"),
    tmp: path.join(root, "tmp"), discovery: path.join(root, "discovery"), closers: [],
    log: (entry) => fs.appendFileSync(reportFile, `${JSON.stringify({ at: new Date().toISOString(), ...entry })}\n`),
  };
  context.marks = [`HOME=${context.home}`, `HMUX_DISCOVERY_ROOT=${context.discovery}`];
  context.dure = dureCommand(context);
  return context;
}

/** Stops the case's `agents`, newest first, and everything its home started. */
export async function stopCase(context, agents) {
  for (const agent of [...agents].reverse()) await context.dure(["remove", agent, "--yes"], { allowFailure: true, timeout: 60_000 });
  await stopDisposableRoot({ root: context.root, dureHome: path.join(context.home, ".dure"), marks: context.marks });
  for (const close of context.closers) close();
}

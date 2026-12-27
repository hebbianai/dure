import { execFile, execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { withoutLocalGitOverrides } from "../../lib/git-environment.mjs";
import { executeAtTerminal } from "./at-terminal.mjs";
import { startClaudeLoginStandin } from "./claude-login-standin.mjs";
import { replyClaudeMessage } from "./claude-messages-reply.mjs";
import { until } from "./until.mjs";

const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const quote = (value) => `'${value.replaceAll("'", "'\\''")}'`;

/** Real Claude Code agents in Dure's Terminals, started through Dure's own
 * launch path and managed hooks, in a disposable home under the Hmux test
 * guardian. `logins` name stand-in accounts; the first also uses Claude
 * outside Dure, with shared history. `projects` are Git folders in the home,
 * registered under their own names once `start` resolves.
 *
 * Each main request of a conversation is kept in `requests`, with whether
 * Claude was in Code Mode; `answer` may take
 * one by returning true, and every other request gets one short answer. */
export async function claudeTerminalAgents({ name, logins, projects, features, answer = () => false }) {
  const stateRoot = fs.realpathSync(process.env.DURE_HMUX_TEST_STATE_ROOT);
  const discoveryRoot = fs.realpathSync(process.env.HMUX_DISCOVERY_ROOT);
  const hmux = fs.realpathSync(process.env.DURE_QA_HMUX_BIN);
  const runtime = fs.realpathSync(process.env.DURE_QA_HMUX_RUNTIME);
  const claude = fs.realpathSync(execFileSync("/bin/sh", ["-c", "command -v claude"], { encoding: "utf8" }).trim());

  const CHANNEL = `qa-${name}`;
  const root = fs.mkdtempSync(path.join(stateRoot, "move-"));
  const home = path.join(root, "home");
  const dureHome = path.join(home, ".dure");
  const channel = path.join(dureHome, "channels", CHANNEL);
  const folders = Object.fromEntries(projects.map((project) => [project, path.join(home, project)]));
  const [project] = Object.values(folders);
  for (const directory of [...Object.values(folders), path.join(home, ".claude"), channel, path.join(root, "bin"),
    path.join(root, "commands")]) {
    fs.mkdirSync(directory, { recursive: true, mode: 0o700 });
  }

  const requests = [];
  const standin = await startClaudeLoginStandin({
    root,
    features,
    answer(body, login, response) {
      const last = JSON.stringify(body.messages?.findLast((message) => message.role === "user") ?? "");
      const tools = body.tools?.map((tool) => tool.name) ?? [];
      // In Code Mode Claude has one tool, which runs its code.
      const codeMode = tools.includes("REPL");
      const main = codeMode || tools.includes("Read");
      if (main) requests.push({ login, last, codeMode });
      const reply = () => {
        const id = `msg_${randomUUID()}`;
        const content = [{ type: "text", text: "Noted." }];
        if (body.stream) return replyClaudeMessage(response, body.model, content, "end_turn", id);
        response.writeHead(200, { "content-type": "application/json" });
        return response.end(JSON.stringify({ id, type: "message", role: "assistant", model: body.model, content,
          stop_reason: "end_turn", stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } }));
      };
      return (main && answer({ login, last, response, reply })) || reply();
    },
  });
  const account = (login) => path.join(dureHome, "accounts", `claude-${login}`);
  for (const login of logins) standin.signIn(account(login), login, Object.values(folders));
  fs.chmodSync(path.join(dureHome, "accounts"), 0o700);
  // The first login also uses Claude outside Dure, with shared history. Claude
  // run in an account's own folder would leave copies Dure refuses.
  const outside = path.join(home, "outside-dure");
  standin.signIn(outside, logins[0], Object.values(folders));
  fs.mkdirSync(path.join(home, ".claude", "projects"), { mode: 0o700 });
  fs.symlinkSync(path.join(home, ".claude", "projects"), path.join(outside, "projects"));
  // Accounts follow the provider default's settings; no auto mode, no offer of it.
  fs.writeFileSync(path.join(home, ".claude", "settings.json"), JSON.stringify({ permissions: { disableAutoMode: "disable" } }));

  // The managed hooks as the app publishes them, reporting through the runtime.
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
  for (const folder of Object.values(folders)) {
    fs.writeFileSync(path.join(folder, "AGENTS.md"), "Disposable QA project.\n");
    for (const args of [["init", "--quiet"], ["add", "."],
      ["-c", "user.name=QA", "-c", "user.email=qa@example.test", "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "QA"]]) {
      execFileSync("git", args, { cwd: folder, env: { ...withoutLocalGitOverrides(), HOME: home }, stdio: "ignore" });
    }
  }

  // Claude waits for the stand-in in this process, so nothing here blocks it.
  const execute = promisify(execFile);
  const cli = path.join(repository, "cli/dure.mjs");
  const runDure = (args, runs = execute) => runs(process.execPath, [cli, ...args, "--json"],
    { env: environment, cwd: project, timeout: 120_000, maxBuffer: 16 * 1024 * 1024 });
  async function dure(...args) {
    const { stdout } = await runDure(args)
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

  /** Ends the Agent's Host as a reboot does, with nothing left to say so. The
   * process is one this run started, named by its own Session. */
  async function killHost(agentId) {
    const { sessionId } = await selected(agentId);
    const session = (await hmuxJson("session", "list")).find((candidate) => candidate.session_id === sessionId);
    process.kill(session.host_process.process_id, "SIGKILL");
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

  const agents = [];
  let backendPid;
  return {
    account, claude, dure, environment, folders, home, killHost, observe, requests, selected,

    /** A `dure` command that may be refused: its JSON either way. */
    async attempt(...args) {
      return JSON.parse((await runDure(args).catch((error) => error)).stdout);
    },

    /** The same of a person at a terminal, whose agent may wait for them. */
    async byPerson(...args) {
      const { stdout } = await runDure(args, executeAtTerminal).catch((error) => {
        if (error.stdout) return error;
        throw error;
      });
      return JSON.parse(stdout);
    },

    /** Claude itself, on `login`'s account folder. */
    claudeOn: (login, ...args) => execute(claude, args,
      { env: { ...environment, CLAUDE_CONFIG_DIR: account(login) }, cwd: project, timeout: 30_000 }),

    /** Starts the backend and registers the projects and logins; returns each
     * login's profile. */
    async start() {
      // The first command starts the backend, which can answer "retry" meanwhile.
      for (const [id, folder] of Object.entries(folders)) {
        await until(() => dure("projects", "register", id, "--path", folder).catch((error) => {
          if (!error.message.includes('"retryable":true')) throw error;
        }), "the backend did not start", { timeoutMs: 60_000, intervalMs: 1_000 });
      }
      backendPid = JSON.parse(fs.readFileSync(path.join(dureHome, "backend", "control-plane.json"), "utf8")).processId;
      const profiles = {};
      for (const login of logins) {
        profiles[login] = (await dure("accounts", "register", "claude", "--dir", `claude-${login}`)).profile;
      }
      return profiles;
    },

    /** Waits until the Agent's Claude rests at its prompt, unless its screen
     * shows one of the `refused` dialogs, and checks the conversation stayed the same one. */
    async ready(agentId, conversation, step, ...refused) {
      let seen;
      let unread;
      await until(async () => {
        // A loaded computer's Host can miss one read's deadline.
        const read = await observe(agentId).catch((error) => { unread = error; });
        if (!read) return false;
        seen = read;
        const asked = refused.find((dialog) => seen.screen.includes(dialog));
        if (asked) throw new Error(`${step}: Claude asks "${asked}"`);
        // Claude reports its session start before it draws a dialog over it, so
        // its own status says whether it rests at the prompt. Claude now and
        // then sends none after a slow start: then the prompt's last line does.
        const { state } = seen;
        return state?.activity === "waiting" && state.attention === "none" && seen.conversation &&
          (state.program_status ? ["idle", "done"].includes(state.program_status.state)
            : seen.screen.slice(-200).includes("? for shortcuts"));
      }, `${step}: Claude did not reach its prompt`, { timeoutMs: 60_000, intervalMs: 500 })
        .catch((error) => { throw new Error(`${error.message}\n${JSON.stringify(seen?.state)}\n${seen?.screen.slice(-1500)}\n${unread?.message ?? ""}`); });
      if (seen.conversation !== conversation) throw new Error(`${step}: the conversation changed`);
    },

    /** Sends a prompt and checks which login's request carried it. */
    async ask(agentId, prompt, login) {
      const { sessionId, workspaceId } = await selected(agentId);
      await dure("send", sessionId, "--workspace", workspaceId, prompt);
      const request = await until(() => requests.find(({ last }) => last.includes(prompt)),
        `${prompt} never reached the API`, { timeoutMs: 30_000 });
      if (request.login !== login) throw new Error(`${prompt} went to ${request.login}, not ${login}`);
    },

    /** Sends keys to the Agent's Terminal. */
    async press(agentId, ...keys) {
      const { sessionId, workspaceId } = await selected(agentId);
      // A loaded computer's Host can miss its probe. The key is sent again
      // only when the CLI says that it wrote nothing.
      await until(() => dure("send-keys", sessionId, ...keys, "--workspace", workspaceId).catch((error) => {
        if (!error.message.includes('"deliveryState":"not_written"')) throw error;
      }), "the Terminal took no key", { timeoutMs: 60_000, intervalMs: 1_000 });
    },

    /** A conversation the first login began in Claude itself, which no Agent holds. */
    async begin() {
      const conversation = randomUUID();
      const started = execute(claude, ["-p", "--session-id", conversation, "Say hi."],
        { env: { ...environment, CLAUDE_CONFIG_DIR: outside }, cwd: project, timeout: 60_000 });
      started.child.stdin.end();
      await started;
      return conversation;
    },

    /** `dure runs resume` of that conversation on an account; returns the Agent. */
    async resume(conversation, login) {
      const { conversationResume: { agentId } } = await dure("runs", "resume", "--conversation", conversation, "--provider", "claude",
        "--project", projects[0], "--account", `claude-${login}`, "--confirm-restart");
      agents.push(agentId);
      return agentId;
    },

    passed: (step, evidence) => console.log(JSON.stringify({ step, ...evidence })),

    async close() {
      for (const agentId of agents) {
        await execute(process.execPath, [cli, "remove", agentId, "--yes"], { env: environment, cwd: project, timeout: 60_000 })
          .catch((error) => console.error(`dure remove ${agentId}: ${error.message}`));
      }
      if (backendPid) process.kill(backendPid, "SIGTERM");
      standin.close();
    },
  };
}

// Native QA for #1246 (sh scripts/qa/phone-hub-backend-smoke.sh): the phone
// connection of an app moves to the backend and goes on without the app. Linux
// quits and opens the installed app; on macOS the runner's supervisor restarts
// it once, and the last steps end it.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, readlinkSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { requestDevLaunchRestart } from "../lib/dev-launch-client.mjs";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { runPhoneScript } from "./lib/phone-hub-harness.mjs";
import { appDataDirectory, pairedByAnEarlierVersion } from "./lib/phone-hub-phone.mjs";

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};
const mac = process.platform === "darwin";
const home = required("HOME");
const dureHome = required("DURE_HOME");
const stateRoot = required("DURE_QA_STATE_ROOT");
const discoveryRoot = required("HMUX_DISCOVERY_ROOT");
const serverPath = required("DURE_QA_SERVER_DESCRIPTOR");
const phoneBinary = required("DURE_QA_PHONE");
const evidence = process.env.DURE_QA_EVIDENCE_DIR?.trim();
const appData = appDataDirectory();
const installed = path.join(home, ".local/share/hebbian-ide-cli/current/bin");
const dure = path.join(installed, "dure");
const project = path.join(home, "phone-project");
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const steps = [];
const note = (step, detail = {}) => {
  steps.push({ step, ...detail });
  process.stdout.write(`${JSON.stringify({ step, ...detail })}\n`);
  if (evidence) writeFileSync(path.join(evidence, "phone-hub-backend.json"), `${JSON.stringify(steps, null, 2)}\n`);
};
const check = (held, message) => {
  if (!held) throw new Error(message);
};
async function waitFor(description, predicate, timeoutMs = 120_000) {
  const deadline = Date.now() + timeoutMs;
  let lastError;
  while (Date.now() < deadline) {
    try {
      const value = await predicate();
      if (value) return value;
    } catch (error) {
      if (error.fatal) throw error;
      lastError = error;
    }
    await sleep(500);
  }
  throw new Error(`timed out waiting for ${description}${lastError ? `: ${String(lastError).slice(0, 600)}` : ""}`);
}
// The client is not a pane, so the Runs it starts are nobody's children.
const cliEnvironment = { ...process.env };
delete cliEnvironment.HMUX_SESSION_ID;
delete cliEnvironment.HMUX_WORKSPACE_ID;
const cli = (...args) => JSON.parse(execFileSync(dure, [...args, "--json"],
  { cwd: home, env: cliEnvironment, encoding: "utf8", timeout: 240_000 }));
// Ask again only after the answer that says nothing was done.
const cliAgainAfter = (undone, step, ...args) => waitFor(step, () => {
  try { return cli(...args); } catch (error) {
    if (!`${error.stdout}${error.stderr}`.includes(undone)) throw Object.assign(error, { fatal: true });
    note(`again: ${step}`);
    return false;
  }
}, 600_000);

const alive = (pid) => {
  const state = spawnSync("ps", ["-o", "state=", "-p", String(pid)], { encoding: "utf8" }).stdout.trim();
  return state !== "" && !state.startsWith("Z");
};
const serverDescriptor = () => JSON.parse(readFileSync(serverPath, "utf8"));
// This run's backend names this run's discovery root on its command line.
const backends = () => execFileSync("ps", ["-A", "-ww", "-o", "pid=,command="], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 })
  .split("\n").filter((line) => line.includes("dure-control-plane serve") && line.includes(discoveryRoot))
  .map((line) => Number.parseInt(line, 10));

const linuxApp = mac ? undefined : {
  pid: Number(required("DURE_QA_APP_PID")),
  executable: readlinkSync(`/proc/${required("DURE_QA_APP_PID")}/exe`),
  environment: Object.fromEntries(Object.entries(process.env)
    .filter(([name]) => !name.startsWith("DURE_QA_") && name !== "DURE_HMUX_RUNTIME_BIN")),
};
async function quitApp() {
  let pid;
  if (mac) {
    // The app this run's descriptor names, in this run's home.
    pid = serverDescriptor().processId;
    process.kill(pid, "SIGTERM");
  } else {
    pid = linuxApp.pid;
    const closed = spawnSync("wmctrl", ["-c", "Dure"], { encoding: "utf8" });
    check(closed.status === 0, `could not close the app's window: ${closed.stderr}`);
  }
  await waitFor("the app to quit", () => !alive(pid));
}
async function startApp() {
  const app = spawn(linuxApp.executable, [], {
    detached: true,
    env: { ...linuxApp.environment, WEBKIT_DISABLE_DMABUF_RENDERER: "1" },
    stdio: ["ignore", "ignore", "inherit"],
  });
  app.unref();
  linuxApp.pid = app.pid;
  await waitFor("the app's window", () =>
    spawnSync("xdotool", ["search", "--onlyvisible", "--name", "^Dure$"], { encoding: "utf8" }).stdout.trim());
}
const screenshot = (name) => {
  if (!evidence) return;
  const file = path.join(evidence, `${name}.png`);
  if (mac) captureAppWindow(appWindowId(), file);
  else spawnSync("import", ["-window", "root", file]);
};

let phone;
const onPhone = (step) => {
  const [result] = runPhoneScript({ phoneBinary, ...phone, steps: [step] });
  if (result.error) throw new Error(result.error);
  return result;
};
const ask = (request, file) => {
  const started = Date.now();
  const [answer] = onPhone({ request, file }).frames;
  return { answer, ms: Date.now() - started };
};
const catalog = () => ask({ kind: "catalog" }).answer;
// What the phone draws its home screen from, for its captures.
const keepCatalog = (name) => {
  if (evidence) writeFileSync(path.join(evidence, `catalog-${name}.json`), `${JSON.stringify(catalog(), null, 2)}\n`);
};
// An agent's row, with the seat the phone draws it in.
const listed = (session) => {
  const now = catalog();
  const row = now.sessions.find((entry) => entry.session_id === session);
  const seat = now.layout?.placements?.[session];
  return row && seat && { lifecycle: row.lifecycle, desktop: seat.desktop, project: seat.project };
};
/** The phone opens an agent's terminal, types into it and leaves. */
const typeInTerminal = (session) => {
  const row = catalog().sessions.find((entry) => entry.session_id === session);
  const text = "typed on the phone";
  const started = Date.now();
  onPhone({
    request: { kind: "attach", writable: true, box_id: row.box_id },
    terminal: { session, columns: 50, input: `${text}\r`, expect: text, leave: "detach" },
  });
  return { ms: Date.now() - started };
};
// Only the app's main window knows a session's folder.
const changes = (session) => ask({ kind: "git_status", session_id: session });
const screenAnswers = (session) => waitFor("the app to answer the phone", () => {
  const { answer, ms } = changes(session);
  return answer.read && answer.files.some((file) => file.path === "changed.txt") && { files: answer.files.length, ms };
}, 300_000);
const run = (name, ...options) => {
  const started = cli("run", "--project", "phone", "--name", name, "--runtime", "terminal", ...options, "ok");
  check(started.summary?.sessionId, `dure run named no session: ${JSON.stringify(started).slice(0, 800)}`);
  return started.summary.sessionId;
};

/** The backend's own Claude for chat agents is downloaded with an account's
 * first chat. This run has none: a stand-in that echoes takes its place. */
function installStandInForChat() {
  const fixtures = fileURLToPath(new URL("../../crates/dure-app/control-plane/tests/fixtures", import.meta.url));
  // The installer finds the driver beside its own directory: the installed one.
  const scratch = path.join(stateRoot, "chat-stand-in");
  mkdirSync(path.join(scratch, "tests/fixtures"), { recursive: true });
  symlinkSync(path.join(installed, "provider-drivers"), path.join(scratch, "provider-drivers"));
  const installer = path.join(scratch, "tests/fixtures/claude-runtime-install.mjs");
  copyFileSync(path.join(fixtures, "claude-runtime-install.mjs"), installer);
  execFileSync(path.join(installed, "node"), [installer,
    "--runtime-root", path.join(dureHome, "runtimes/claude-code"),
    "--source", path.join(fixtures, "fake-claude-agent-sdk-cli.mjs")], { encoding: "utf8" });
}

/** With no app: a chat agent is started, the phone lists it, writes to it and
 * reads its answer. */
async function chatWithoutTheApp() {
  installStandInForChat();
  const started = cli("run", "--project", "phone", "--name", "chat-closed", "--runtime", "chat", "--skip-permissions", "--account", "default", "hello");
  const agent = started.summary?.agentId;
  check(agent, `dure run named no agent: ${JSON.stringify(started).slice(0, 800)}`);
  const row = await waitFor("the phone to list the chat agent", () => {
    const now = catalog();
    const chat = now.chat_sessions?.find((entry) => entry.agent_id === agent);
    const seat = now.layout?.placements?.[agent];
    return chat && seat && { box: chat.box_id, title: chat.display_title, desktop: seat.desktop, project: seat.project };
  }, 60_000);
  note("chat-agent-started-while-closed", { title: row.title, desktop: row.desktop, project: row.project });
  const chat = { box_id: row.box, agent_id: agent };
  const says = (text) => waitFor(`the chat to say ${text}`, () =>
    JSON.stringify(ask({ kind: "agent_chat_timeline_v1", ...chat }).answer.timeline?.items ?? []).includes(text), 60_000);
  await says("sdk-echo:");
  const { answer, ms } = ask({ kind: "agent_chat_send_v1", ...chat, action_id: "qa-send-1", text: "written on the phone" });
  check(answer.state === "done", `the chat did not take the phone's message: ${JSON.stringify(answer)}`);
  await says("sdk-echo:written on the phone");
  note("phone-wrote-to-the-chat-agent", { delivery: answer.delivery, ms });
}

/** The updated app handed the identity over, and the phone's pairing holds. */
async function moved(since) {
  await waitFor("the phone's first answer after the update", () => catalog().hub_catalog_version);
  note("phone-answered-after-the-update", { ms: Date.now() - since });
  const appFiles = readdirSync(appData).filter((name) => name.startsWith("hub-")).sort();
  check(existsSync(path.join(appData, "hub-in-backend")), `the app did not note the move: ${appFiles}`);
  check(!existsSync(path.join(appData, "hub-certificate.der")), `the app kept its identity: ${appFiles}`);
  const backendFiles = readdirSync(path.join(dureHome, "phone-hub")).sort();
  check(readFileSync(path.join(dureHome, "phone-hub/hub-server-id"), "utf8") === phone.identity.serverId,
    "the backend has another identity");
  note("moved", { appFiles, backendFiles });
}

/** An agent in the open app's sidebar, and a question only its window answers. */
async function agentInTheOpenApp() {
  mkdirSync(project, { recursive: true, mode: 0o755 });
  const git = (...args) => execFileSync("git", ["-c", "user.name=QA", "-c", "user.email=qa@example.invalid", ...args],
    { cwd: project, env: withoutLocalGitOverrides() });
  git("init", "-q", "-b", "main");
  writeFileSync(path.join(project, "changed.txt"), "before\n");
  git("add", "changed.txt");
  git("commit", "-q", "-m", "QA project");
  writeFileSync(path.join(project, "changed.txt"), "after\n");
  const trusted = { projects: { [realpathSync(project)]: { hasTrustDialogAccepted: true } } };
  writeFileSync(path.join(home, ".claude.json"), JSON.stringify(trusted), { mode: 0o600 });
  // A busy machine can miss the CLI's 2.5 s deadline; registering is idempotent.
  await cliAgainAfter("backend_transport_timeout", "the project to be registered", "projects", "register", "phone", "--path", project);
  // A first load can take minutes before the window takes requests.
  const created = await cliAgainAfter("unclaimed", "the window to take requests", "client", "space", "create", "--name", "Phone QA", "--select");
  const session = run("started-open", "--space", created.space.spaceId);
  note("listed-with-the-app-open", await waitFor("the phone to list the agent", () => listed(session)));
  note("screen-answered", await screenAnswers(session));
  screenshot("app-open");
  return session;
}

/** What else only the open app's window answers: one question of each kind. */
async function everyQuestionToTheOpenApp(session) {
  const answered = (kind, { answer, ms }, held) => {
    check(held, `${kind}: ${JSON.stringify(answer).slice(0, 800)}`);
    note(`answered: ${kind}`, { ms });
  };
  const patch = ask({ kind: "file_diff", session_id: session, path: "changed.txt" });
  answered("patch", patch, patch.answer.patch?.includes("+after"));

  const accounts = ask({ kind: "session_accounts_v1", session_id: session });
  answered("accounts", accounts, accounts.answer.outcome === "listed" && accounts.answer.accounts.some((account) => account.current));

  const shown = () => catalog().sessions.find((entry) => entry.session_id === session).presentation;
  const muted = ask({ kind: "set_agent_setting_v1", agent_id: shown().agentId, setting: { kind: "notifications_muted", muted: true } });
  answered("setting", muted, muted.answer.applied);
  await waitFor("the phone to list the agent as muted", () => shown().notificationsMuted, 30_000);

  const text = "sent from the phone\n";
  const file = ask({ kind: "stage_session_file_v1", session_id: session },
    { fileName: "from-the-phone.txt", dataB64: Buffer.from(text).toString("base64") });
  answered("staged file", file, file.answer.kind === "saved" && readFileSync(file.answer.path, "utf8") === text);

  const target = await waitFor("the phone to be offered the project", () =>
    ask({ kind: "launch_offer" }).answer.targets.find((seat) =>
      seat.startable && seat.space_label === "Phone QA" && realpathSync(seat.path_hint) === realpathSync(project)), 60_000);
  // The same press until it is answered, as the phone asks again.
  const launch = { kind: "start_agent", target_id: target.id, kind_id: "claude", action_id: "qa-start-1", use_worktree: false };
  const started = await waitFor("the app to start an agent for the phone", () => {
    const { answer, ms } = ask(launch);
    if (!answer.started) throw new Error(JSON.stringify(answer));
    return { answer, ms };
  }, 60_000);
  answered("start an agent", started, started.answer.agent_id);
  await waitFor("the phone to list the agent it started", () =>
    catalog().sessions.some((entry) => entry.presentation?.agentId === started.answer.agent_id && entry.lifecycle === "ready"), 60_000);
  keepCatalog("app-open");
}

/** With no app, the phone goes on, and what needs the app says so at once. */
async function withoutTheApp(open) {
  note("listed-with-the-app-closed", await waitFor("the phone to list the agent without the app", () => listed(open), 20_000));
  const unanswered = changes(open);
  check(!unanswered.answer.read && unanswered.ms < 5_000, `unexpected answer without the app: ${JSON.stringify(unanswered)}`);
  note("screen-unreachable-at-once", { ms: unanswered.ms });
  // Only the app knows which account it has selected, so this names one.
  const closed = run("started-closed", "--account", "default");
  note("started-while-closed", await waitFor("the phone to list the agent started without the app", () => listed(closed), 30_000));
  note("phone-typed-into-a-terminal-without-the-app", typeInTerminal(closed));
  await chatWithoutTheApp();
  keepCatalog("app-closed");
}

/** The backend goes away while the app runs. The app starts it again, the
 * phone finds it, and the app attaches to the new one. */
async function backendGoesAway(open) {
  const before = backends();
  check(before.length === 1, `expected one backend: ${before}`);
  const since = Date.now();
  process.kill(before[0], "SIGTERM");
  await waitFor("another backend", () => backends().some((pid) => pid !== before[0]));
  await waitFor("the phone to reach the new backend", () => listed(open));
  note("backend-replaced", { phoneAnsweredMs: Date.now() - since });
  note("screen-answered-after-the-backend-changed", await screenAnswers(open));
}

if (mac) {
  // The home was set up before the app first started.
  phone = JSON.parse(readFileSync(path.join(stateRoot, "qa-phone.json"), "utf8"));
  await moved(Date.now());
  const open = await agentInTheOpenApp();
  await everyQuestionToTheOpenApp(open);
  await backendGoesAway(open);
  // The supervisor ends the app and opens it again; the phone goes on meanwhile.
  const before = serverDescriptor();
  const restarted = requestDevLaunchRestart({ root: realpathSync(process.cwd()), home: realpathSync(home), channel: required("DURE_APP_CHANNEL") });
  await waitFor("the app to end", () => !alive(before.processId));
  check(listed(open), "the phone lost its agent while the app restarted");
  note("listed-while-the-app-restarts");
  await restarted;
  await waitFor("the app to be back", () => serverDescriptor().generation !== before.generation, 600_000);
  note("screen-answered-after-reopening", await screenAnswers(open));
  screenshot("app-reopened");
  await quitApp();
  await withoutTheApp(open);
} else {
  // An earlier version hosted the hub in the app and paired this phone.
  await quitApp();
  check(!existsSync(path.join(dureHome, "phone-hub")), "a first start made a phone identity");
  phone = pairedByAnEarlierVersion();
  const since = Date.now();
  await startApp();
  await moved(since);
  const open = await agentInTheOpenApp();
  await everyQuestionToTheOpenApp(open);
  await quitApp();
  await withoutTheApp(open);
  await startApp();
  note("screen-answered-after-reopening", await screenAnswers(open));
  screenshot("app-reopened");
  await backendGoesAway(open);
}

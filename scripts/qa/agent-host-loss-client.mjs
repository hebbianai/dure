// Native QA for #1588 (sh scripts/qa/agent-host-loss-smoke.sh). Two Claude
// stand-ins resume a recorded conversation, so the app may bring them back by
// itself. One pane shows its terminal; the other is split until it shows its
// status card, which attaches no terminal. Both Hosts are killed. Each pane's
// connection health is read from then until both agents have answered a prompt
// again and a while longer: it says Recovering while the app brings them back,
// and nothing of the kind once they are.
import { execFileSync, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { until } from "./lib/until.mjs";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};
const hmuxCli = required("DURE_QA_HMUX_CLI");
const discoveryRoot = required("HMUX_DISCOVERY_ROOT");
const home = realpathSync(required("HOME"));
const project = path.join(home, "project");
mkdirSync(project, { recursive: true, mode: 0o755 });

// The pass runs every 5 s and restores one agent after the other.
const RESTORE_MS = 120_000;
const SETTLE_MS = 30_000;
const note = (step, detail = {}) => process.stdout.write(`${JSON.stringify({ step, ...detail })}\n`);

const git = (...args) => execFileSync("git", ["-c", "user.name=QA", "-c", "user.email=qa@example.invalid", ...args],
  { cwd: project, env: withoutLocalGitOverrides(), stdio: "pipe" });
git("init", "-q", "-b", "main");
git("commit", "-q", "--allow-empty", "-m", "QA project");
// Claude asks whether to trust a new folder before it reads a prompt.
writeFileSync(path.join(home, ".claude.json"),
  JSON.stringify({ hasCompletedOnboarding: true, projects: { [project]: { hasTrustDialogAccepted: true } } }), { mode: 0o600 });

function runJson(command, args) {
  const result = spawnSync(command, args, { cwd: project, encoding: "utf8", timeout: 240_000, maxBuffer: 1 << 26 });
  if (result.status !== 0) throw new Error(`${args.join(" ")} failed (${result.status}): ${result.stderr || result.stdout}`);
  return JSON.parse(result.stdout);
}
const dure = (...args) => runJson(process.execPath, [path.join(repoRoot, "cli/dure.mjs"), ...args, "--json"]);
const sessions = () => runJson(hmuxCli, ["--discovery-root", discoveryRoot, "--json", "session", "list"]);
const paneState = (panelId) => dure("client", "pane", "state", panelId).pane;
const agentPane = (agentId) => dure("client", "observe").presentation.spaces
  .flatMap((space) => space.panes).find((pane) => pane.agentId === agentId);
const screenshot = (name) => {
  if (process.env.DURE_QA_APP_PID && process.env.DURE_QA_EVIDENCE_DIR) {
    spawnSync("import", ["-window", "root", path.join(process.env.DURE_QA_EVIDENCE_DIR, `${name}.png`)]);
  }
};

const space = dure("client", "space", "create", "--name", "Host loss", "--select").space.spaceId;
dure("client", "project", "add", project, "--space-id", space, "--register-backend");

async function openAgent(name) {
  const resumed = dure("runs", "resume", "--conversation", randomUUID(), "--provider", "claude",
    "--path", project, "--name", name, "--confirm-restart").conversationResume;
  if (resumed?.state !== "completed") throw new Error(`${name} did not start: ${JSON.stringify(resumed)}`);
  dure("runs", "open", resumed.agentId, "--space", space);
  const pane = await until(() => agentPane(resumed.agentId), `no pane shows ${name}`, { timeoutMs: 60_000, intervalMs: 500 });
  return { name, agentId: resumed.agentId, panelId: pane.id, sessionId: resumed.sessionId };
}
const showsTerminal = (agent) => paneState(agent.panelId).diagnostics.inputs.length > 0;
const terminal = await openAgent("terminal");
const card = await openAgent("card");
for (let split = 0; showsTerminal(card); split += 1) {
  if (split === 5) throw new Error("the pane never became a status card");
  dure("client", "pane", "split", card.sessionId, "--reference-panel-id", card.panelId,
    "--direction", "right", "--cwd", project);
  await delay(2_000);
}
await until(() => showsTerminal(terminal), "the larger pane shows no terminal", { timeoutMs: 30_000, intervalMs: 500 });
const agents = [terminal, card];
await delay(5_000);
note("open", Object.fromEntries(agents.map((agent) => [agent.name, paneState(agent.panelId).diagnostics.connection])));
screenshot("open");

/** Every change of what a pane says about its connection, in seconds since the Hosts died. */
const timelines = Object.fromEntries(agents.map((agent) => [agent.name, []]));
let killedAt = Date.now();
const observe = () => {
  for (const agent of agents) {
    const { state = null, reason = null } = paneState(agent.panelId).diagnostics.connection ?? {};
    const timeline = timelines[agent.name];
    const last = timeline.at(-1);
    if (last?.state === state && last?.reason === reason) continue;
    timeline.push({ seconds: Math.round((Date.now() - killedAt) / 100) / 10, state, reason });
    if (agent === card && state === "recovering") screenshot("recovering");
  }
};
// The Host processes are ones this run's app started, named by their manifests.
const hosts = sessions().filter((session) => agents.some((agent) => agent.sessionId === session.session_id));
if (hosts.length !== agents.length) throw new Error(`expected two Hosts, found ${hosts.length}`);
for (const host of hosts) process.kill(host.host_process.process_id, "SIGKILL");
killedAt = Date.now();

const replacement = (agent) => {
  const sessionId = agentPane(agent.agentId)?.binding?.sessionId;
  return sessionId && sessionId !== agent.sessionId ? sessionId : undefined;
};
await until(() => {
  observe();
  return agents.every(replacement);
}, "an agent did not come back", { timeoutMs: RESTORE_MS, intervalMs: 100 });
note("restored", { seconds: Math.round((Date.now() - killedAt) / 100) / 10 });

// Each restored agent takes a prompt and finishes a turn.
for (const agent of agents) {
  agent.sessionId = replacement(agent);
  dure("send", agent.name, "ok");
  await until(() => {
    observe();
    const session = dure("ls").sessions.find(({ sessionId }) => sessionId === agent.sessionId);
    return Number(session?.runtime?.agentRuntimeState?.turnCompletedCount ?? 0) > 0;
  }, `${agent.name} finished no turn after it came back`, { timeoutMs: 60_000, intervalMs: 500 });
}
for (const end = Date.now() + SETTLE_MS; Date.now() < end; ) {
  observe();
  await delay(1_000);
}
screenshot("settled");
note("connection", timelines);

for (const agent of agents) {
  const timeline = timelines[agent.name];
  if (!timeline.some(({ state }) => state === "recovering")) throw new Error(`${agent.name} never said Recovering`);
  const last = timeline.at(-1);
  if (last.state !== null && last.state !== "live") {
    throw new Error(`${agent.name} works again but its pane still says ${last.state} (${last.reason}) since ${last.seconds} s`);
  }
}
if (showsTerminal(card)) throw new Error("the status card turned into a terminal");
process.stdout.write(`${JSON.stringify({ ok: true })}\n`);

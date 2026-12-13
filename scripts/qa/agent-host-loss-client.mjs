// Native QA for #1590 (sh scripts/qa/agent-host-loss-smoke.sh). Two Claude
// stand-ins share a Space. One pane shows its terminal; the other is split
// until it is so small that it shows its status card, which mounts no terminal.
// `client pane state` answers for both, and an action invoked on the card's
// pane reaches its agent. Then both Hosts are killed: the card's pane goes on
// answering, says Recovering while the app brings its agent back, and stops
// saying it once the agent is back (#1588).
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

const OPEN_MS = 120_000;
// The app looks for lost Hosts every 5 s and brings one agent back at a time.
const RESTORE_MS = 120_000;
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
const paneState = (agent) => dure("client", "pane", "state", agent.panelId).pane;
const savedPane = (agentId) => dure("client", "observe").presentation.spaces
  .flatMap((space) => space.panes).find((pane) => pane.agentId === agentId);
const screenshot = (name) => {
  if (process.env.DURE_QA_APP_PID && process.env.DURE_QA_EVIDENCE_DIR) {
    spawnSync("import", ["-window", "root", path.join(process.env.DURE_QA_EVIDENCE_DIR, `${name}.png`)]);
  }
};

const space = dure("client", "space", "create", "--name", "Host loss", "--select").space.spaceId;
dure("client", "project", "add", project, "--space-id", space, "--register-backend");

/** A conversation the provider recorded, so its agent can be resumed. */
function recordConversation() {
  const sessionId = randomUUID();
  const folder = path.join(home, ".claude", "projects", project.replace(/[^A-Za-z0-9]/g, "-"));
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const record = { type: "user", sessionId, cwd: project, uuid: randomUUID(), parentUuid: null,
    timestamp: new Date().toISOString(), message: { role: "user", content: "QA conversation" } };
  writeFileSync(path.join(folder, `${sessionId}.jsonl`), `${JSON.stringify(record)}\n`, { mode: 0o600 });
  return sessionId;
}
async function openAgent(name) {
  const resumed = dure("runs", "resume", "--conversation", recordConversation(), "--provider", "claude",
    "--path", project, "--name", name, "--confirm-restart").conversationResume;
  if (resumed?.state !== "completed") throw new Error(`${name} did not start: ${JSON.stringify(resumed)}`);
  dure("runs", "open", resumed.agentId, "--space", space);
  const pane = await until(() => savedPane(resumed.agentId), `no pane shows ${name}`, { timeoutMs: OPEN_MS, intervalMs: 500 });
  const agent = { name, agentId: resumed.agentId, panelId: pane.id, sessionId: resumed.sessionId };
  // The saved projection names the pane before the window has mounted it.
  await until(() => {
    try {
      return paneState(agent).status === "attached";
    } catch {
      return false;
    }
  }, `${name} shows no terminal`, { timeoutMs: OPEN_MS, intervalMs: 500 });
  return agent;
}
const terminal = await openAgent("terminal");
const card = await openAgent("card");
const agents = [terminal, card];
for (const direction of ["right", "below"]) {
  dure("client", "pane", "split", card.sessionId, "--reference-panel-id", card.panelId,
    "--direction", direction, "--cwd", project);
}
await delay(5_000);
screenshot("open");

const summary = ({ status, context, actions, diagnostics: { connection, inputs } }) =>
  ({ status, context, actions, connection, terminals: inputs.length });
const states = () => Object.fromEntries(agents.map((agent) => [agent.name, summary(paneState(agent))]));
const expectPanes = (step) => {
  const observed = states();
  note(step, observed);
  if (observed.terminal.status !== "attached" || observed.terminal.connection?.state !== "live") {
    throw new Error(`${step}: the larger pane's terminal is not attached`);
  }
  if (observed.card.status !== "detached" || observed.card.terminals !== 0) {
    throw new Error(`${step}: the small pane does not say it shows no terminal`);
  }
  if (observed.card.connection) {
    throw new Error(`${step}: the small pane still says ${observed.card.connection.state} (${observed.card.connection.reason})`);
  }
  if (!observed.card.context.includes(`agent=${card.agentId}`) || !observed.card.actions.includes("refresh")) {
    throw new Error(`${step}: the small pane's state does not name its agent and its actions`);
  }
};
/** The session an agent's pane went on in after `previous`. */
const replaced = (agent) => {
  const sessionId = savedPane(agent.agentId)?.binding?.sessionId;
  return sessionId && sessionId !== agent.sessionId ? sessionId : undefined;
};
expectPanes("open");

const refreshed = dure("client", "pane", "act", card.panelId, "refresh").pane;
card.sessionId = await until(() => replaced(card), "refresh did not replace the card's session", { timeoutMs: RESTORE_MS, intervalMs: 500 });
note("refreshed-from-card", { outcome: refreshed.result?.outcome, status: refreshed.status });
expectPanes("after-refresh");

// The Host processes are ones this run's app started, named by their manifests.
const hosts = sessions().filter((session) => agents.some((agent) => agent.sessionId === session.session_id));
if (hosts.length !== agents.length) throw new Error(`expected two Hosts, found ${hosts.length}`);
for (const host of hosts) process.kill(host.host_process.process_id, "SIGKILL");
const killedAt = Date.now();
const seconds = () => Math.round((Date.now() - killedAt) / 100) / 10;
/** Every change of what a pane says about its connection, in seconds since the Hosts died. */
const timelines = Object.fromEntries(agents.map((agent) => [agent.name, []]));
await until(() => {
  for (const agent of agents) {
    const { status, diagnostics: { connection } } = paneState(agent);
    const change = { status, state: connection?.state ?? null, reason: connection?.reason ?? null };
    const last = timelines[agent.name].at(-1);
    if (last && Object.entries(change).every(([key, value]) => last[key] === value)) continue;
    timelines[agent.name].push({ seconds: seconds(), ...change });
    if (agent === card && change.state === "recovering") screenshot("recovering");
  }
  return agents.every(replaced);
}, "an agent did not come back", { timeoutMs: RESTORE_MS, intervalMs: 100 })
  .finally(() => note("connections", { seconds: seconds(), ...timelines }));
for (const agent of agents) agent.sessionId = replaced(agent);
await until(() => paneState(terminal).diagnostics.connection?.state === "live",
  "the larger pane did not attach again", { timeoutMs: RESTORE_MS, intervalMs: 500 });
// The recovery ends just after the panes show their new sessions (#1588).
await until(() => paneState(card).diagnostics.connection?.state !== "recovering",
  "the small pane goes on saying Recovering", { timeoutMs: 30_000, intervalMs: 500 });
expectPanes("after-host-loss");
screenshot("after-host-loss");
process.stdout.write(`${JSON.stringify({ ok: true })}\n`);

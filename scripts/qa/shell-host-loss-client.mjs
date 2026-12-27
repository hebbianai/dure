// Native QA for #1334 and #1340 (sh scripts/qa/shell-host-loss-smoke.sh), with
// the app open and attached to two managed shells. One is empty and has moved
// to another folder; the QA Claude stand-in runs in the other. Both Hosts are
// killed: the empty shell restarts by itself, once, in the folder it was in,
// and the agent's shell stays as it is. Its folder is then removed under it: it
// restarts in the nearest one left. Then the Host is killed while the pane's
// own restart is asked for too: still one new shell. Last, the standalone shell
// `pane create` opened comes back by itself each time its Host dies, and a
// standalone shell with the stand-in running in it stays as it is.
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { until } from "./lib/until.mjs";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};
const hmuxCli = required("DURE_QA_HMUX_CLI");
const discoveryRoot = required("HMUX_DISCOVERY_ROOT");
const serverPath = required("DURE_QA_SERVER_DESCRIPTOR");
const home = realpathSync(required("HOME"));
const launchFolder = path.join(home, "project");
const movedFolder = path.join(launchFolder, "packages", "app");
mkdirSync(movedFolder, { recursive: true, mode: 0o700 });

// The pass runs every 5 s; the pane's own reconnects last 28 s.
const RESTART_MS = 60_000;
const SETTLE_MS = 20_000;
const note = (step, detail = {}) => process.stdout.write(`${JSON.stringify({ step, ...detail })}\n`);

function runJson(command, args) {
  const result = spawnSync(command, args, { cwd: launchFolder, encoding: "utf8", timeout: 60_000 });
  if (result.status !== 0) throw new Error(`${args.join(" ")} failed (${result.status}): ${result.stderr || result.stdout}`);
  return JSON.parse(result.stdout);
}
const dure = (...args) => runJson(process.execPath, [path.join(repoRoot, "cli/dure.mjs"), ...args, "--json"]);
const sessions = () => runJson(hmuxCli, ["--discovery-root", discoveryRoot, "--json", "session", "list"]);
const session = (sessionId) => sessions().find((candidate) => candidate.session_id === sessionId);
const paneSession = (panelId) => dure("client", "observe").presentation.spaces
  .flatMap((space) => space.panes)
  .find((pane) => pane.id === panelId)?.binding?.sessionId;
const screenshot = (name) => {
  if (process.env.DURE_QA_APP_PID && process.env.DURE_QA_EVIDENCE_DIR) {
    spawnSync("import", ["-window", "root", path.join(process.env.DURE_QA_EVIDENCE_DIR, `${name}.png`)]);
  }
};
const typeLine = async (panelId, text) => {
  await until(() => {
    const { pane } = dure("client", "pane", "state", panelId);
    return pane.status === "attached" && pane.actions?.includes("terminal.input");
  },
    `pane ${panelId} takes no input`, { timeoutMs: 60_000, intervalMs: 500 });
  dure("client", "pane", "act", panelId, "terminal.input", "--args-json", JSON.stringify({ text, appendEnter: true }));
};
// The Host process is one this run's app started, named by its own manifest.
const killHost = (sessionId) => {
  process.kill(session(sessionId).host_process.process_id, "SIGKILL");
  return Date.now();
};

/** The one shell the pane went on in, and proof that no other was started. */
async function restartedShell(panelId, previous, known, killedAt) {
  const next = await until(() => {
    const current = paneSession(panelId);
    return current && current !== previous && current;
  }, `the pane still shows ${previous}`, { timeoutMs: RESTART_MS, intervalMs: 500 });
  const seconds = Math.round((Date.now() - killedAt) / 100) / 10;
  await delay(SETTLE_MS);
  const added = sessions().map((candidate) => candidate.session_id).filter((id) => !known.has(id));
  if (added.length !== 1 || added[0] !== next || paneSession(panelId) !== next) {
    throw new Error(`expected one new shell ${next}, found ${JSON.stringify(added)}; the pane shows ${paneSession(panelId)}`);
  }
  return { next, seconds, folder: session(next).workingDirectory?.path };
}

const space = dure("client", "space", "create", "--name", "Host loss", "--select").space.spaceId;
// `pane create` opens a standalone shell; a split opens a managed one, as the
// app's own new terminal does.
const reference = dure("client", "pane", "create", "--space-id", space, "--cwd", launchFolder).pane;
const splitShell = (from, direction) => {
  const pane = dure("client", "pane", "split", from.sessionId, "--reference-panel-id", from.panelId,
    "--direction", direction, "--cwd", launchFolder).pane;
  if (pane.runtime !== "hmux_managed_v1") throw new Error(`not a managed shell: ${JSON.stringify(pane)}`);
  return pane;
};
const empty = splitShell(reference, "right");
const agent = splitShell(empty, "below");

await typeLine(empty.panelId, `cd '${movedFolder}'`);
await until(() => session(empty.sessionId)?.workingDirectory?.path === movedFolder,
  "the Host did not report the folder the shell moved to", { timeoutMs: 30_000, intervalMs: 500 });
const standaloneAgent = dure("client", "pane", "create", "--space-id", space, "--cwd", launchFolder).pane;
for (const pane of [agent, standaloneAgent]) {
  await typeLine(pane.panelId, `'${path.join(repoRoot, "scripts/qa/fake-provider/claude")}'`);
  await until(() => session(pane.sessionId)?.agentIdentity?.agent === "claude",
    `the Host named no agent in ${pane.sessionId}`, { timeoutMs: 30_000, intervalMs: 500 });
}
// The app learns both facts from the same records the Host just reported.
await delay(3_000);
note("attached", { empty: session(empty.sessionId).agentIdentity ?? null, agent: session(agent.sessionId).agentIdentity.agent });
screenshot("attached");

const known = new Set(sessions().map((candidate) => candidate.session_id));
const agentKilledAt = killHost(agent.sessionId);
const emptyKilledAt = killHost(empty.sessionId);
const first = await restartedShell(empty.panelId, empty.sessionId, known, emptyKilledAt);
screenshot("restarted");
note("empty-shell-restarted", { seconds: first.seconds, sameFolder: first.folder === movedFolder });
if (first.folder !== movedFolder) throw new Error(`the shell restarted in ${first.folder}, not ${movedFolder}`);
if (paneSession(agent.panelId) !== agent.sessionId) throw new Error("the agent's shell was replaced");
note("agent-shell-kept");

// The restarted shell is attached like any other, so it restarts again. Its
// folder is gone by then; Linux reports it with " (deleted)" appended.
await typeLine(empty.panelId, `rm -rf '${movedFolder}'`);
await until(() => !existsSync(movedFolder), "the folder was not removed");
await delay(3_000);
const removed = session(first.next).workingDirectory?.path;
known.add(first.next);
const second = await restartedShell(empty.panelId, first.next, known, killHost(first.next));
note("restarted-without-its-folder", { seconds: second.seconds, reported: removed?.replace(home, "~"),
  nearestFolder: second.folder === path.dirname(movedFolder) });
if (second.folder !== path.dirname(movedFolder)) throw new Error(`the shell restarted in ${second.folder}`);

// The pane's own restart asked for at the same moment starts no second shell.
await typeLine(empty.panelId, "true");
known.add(second.next);
const replacementKilledAt = killHost(second.next);
const { port, token } = JSON.parse(readFileSync(serverPath, "utf8"));
const response = await fetch(`http://127.0.0.1:${port}/hmux/upgrade`, {
  method: "POST",
  headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
  body: JSON.stringify({ targetPanelId: empty.panelId, confirmRestart: true, forceRestart: true }),
  signal: AbortSignal.timeout(120_000),
});
const requested = await response.json();
const third = await restartedShell(empty.panelId, second.next, known, replacementKilledAt);
note("restarted-once-with-both", { requested: requested.upgrade?.outcome ?? requested.error?.code,
  seconds: third.seconds, sameFolder: third.folder === second.folder });
if (third.folder !== second.folder) throw new Error(`the shell restarted in ${third.folder}, not ${second.folder}`);

// The standalone shell comes back in its folder, and so does its replacement.
// The one the stand-in runs in loses its Host at the same time and stays.
known.add(third.next);
killHost(standaloneAgent.sessionId);
const standalone = await restartedShell(reference.panelId, reference.sessionId, known,
  killHost(reference.sessionId));
note("standalone-shell-restarted", { seconds: standalone.seconds, sameFolder: standalone.folder === launchFolder });
if (standalone.folder !== launchFolder) throw new Error(`the standalone shell restarted in ${standalone.folder}`);
known.add(standalone.next);
const standaloneAgain = await restartedShell(reference.panelId, standalone.next, known, killHost(standalone.next));
note("standalone-shell-restarted-again", { seconds: standaloneAgain.seconds });
if (paneSession(standaloneAgent.panelId) !== standaloneAgent.sessionId) {
  throw new Error("the standalone shell the stand-in ran in was replaced");
}
note("standalone-agent-shell-kept");
screenshot("standalone-restarted");

// A minute and more after its Host died, the agent's pane says so.
const agentPane = dure("client", "pane", "state", agent.panelId).pane;
note("agent-pane", { secondsAfterHostDied: Math.round((Date.now() - agentKilledAt) / 1000),
  status: agentPane.status, actions: agentPane.actions });
screenshot("agent-pane-later");
process.stdout.write(`${JSON.stringify({ ok: true })}\n`);

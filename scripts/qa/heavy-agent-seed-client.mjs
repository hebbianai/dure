// Native QA client for the heavy-agent seed (sh scripts/qa/heavy-agent-seed-smoke.sh).
// In the runner's disposable HOME, DURE_HOME and Hmux discovery root, it
// starts the planned agents through the real creation path, `dure run`,
// with the QA stand-in for Claude, so the app holds hundreds of agents, most
// of them stopped and tens of them working, over several projects, Spaces
// and panes. The in-app probe then reports what the app shows; the client
// checks the counts, captures the window, leaves the app idle and records
// its process family's CPU and wakeups and `dure perf report --json`.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import {
  durationStats,
  launchFailure,
  SEED_PLAN_FILE,
  SEED_STARTED_FILE,
  seedCountFailures,
  seedingStop,
} from "./lib/heavy-agent-seed-plan.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";
import { until } from "./lib/until.mjs";
import {
  captureEnergyCounters,
  discoverEnergyFamily,
  meanOf,
  windowRates,
} from "./lib/workspace-energy-evidence.mjs";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required; run through scripts/qa/heavy-agent-seed-smoke.sh`);
  return value;
};
const clientStartedAtMs = Date.now();
const stateRoot = fs.realpathSync(required("DURE_QA_STATE_ROOT"));
const home = fs.realpathSync(required("HOME"));
assert.equal(home, path.join(stateRoot, "home"), "QA HOME must be its state root's home");
assert.ok(path.basename(stateRoot).startsWith("dure-heavy-agent-seed."), "run through heavy-agent-seed-smoke.sh");
const proof = required("DURE_QA_HEAVY_AGENT_SEED_PROOF");
const evidence = required("DURE_QA_EVIDENCE_DIR");
const descriptorPath = required("DURE_QA_SERVER_DESCRIPTOR");
const hmuxCli = required("DURE_QA_HMUX_CLI");
const discoveryRoot = required("HMUX_DISCOVERY_ROOT");
const captureRoot = required("DURE_QA_CAPTURE_DIR");
const { config, plan } = JSON.parse(fs.readFileSync(path.join(home, SEED_PLAN_FILE), "utf8"));
// The runner retires its state root after a clean run; results stay here.
const artifacts = path.join(path.resolve(process.env.DURE_QA_ARTIFACT_ROOT ?? path.join(repoRoot, "artifacts", "qa")),
  `heavy-agent-seed-${proof}`);
fs.mkdirSync(artifacts, { recursive: true });

const cliPath = path.join(repoRoot, "cli", "dure.mjs");
const environment = { ...process.env };
// The client is no pane and no agent: its Runs are top-level and its own.
for (const name of ["HMUX_SESSION_ID", "HMUX_WORKSPACE_ID", "DURE_AGENT_ID", "DURE_ORCHESTRATION_HOME"]) {
  delete environment[name];
}
const note = (step, detail = {}) => process.stdout.write(`${JSON.stringify({ step, ...detail })}\n`);
const result = {
  schema: 1, proof, config, expected: plan.expected,
  timing: { smokeStartedAtMs: Number(process.env.DURE_QA_SEED_SMOKE_STARTED_AT_MS) || null, clientStartedAtMs },
  failures: [],
};
const writeAtomically = (file, text) => {
  fs.writeFileSync(`${file}.tmp`, text, { mode: 0o600 });
  fs.renameSync(`${file}.tmp`, file);
};
/** The whole record goes to the artifacts. The runner's failure bundle
 * takes the evidence folder's last-status.json, which it caps at 256 KiB,
 * so that copy lists only the launches that failed. */
const save = () => {
  writeAtomically(path.join(artifacts, "heavy-agent-seed.json"), `${JSON.stringify(result, null, 2)}\n`);
  const { launches, ...status } = result;
  writeAtomically(path.join(evidence, "last-status.json"), `${JSON.stringify({
    ...status, launched: launches?.length ?? 0,
    failedLaunches: launches?.filter((entry) => entry.failure).slice(0, 50) ?? [],
  })}\n`);
};

/** One `dure` command; the child is ours and stops at its deadline. */
function dure(args, { timeoutMs = 240_000 } = {}) {
  return new Promise((resolve, reject) => {
    const startedAt = performance.now();
    const child = spawn(process.execPath, [cliPath, ...args], {
      cwd: home, env: environment, stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8").on("data", (chunk) => { stdout += chunk; });
    child.stderr.setEncoding("utf8").on("data", (chunk) => { stderr += chunk; });
    const deadline = setTimeout(() => child.kill("SIGTERM"), timeoutMs);
    child.once("error", (error) => { clearTimeout(deadline); reject(error); });
    child.once("close", (status, signal) => {
      clearTimeout(deadline);
      let json;
      try { json = JSON.parse(stdout); } catch { json = undefined; }
      resolve({ status, signal, stdout, stderr, json, ms: performance.now() - startedAt });
    });
  });
}

/** A setup command that must succeed; the first ones may meet a backend
 * that is still starting, which answers `recovering`. */
async function dureJson(args) {
  for (let attempt = 1; ; attempt += 1) {
    const ran = await dure([...args, "--json"]);
    if (ran.status === 0 && ran.json) return ran.json;
    if (attempt < 6 && (ran.status === 2 || ran.stdout.includes('"recovering"'))) {
      await delay(3_000);
      continue;
    }
    throw new Error(`dure ${args.join(" ")} failed (${ran.status}): ${ran.stderr.slice(0, 2000)}\n${ran.stdout.slice(0, 2000)}`);
  }
}

const receipt = (phase, timeoutMs) => waitForQaLogReceipt(`heavy-agent-seed-${phase}`, proof,
  { timeoutMs, failedName: "heavy-agent-seed-failed" });
const projectDirectory = (id) => path.join(home, plan.projects.find((project) => project.id === id).directory);
const hostSessions = () => {
  const listed = spawnSync(hmuxCli, ["--discovery-root", discoveryRoot, "--json", "ls"],
    { env: environment, encoding: "utf8", timeout: 30_000, maxBuffer: 64 * 1024 * 1024 });
  if (listed.status !== 0) return undefined;
  try { return JSON.parse(listed.stdout); } catch { return undefined; }
};

try {
  // A cold worktree spends minutes in Vite dependency reloads before the
  // probe runs, and a reload can follow the first ready report: wait until
  // the same page load has reported ready for 15 s.
  let ready = await receipt("ready", 900_000);
  for (let since = Date.now(); Date.now() - since < 15_000;) {
    await delay(1_000);
    const latest = await receipt("ready", 900_000);
    if (latest.load !== ready.load) {
      ready = latest;
      since = Date.now();
    }
  }
  result.pageLoad = ready.load;
  result.timing.appReadyAtMs = Date.now();
  // The runner builds Hmux and the debug app, then starts it, before this
  // client runs; the smoke records when it began.
  result.timing.buildAndLaunchMs = result.timing.smokeStartedAtMs
    ? result.timing.appReadyAtMs - result.timing.smokeStartedAtMs : null;
  note("app ready", { buildAndLaunchMs: result.timing.buildAndLaunchMs });

  // Fail closed before any agent starts: the backend and every agent's
  // terminal find `claude` the way this login shell does.
  const lookup = spawnSync(environment.SHELL || "/bin/zsh", ["-lc", "command -v claude && claude --version"],
    { env: environment, encoding: "utf8", timeout: 30_000 });
  const [resolved, version] = (lookup.stdout ?? "").trim().split("\n");
  assert.equal(resolved, path.join(home, ".local", "bin", "claude"), "the login shell's claude is not the QA stand-in");
  assert.match(version ?? "", /-dure-qa$/u, "the login shell's claude is not the QA stand-in");

  const setupStartedAt = Date.now();
  const spaceIds = {};
  for (const space of plan.spaces) {
    spaceIds[space.key] = (await dureJson(["client", "space", "create", "--name", space.name])).space.spaceId;
  }
  for (const space of plan.spaces) {
    await dureJson(["client", "project", "add", projectDirectory(space.project), "--space-id", spaceIds[space.key],
      "--register-backend"]);
  }
  for (const project of plan.projects.filter((candidate) => !plan.spaces.some((space) => space.project === candidate.id))) {
    await dureJson(["projects", "register", project.id, "--path", projectDirectory(project.id)]);
  }
  result.spaces = plan.spaces.map((space) => ({ ...space, spaceId: spaceIds[space.key] }));
  result.timing.setupMs = Date.now() - setupStartedAt;
  note("spaces and projects", { spaces: plan.spaces.length, projects: plan.projects.length, ms: result.timing.setupMs });

  const launches = [];
  result.launches = launches;
  // Seeding stops at the first reason seedingStop gives, and says what is in.
  let failed = 0;
  let stop = null;
  const launch = async (agent) => {
    const args = ["run", "--name", agent.name, "--provider", "claude", "--runtime", "terminal",
      "--path", projectDirectory(agent.project), ...(agent.space ? ["--space", spaceIds[agent.space]] : []),
      "--no-parent", "--idempotency-key", `heavy-seed:${proof}:${agent.name}`, "--json", agent.prompt];
    let ran;
    let attempts = 0;
    let ms = 0;
    for (;;) {
      attempts += 1;
      ran = await dure(args);
      ms += ran.ms;
      // Exit 2: the request failed before a receipt confirmed a Run; the
      // same idempotency key resumes that plan.
      if (ran.status !== 2 || attempts >= 4) break;
      await delay(2_000 * attempts);
    }
    const summary = ran.json?.summary ?? {};
    const entry = {
      name: agent.name, role: agent.role, space: agent.space, project: agent.project,
      status: ran.status, attempts, ms: Math.round(ms),
      agentId: summary.agentId ?? null, sessionId: summary.sessionId ?? null, workspaceId: summary.workspaceId ?? null,
      state: summary.state ?? null,
      presentation: summary.presentation?.state ?? summary.presentation ?? null,
      startupGate: summary.startupGate ?? null, error: summary.error ?? (ran.json ? null : ran.stderr.slice(-600)),
    };
    entry.failure = launchFailure(agent, entry);
    launches.push(entry);
    if (entry.failure) {
      failed += 1;
      note("launch failed", { failure: entry.failure });
    }
    stop ??= seedingStop({ failed, startedAtMs: result.timing.seedStartedAtMs, nowMs: Date.now(), config });
    if (launches.length % 25 === 0 || launches.length === plan.agents.length) {
      note("seeding", { started: launches.length, of: plan.agents.length, elapsedMs: Date.now() - result.timing.seedStartedAtMs });
      save();
    }
    return entry;
  };

  // The stand-in then keeps a transcript per session and reports what real
  // Claude reports with it: the conversation it is in, and at Stop that no
  // background task runs on. Without that a finished turn folds as
  // background work and the waiting agents would read as working.
  fs.writeFileSync(path.join(captureRoot, "enable-transcript"), "", { mode: 0o600 });
  result.timing.seedStartedAtMs = Date.now();
  const paned = plan.agents.filter((agent) => agent.space);
  const headless = plan.agents.filter((agent) => !agent.space);
  // The first agent proves the stand-in ran before hundreds follow it.
  const first = await launch(plan.agents[0]);
  assert.ok(first.sessionId, `the first agent did not start: ${JSON.stringify(first)}`);
  await until(() => fs.existsSync(path.join(captureRoot, "provider-sessions", `${first.sessionId}.json`)),
    "the first agent's session did not run the QA stand-in", { timeoutMs: 60_000, intervalMs: 250 });
  // Panes open one at a time, as the app opens a lead's workers.
  for (const agent of paned.slice(plan.agents[0].space ? 1 : 0)) {
    if (stop) break;
    await launch(agent);
  }
  result.timing.panedMs = Date.now() - result.timing.seedStartedAtMs;
  let next = plan.agents[0].space ? 0 : 1;
  await Promise.all(Array.from({ length: Math.min(config.concurrency, headless.length) }, async () => {
    while (!stop && next < headless.length) {
      const agent = headless[next];
      next += 1;
      await launch(agent);
    }
  }));
  result.timing.seedMs = Date.now() - result.timing.seedStartedAtMs;
  result.timing.runs = durationStats(launches.map((entry) => entry.ms));
  result.launchStatuses = launches.reduce((tally, entry) => ({ ...tally, [entry.status]: (tally[entry.status] ?? 0) + 1 }), {});
  // What is in: launched and registered agents by role, and every launch
  // that failed by name. A stopped agent's stand-in ends as its prompt
  // arrives, which the first native run has to prove registers its agent.
  const tallyRoles = (entries) => entries.reduce((tally, entry) => ({ ...tally, [entry.role]: (tally[entry.role] ?? 0) + 1 }), {});
  const registeredLaunches = launches.filter((entry) => entry.agentId && entry.sessionId);
  result.seeding = {
    stoppedEarly: stop,
    launched: tallyRoles(launches),
    registered: tallyRoles(registeredLaunches),
    unregistered: launches.filter((entry) => !entry.agentId || !entry.sessionId).map((entry) => entry.name),
    panesNotOpened: launches.filter((entry) => entry.agentId && entry.sessionId && entry.failure).map((entry) => entry.name),
  };
  for (const entry of launches.filter((candidate) => candidate.failure)) result.failures.push(entry.failure);
  note("seeded", { ms: result.timing.seedMs, statuses: result.launchStatuses, ...result.seeding });
  save();
  if (stop) throw new Error(`seeding stopped early: ${stop}; ${registeredLaunches.length} of ${plan.agents.length} agents registered`);

  // The Host's own account: stopped agents' sessions have exited (or their
  // tombstones are already gone) and the live ones still run.
  const sessionOf = new Map(registeredLaunches.map((entry) => [entry.sessionId, entry]));
  const hostTally = () => {
    const sessions = hostSessions();
    if (!Array.isArray(sessions)) return undefined;
    const seen = new Map(sessions.map((session) => [session.session_id, session.lifecycle]));
    const tally = { live: { running: 0, exited: 0, missing: 0, other: 0 }, stopped: { running: 0, exited: 0, missing: 0, other: 0 } };
    for (const [sessionId, entry] of sessionOf) {
      const lifecycle = seen.get(sessionId);
      const bucket = tally[entry.role === "stopped" ? "stopped" : "live"];
      if (lifecycle === undefined) bucket.missing += 1;
      else if (lifecycle === "running" || lifecycle === "exited") bucket[lifecycle] += 1;
      else bucket.other += 1;
    }
    tally.sessionsInDiscoveryRoot = sessions.length;
    return tally;
  };
  const settleStartedAt = Date.now();
  try {
    result.host = await until(() => {
      const tally = hostTally();
      return tally && tally.stopped.running === 0 && tally.stopped.other === 0 &&
        tally.live.running === registeredLaunches.filter((entry) => entry.role !== "stopped").length ? tally : undefined;
    }, "the Host did not settle", { timeoutMs: 300_000, intervalMs: 2_000 });
  } catch (error) {
    result.host = hostTally() ?? null;
    result.failures.push(`${error.message}: ${JSON.stringify(result.host)}`);
  }
  result.timing.hostSettleMs = Date.now() - settleStartedAt;
  note("host", { ...result.host, ms: result.timing.hostSettleMs });

  const started = {
    idleView: config.idleView,
    activeSpaceId: spaceIds[plan.spaces[0].key],
    spaces: result.spaces.map(({ key, spaceId }) => ({ key, spaceId })),
    agents: registeredLaunches.map(({ agentId, role }) => ({ agentId, role })),
  };
  fs.writeFileSync(path.join(home, `${SEED_STARTED_FILE}.tmp`), JSON.stringify(started), { mode: 0o600 });
  fs.renameSync(path.join(home, `${SEED_STARTED_FILE}.tmp`), path.join(home, SEED_STARTED_FILE));
  const counted = await receipt("counted", 900_000);
  result.timing.countedAtMs = Date.now();
  result.timing.appCountMs = result.timing.countedAtMs - settleStartedAt - result.timing.hostSettleMs;
  result.app = counted;
  // Against what registered: an unregistered agent is already reported by
  // name, and one whose pane did not open works on headless.
  const planned = new Map(plan.agents.map((agent) => [agent.name, agent]));
  result.failures.push(...seedCountFailures(plan, counted.observed, registeredLaunches.map((entry) =>
    ({ ...planned.get(entry.name), space: entry.failure ? null : entry.space }))));
  if (counted.measuredView !== config.idleView) {
    result.failures.push(`the idle windows measure the ${counted.measuredView} view, not ${config.idleView}`);
  }
  const registry = path.join(path.dirname(descriptorPath), "agents.json");
  result.app.agentsJsonBytes = fs.existsSync(registry) ? fs.statSync(registry).size : null;
  const observed = await dure(["client", "observe", "--json"]);
  result.app.savedProjection = observed.json?.presentation
    ? { state: observed.json.presentation.state, spaces: observed.json.presentation.spaces?.length ?? 0,
        panes: observed.json.presentation.spaces?.reduce((total, space) => total + space.panes.length, 0) ?? 0 }
    : { status: observed.status, error: observed.stderr.slice(-600) };
  note("counted", { settled: counted.settled, observed: counted.observed, views: counted.views, failures: result.failures });
  save();

  try {
    const image = "heavy-agent-seed.png";
    captureAppWindow(appWindowId(), path.join(evidence, image));
    fs.copyFileSync(path.join(evidence, image), path.join(artifacts, image));
    result.image = image;
  } catch (error) {
    result.imageError = error instanceof Error ? error.message : String(error);
  }

  // Idle: no client command runs while a window is open. The live agents
  // keep working; nothing else asks the app for anything.
  await delay(10_000);
  const { processId } = JSON.parse(fs.readFileSync(descriptorPath, "utf8"));
  const family = await discoverEnergyFamily(processId);
  const windows = [];
  for (let ordinal = 0; ordinal < config.idleWindows; ordinal += 1) {
    const start = await captureEnergyCounters(family);
    await delay(config.idleSeconds * 1_000);
    const end = await captureEnergyCounters(family);
    windows.push({ ordinal, seconds: Math.round((end.atMs - start.atMs) / 100) / 10, rates: windowRates(start, end) });
    note("idle window", windows.at(-1));
  }
  result.idle = {
    family: family.map(({ role, label }) => ({ role, label })),
    view: counted.measuredView,
    windows,
    mean: meanOf(windows),
    caveat: "The app's cost with its live agents at work: every working stand-in redraws its status line " +
      `8 times a second and reports a tool call every ${config.toolSeconds} s throughout. Debug app and Vite ` +
      "frontend in an off-screen, unfocusable window under the native QA runner. cpuPercent 100 = one core. " +
      "Compare runs on one machine, not across machines.",
  };
  // A page that loaded again since the hold ran its probe again, which
  // switches views: the windows did not measure an idle app.
  const lastReady = await receipt("ready", 5_000);
  if (lastReady.load !== result.pageLoad) result.failures.push("the page reloaded after the seed began; the idle windows are not idle");
  save();

  const perf = await dure(["perf", "report", "--json"], { timeoutMs: 120_000 });
  if (perf.status === 0 && perf.json) {
    fs.writeFileSync(path.join(artifacts, "perf-report.json"), `${JSON.stringify(perf.json, null, 2)}\n`);
    const multiWindow = perf.json.multiWindow ?? {};
    result.perf = {
      complete: multiWindow.complete ?? null,
      windows: multiWindow.windows?.length ?? null,
      totals: multiWindow.totals ?? null,
      render: multiWindow.render ?? null,
      terminalPresentation: multiWindow.terminalPresentation ?? null,
    };
  } else {
    result.perf = { status: perf.status, error: perf.stderr.slice(-600) };
    result.failures.push(`dure perf report failed (${perf.status})`);
  }
  save();
  note("idle", { mean: result.idle.mean, perf: result.perf });

  if (config.holdSeconds > 0) {
    note("holding the seeded app", { seconds: config.holdSeconds, stateRoot });
    await delay(config.holdSeconds * 1_000);
  }
} catch (error) {
  result.error = error instanceof Error ? error.message : String(error);
  save();
  throw error;
}
save();
assert.deepEqual(result.failures, [], result.failures.join("\n"));
console.log(`PASS: the app held ${plan.expected.agents} seeded agents (${plan.expected.working} working, ` +
  `${plan.expected.waiting} waiting, ${plan.expected.stopped} stopped) over ${plan.expected.spaces} Spaces; ` +
  `idle web content ${result.idle.mean.webcontent?.cpuPercent}% of a core`, { artifacts });

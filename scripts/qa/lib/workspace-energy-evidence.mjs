import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { retentionAppFamily } from "./workspace-retention-evidence.mjs";

const execute = promisify(execFile);
const energyPlans = JSON.parse(fs.readFileSync(
  new URL("../../../src/qa/workspacePerformance/energyPlans.json", import.meta.url), "utf8"));
const rusageReader = fileURLToPath(new URL("./process-rusage.py", import.meta.url));
const EDGE = /^energy:(\d+):([a-z_]+):(start|end)$/u;
const COUNTERS = ["cpuNs", "idleWakeups", "interruptWakeups"];

export function energyPlan(phase) {
  assert.ok(Object.hasOwn(energyPlans, phase), `no energy plan for phase ${phase}`);
  return energyPlans[phase];
}

/** The window edge a QA phase names, or undefined for any other phase. */
export function energyEdge(phase) {
  const match = typeof phase === "string" ? phase.match(EDGE) : null;
  return match ? { ordinal: Number(match[1]), mode: match[2], edge: match[3] } : undefined;
}

const PHASES_BEFORE_WINDOWS = new Set(["setup", "initial"]);

/** Where a QA phase stands in the plan; every later phase is larger. */
function energyPosition(phase) {
  const match = phase?.match(/^energy(?:_enter)?:(\d+):[a-z_]+(?::(start|end))?$/u);
  if (match) return Number(match[1]) * 3 + ["", "start", "end"].indexOf(match[2] ?? "");
  return PHASES_BEFORE_WINDOWS.has(phase) ? -1 : Number.POSITIVE_INFINITY;
}

/** Fails when the page started over after an edge was captured. A reloaded page
 * reruns the plan from its first window, which would mix two runs. */
export function assertSameEnergyRun(phase, points) {
  const captured = Math.max(-1, ...points.map(({ ordinal, mode, edge }) =>
    energyPosition(`energy:${ordinal}:${mode}:${edge}`)));
  assert.ok(energyPosition(phase) >= captured, `the QA page restarted during the measurement (now in ${phase})`);
}

const run = async (command, args) => (await execute(command, args, {
  encoding: "utf8", timeout: 5_000, maxBuffer: 4 * 1024 * 1024,
})).stdout;

/** The isolated app's process family (app, WebContent, GPU, networking), as
 * LaunchServices lists it. Looked up once, before the first window. */
export async function discoverEnergyFamily(appPid) {
  return retentionAppFamily(await run("/usr/bin/lsappinfo", ["list"]), appPid)
    .map(({ pid, label, role }) => ({ pid, label, role }));
}

/** Cumulative counters of that family at one instant. */
export async function captureEnergyCounters(family) {
  const counters = JSON.parse(await run("/usr/bin/python3",
    ["-I", rusageReader, ...family.map(({ pid }) => String(pid))]));
  const atMs = Date.now();
  return { atMs, members: family.map((member) => ({ ...member, ...counters[member.pid] })) };
}

const round = (value) => Math.round(value * 10) / 10;

/** Per-role rates between two captures of the same process family. */
export function windowRates(start, end) {
  const elapsedSeconds = (end.atMs - start.atMs) / 1000;
  assert.ok(elapsedSeconds > 0, "energy window has no duration");
  return Object.fromEntries(start.members.map((first) => {
    const last = end.members.find(({ pid }) => pid === first.pid);
    assert.ok(last && last.role === first.role && last.startedAt === first.startedAt,
      `QA process changed during the window: ${first.role}`);
    const delta = (name) => {
      assert.ok(Number.isFinite(first[name]) && last[name] >= first[name], `missing ${name} for ${first.role}`);
      return (last[name] - first[name]) / elapsedSeconds;
    };
    return [first.role, {
      cpuPercent: round(delta("cpuNs") / 1e7),
      interruptWakeupsPerSecond: round(delta("interruptWakeups")),
      idleWakeupsPerSecond: round(delta("idleWakeups")),
    }];
  }));
}

/** The mean of several windows' rates, role by role. */
export function meanOf(windows) {
  const roles = Object.keys(windows[0].rates);
  return Object.fromEntries(roles.map((role) => [role, Object.fromEntries(
    Object.keys(windows[0].rates[role]).map((metric) => [metric,
      round(windows.reduce((total, window) => total + window.rates[role][metric], 0) / windows.length)]),
  )]));
}

/** Rates per planned window and their mean per mode. Fails unless every
 * planned window was bracketed by a start and an end capture, in order. */
export function summarizeEnergy({ points, evidence, plan }) {
  const windows = plan.modes.map((mode, ordinal) => {
    const edge = (name) => points.find((point) => point.ordinal === ordinal && point.edge === name);
    const start = edge("start");
    const end = edge("end");
    assert.ok(start && end, `energy window ${ordinal} (${mode}) was not bracketed`);
    assert.equal(start.mode, mode, `energy window ${ordinal} ran the wrong mode`);
    assert.equal(end.mode, mode, `energy window ${ordinal} ran the wrong mode`);
    // A late start capture shortens the sample. Half a window is still a fair
    // rate; less would count as much as a full one in the mode's mean.
    assert.ok(end.atMs - start.atMs >= plan.windowMs / 2, `energy window ${ordinal} (${mode}) was captured too late`);
    return { ordinal, mode, seconds: round((end.atMs - start.atMs) / 1000), rates: windowRates(start, end),
      facts: evidence.windows.find((window) => window.ordinal === ordinal)?.facts ?? {} };
  });
  const byMode = Object.fromEntries([...new Set(plan.modes)].map((mode) =>
    [mode, meanOf(windows.filter((window) => window.mode === mode))]));
  return { phase: evidence.phase, sessions: evidence.sessions, windows, byMode, counters: COUNTERS,
    caveat: "Debug app and Vite frontend under the native QA runner. Rates are process counters over each window (cpuPercent 100 = one core). Compare modes within one run, not across machines." };
}

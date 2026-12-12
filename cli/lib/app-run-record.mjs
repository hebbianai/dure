// Reads the desktop app's record of its latest two runs, beside `server.json`
// (`src-tauri/src/app_run_record.rs`), so `dure diagnostics` can say how the
// app last ended.

import { uptime } from "node:os";
import { join } from "node:path";
import { iso, processId, readOwnerJson, text, time } from "./owner-record.mjs";
import { processExists } from "./process-exists.mjs";

const RECORD_NAME = "app-runs.json";
const RECORD_SCHEMA_VERSION = 1;
const MAX_REQUESTING_PROCESSES = 12;

const CAUSES = {
  quit: () => "quit in the app",
  restart: () => "restarted itself",
  windows_closed: () => "closed its last window",
  quit_requested: ({ requestedBy: [sender, ...parents] }) => {
    if (!sender) return "quit on request from the system or an unknown process";
    const startedBy = parents.length > 0 ? `, started by ${parents.map(describeProcess).join(", ")}` : "";
    return `quit on request from ${describeProcess(sender)}${startedBy}`;
  },
};

function describeProcess({ name, processId: pid }) {
  return `${name} (pid ${pid})`;
}

function normalizeProcesses(value) {
  if (!Array.isArray(value)) return [];
  return value
    .slice(0, MAX_REQUESTING_PROCESSES)
    .map((entry) => ({ processId: processId(entry?.processId), name: text(entry?.name, 128) }))
    .filter((entry) => entry.processId !== null && entry.name !== null);
}

function normalizeRun(value) {
  const run = {
    processId: processId(value?.processId),
    packageVersion: text(value?.packageVersion, 64),
    startedAtMs: time(value?.startedAtMs),
    exit: null,
  };
  if (run.processId === null || run.startedAtMs === null) return null;
  if (value.exit === undefined || value.exit === null) return run;
  const exitedAtMs = time(value.exit.atMs);
  if (exitedAtMs === null || !Object.hasOwn(CAUSES, value.exit.cause)) return null;
  return {
    ...run,
    exit: {
      cause: value.exit.cause,
      exitedAtMs,
      requestedBy: normalizeProcesses(value.exit.requestedBy),
    },
  };
}

/** A process id from before the last boot can belong to any process now. */
function isRunning(run, { app, isAlive, bootedAtMs }) {
  if (run.exit !== null) return false;
  if (app.state === "running" && app.processId === run.processId) return true;
  return run.startedAtMs >= bootedAtMs && isAlive(run.processId);
}

/**
 * How the app last ended, or null when nothing is known. `app` is the result of
 * `inspectAppRuntime`. While the latest run is going, that is the run before it.
 */
export function inspectAppExit({
  controlDirectory,
  app,
  isAlive = processExists,
  bootedAtMs = Date.now() - uptime() * 1000,
}) {
  const runs = readOwnerJson(join(controlDirectory, RECORD_NAME));
  if (runs?.schemaVersion !== RECORD_SCHEMA_VERSION) return null;
  const latest = normalizeRun(runs.latest);
  const ended = latest && isRunning(latest, { app, isAlive, bootedAtMs }) ? normalizeRun(runs.previous) : latest;
  if (!ended) return null;
  const { exit, ...run } = ended;
  return { ...run, ...(exit ?? { cause: "unrecorded", exitedAtMs: null, requestedBy: [] }) };
}

export function formatAppExitLines(lastExit) {
  if (lastExit === undefined) return [];
  if (lastExit === null) return ["  last_exit: none recorded"];
  const version = lastExit.packageVersion ? `version ${lastExit.packageVersion}, ` : "";
  const identity = `(${version}pid ${lastExit.processId})`;
  if (lastExit.cause === "unrecorded") {
    return [
      `  last_exit: ended without an exit record (it was killed, crashed or lost power); started ${iso(lastExit.startedAtMs)} ${identity}`,
    ];
  }
  return [`  last_exit: ${CAUSES[lastExit.cause](lastExit)} at ${iso(lastExit.exitedAtMs)} ${identity}`];
}

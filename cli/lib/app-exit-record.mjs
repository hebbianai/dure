// Reads the record the desktop app leaves beside `server.json` when it ends
// (`src-tauri/src/app_exit_record.rs`), so `dure diagnostics` can say why.

import { join } from "node:path";
import { iso, processId, readOwnerJson, text, time } from "./owner-record.mjs";
import { processExists } from "./process-exists.mjs";

const RECORD_NAME = "app-exit.json";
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

function normalizeRecord(value) {
  if (value?.schemaVersion !== RECORD_SCHEMA_VERSION || !Object.hasOwn(CAUSES, value.cause)) return null;
  const record = {
    cause: value.cause,
    processId: processId(value.processId),
    packageVersion: text(value.packageVersion, 64),
    exitedAtMs: time(value.exitedAtMs),
    requestedBy: normalizeProcesses(value.requestedBy),
  };
  return record.processId === null || record.exitedAtMs === null ? null : record;
}

/**
 * How the app last ended, or null when nothing is known. `app` is the result of
 * `inspectAppRuntime`: its descriptor outlives the app, so a dead process that
 * the record does not name ended without writing one.
 */
export function inspectAppExit({ controlDirectory, app, isAlive = processExists }) {
  const record = normalizeRecord(readOwnerJson(join(controlDirectory, RECORD_NAME)));
  const lastProcessId = processId(app.processId);
  if (lastProcessId === null || record?.processId === lastProcessId || isAlive(lastProcessId)) return record;
  return {
    cause: "unrecorded",
    processId: lastProcessId,
    packageVersion: text(app.packageVersion, 64),
    exitedAtMs: null,
    requestedBy: [],
  };
}

export function formatAppExitLines(lastExit) {
  if (lastExit === undefined) return [];
  if (lastExit === null) return ["  last_exit: none recorded"];
  const version = lastExit.packageVersion ? `version ${lastExit.packageVersion}, ` : "";
  const identity = `(${version}pid ${lastExit.processId})`;
  if (lastExit.cause === "unrecorded") {
    return [`  last_exit: ended without an exit record: killed, crashed, or a version that keeps none ${identity}`];
  }
  return [`  last_exit: ${CAUSES[lastExit.cause](lastExit)} at ${iso(lastExit.exitedAtMs)} ${identity}`];
}

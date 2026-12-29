/**
 * When an open desktop app should replace the running local backend.
 *
 * On a Mac, macOS lets a session reach the local network only as the app
 * process behind the backend that started it. When that process is gone, new
 * sessions stay cut off until a backend of the running app takes over (#4060).
 *
 * On macOS and Linux, a backend that an agent's CLI started inherits the
 * managed session's lowered priority; once the desktop app opens, it replaces
 * that backend with one at normal priority (#4860).
 *
 * The app names itself when it runs this CLI. The note is a file of its own and
 * not a field of the backend's descriptor, so an older Dure never reads it.
 */
import { getPriority } from "node:os";
import { join } from "node:path";
import { pruneOwnerCacheFiles, readOwnerCacheJson, writeOwnerCacheJson } from "./owner-cache-file.mjs";
import { processId } from "./owner-record.mjs";
import { processExists } from "./process-exists.mjs";
import { spawnSync } from "./program-launch.mjs";

export const APP_PROCESS_ENVIRONMENT = "DURE_APP_PROCESS_ID";
/** Set by the app once it is open: it does not wait for a new backend before
 * that, as one takes seconds to start. */
export const APP_IS_OPEN_ENVIRONMENT = "DURE_APP_IS_OPEN";
const MAX_NOTE_BYTES = 4 * 1024;
const NOTE_NAME = /^(\d+)\.json$/;

const notePath = (root, backend) => join(root, "cache", "backend-app", `${backend}.json`);

/** When the process with this ID started, null when there is none, undefined
 * when `ps` did not say. With the ID it names one process, also after macOS
 * gave the ID to another. */
function startOf(pid) {
  const result = spawnSync("/bin/ps", ["-o", "lstart=", "-p", String(pid)], {
    encoding: "utf8",
    env: { LC_ALL: "C", TZ: "UTC" },
    timeout: 2_000,
  });
  if (result.error || result.signal) return undefined;
  return result.stdout.trim() || null;
}

/** The process ID of the app that runs this CLI; null outside of one. */
function callingApp(environment, platform) {
  return platform === "darwin" || platform === "linux"
    ? processId(Number(environment[APP_PROCESS_ENVIRONMENT]))
    : null;
}

function processPriority(pid) {
  const numeric = processId(pid);
  if (numeric === null) return undefined;
  try {
    return getPriority(numeric);
  } catch {
    return undefined;
  }
}

/** Whether `backend` runs at a lowered scheduling priority compared to normal
 * (and compared to the calling app, so a deliberately reniced app does not
 * churn its own backend). */
function backendHasLoweredPriority(backend, app) {
  const backendPriority = processPriority(backend);
  if (backendPriority === undefined || backendPriority <= 0) return false;
  const appPriority = processPriority(app);
  return appPriority === undefined || backendPriority > Math.max(0, appPriority);
}

/** Notes that the app behind this CLI started the backend `started` (from
 * `spawnService`), and returns that. It is done at its start: the app may quit,
 * or another CLI may put this backend in place, before it is ready. */
export function noteAppStart(root, environment, started, platform = process.platform) {
  const app = platform === "darwin" ? callingApp(environment, platform) : null;
  const backend = processId(started.processId);
  if (app === null || backend === null) return started;
  const [backendStartedAt, appStartedAt] = [startOf(backend), startOf(app)];
  if (!backendStartedAt || appStartedAt === undefined) return started;
  try {
    const path = notePath(root, backend);
    writeOwnerCacheJson(path, { schemaVersion: 1, backendStartedAt, app, appStartedAt }, MAX_NOTE_BYTES);
    pruneOwnerCacheFiles(path, (name) => {
      const noted = NOTE_NAME.exec(name)?.[1];
      return noted !== undefined && !processExists(Number(noted));
    }, Date.now());
  } catch {
    // Without the note this backend stays when the app opens again, as before.
  }
  return started;
}

/** Whether an open app asks and the backend process `backend` should be
 * replaced: on macOS and Linux when the backend runs at a lowered priority, and
 * on macOS also when the app process that started it is gone. A normal-priority
 * backend that something else started, such as a CLI in a terminal, has no note
 * and is not one of these. */
export function appThatStartedItIsGone(root, backend, environment, platform = process.platform) {
  const app = callingApp(environment, platform);
  if (!environment[APP_IS_OPEN_ENVIRONMENT] || app === null) return false;
  if (backendHasLoweredPriority(backend, app)) return true;
  if (platform !== "darwin") return false;
  const note = readOwnerCacheJson(notePath(root, backend), MAX_NOTE_BYTES);
  const notedApp = processId(note?.app);
  if (note?.schemaVersion !== 1 || notedApp === null || note.backendStartedAt !== startOf(backend)) return false;
  // It was gone already when the backend started.
  if (note.appStartedAt === null) return true;
  const startedAt = startOf(notedApp);
  return startedAt !== undefined && startedAt !== note.appStartedAt;
}

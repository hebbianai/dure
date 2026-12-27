/**
 * Which app process started the local backend, on a Mac. macOS lets a session
 * reach the local network only as the app process behind the backend that
 * started it. When that process is gone, new sessions stay cut off until a
 * backend of the running app takes over (#4060).
 *
 * The app names itself when it runs this CLI. The note is a file of its own and
 * not a field of the backend's descriptor, so an older Dure never reads it.
 */
import { join } from "node:path";
import { readOwnerCacheJson, writeOwnerCacheJson } from "./owner-cache-file.mjs";
import { processId } from "./owner-record.mjs";
import { spawnSync } from "./program-launch.mjs";

export const APP_PROCESS_ENVIRONMENT = "DURE_APP_PROCESS_ID";
/** Set by the app once it is open: it does not wait for a new backend before
 * that, as one takes seconds to start. */
export const APP_IS_OPEN_ENVIRONMENT = "DURE_APP_IS_OPEN";
const MAX_NOTE_BYTES = 4 * 1024;

const notePath = (root) => join(root, "cache", "local-backend", "started-by-app.json");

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

/** The app that runs this CLI, as it named itself; null outside of one. */
function callingApp(environment, platform) {
  if (platform !== "darwin") return null;
  const pid = processId(Number(environment[APP_PROCESS_ENVIRONMENT]));
  const startedAt = pid && startOf(pid);
  return startedAt ? { pid, startedAt } : null;
}

/** Notes that the app behind this CLI started the backend of `descriptor`, when
 * it is the one that `started` (from `spawnService`) is. */
export function noteAppStart(root, started, descriptor, environment, platform = process.platform) {
  if (!descriptor || started.processId !== descriptor.processId) return;
  const app = callingApp(environment, platform);
  if (!app) return;
  try {
    writeOwnerCacheJson(
      notePath(root),
      { schemaVersion: 1, backend: { processId: descriptor.processId, generation: descriptor.generation }, app },
      MAX_NOTE_BYTES,
    );
  } catch {
    // Without the note this backend stays when the app opens again, as before.
  }
}

/** Whether an open app activates the backend of `descriptor`, and the app
 * process that started it is gone. A backend that something else started, such as a CLI
 * in a terminal, has no note and is not one of these. */
export function appThatStartedItIsGone(root, descriptor, environment, platform = process.platform) {
  if (!environment[APP_IS_OPEN_ENVIRONMENT] || !callingApp(environment, platform)) return false;
  const note = readOwnerCacheJson(notePath(root), MAX_NOTE_BYTES);
  const pid = processId(note?.app?.pid);
  if (
    note?.schemaVersion !== 1 || pid === null || typeof note.app.startedAt !== "string" ||
    note.backend?.processId !== descriptor.processId || note.backend.generation !== descriptor.generation
  ) return false;
  const startedAt = startOf(pid);
  return startedAt !== undefined && startedAt !== note.app.startedAt;
}

/**
 * How the CLI waits for a control plane it started (local-backend.mjs) to
 * answer. A slower machine's new control plane can take longer than 4 s to
 * open or migrate its store (#1976), so the wait lasts until 4 s after that
 * process was last seen running, and 15 s in all. One that exits because
 * another process holds its generation leaves that owner 4 s to answer. The
 * app gives `dure backend activate` 30 s in all.
 */
export const SERVICE_POLL_MS = 40;
const EXITED_SERVICE_READY_MS = 4_000;
const SERVICE_READY_MS = 15_000;

export function wait(durationMs) {
  return new Promise((resolve) => setTimeout(resolve, durationMs));
}

/** `{ running }` for a spawned `child`: whether its process still runs. */
export function startedProcess(child) {
  let running = true;
  const stopped = () => {
    running = false;
  };
  child.on("error", stopped);
  child.on("exit", stopped);
  return { running: () => running };
}

/** What `observe` returns once it returns a service, or null when the one
 * `started` (from `startedProcess`) is still not ready at its deadline. */
export async function untilServiceReady(
  started,
  observe,
  { now = Date.now, sleep = wait } = {},
) {
  const startedAtMs = now();
  let runningAtMs = startedAtMs;
  for (;;) {
    await sleep(SERVICE_POLL_MS);
    if (started.running()) runningAtMs = now();
    const service = await observe();
    if (service) return service;
    const nowMs = now();
    if (
      nowMs - runningAtMs >= EXITED_SERVICE_READY_MS ||
      nowMs - startedAtMs >= SERVICE_READY_MS
    ) {
      return null;
    }
  }
}

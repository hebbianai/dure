/**
 * How the CLI waits for a control plane it started (local-backend.mjs) to
 * answer. A slower machine's new control plane can take longer than 4 s to
 * open or migrate its store (#1976), so the wait lasts until 4 s after that
 * process was last seen running, and 15 s in all. One that exits because
 * another process holds its generation leaves that owner 4 s to answer. The
 * app gives `dure backend activate` 30 s in all. A serve that exits with the
 * generation-running status (#2119) lost to a live owner that may still be
 * migrating, so it waits the full 15 s, as it would for a running process.
 */
import { readFileSync } from "node:fs";

export const SERVICE_POLL_MS = 40;
/** How long a backend has to answer before it counts as silent. One that hung
 * still accepts the connection and never answers, so without a limit of its
 * own the CLI would wait out the profile's, far past the app's 30 s. Silence
 * proves nothing by itself: whatever follows needs the generation lock. */
export const SERVICE_ANSWER_MS = 3_000;
const EXITED_SERVICE_READY_MS = 4_000;
const SERVICE_READY_MS = 15_000;
/** What `dure-control-plane serve` exits with when its generation already
 * runs under another process. dure-app-protocol embeds the same integer. */
export const GENERATION_RUNNING_STATUS = JSON.parse(
  readFileSync(new URL("./service-generation-running-status.json", import.meta.url), "utf8"),
);

export function wait(durationMs) {
  return new Promise((resolve) => setTimeout(resolve, durationMs));
}

/** The `startedProcess` of a service that ran before this CLI came. */
export const ALREADY_RUNNING = Object.freeze({ exitStatus: () => null, running: () => true });

/** `{ running, exitStatus }` for a spawned `child`: whether its process still
 * runs, and the status it exited with (null while it runs or if it never
 * started). */
export function startedProcess(child) {
  let running = true;
  let exitStatus = null;
  const stopped = () => {
    running = false;
  };
  child.on("error", stopped);
  child.on("exit", (code) => {
    stopped();
    exitStatus = code;
  });
  return { exitStatus: () => exitStatus, running: () => running };
}

/** What `observe` returns once it returns a service, or null when the one
 * `started` (from `startedProcess`) is still not ready at its deadline.
 * `observe` is given `remainingMs()`, what is left of the longest wait. */
export async function untilServiceReady(
  started,
  observe,
  { now = Date.now, sleep = wait } = {},
) {
  const startedAtMs = now();
  let runningAtMs = startedAtMs;
  const ownerHeld = () => started.exitStatus?.() === GENERATION_RUNNING_STATUS;
  const remainingMs = () => Math.max(1, startedAtMs + SERVICE_READY_MS - now());
  for (;;) {
    await sleep(SERVICE_POLL_MS);
    if (started.running()) runningAtMs = now();
    const service = await observe(remainingMs);
    if (service) return service;
    const nowMs = now();
    if (
      nowMs - startedAtMs >= SERVICE_READY_MS ||
      (!ownerHeld() && nowMs - runningAtMs >= EXITED_SERVICE_READY_MS)
    ) {
      return null;
    }
  }
}

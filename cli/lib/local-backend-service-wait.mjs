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
import { randomUUID } from "node:crypto";
import { closeSync, openSync, readFileSync, readSync, unlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { spawn } from "./program-launch.mjs";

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
export const ALREADY_RUNNING = Object.freeze({
  exitStatus: () => null, running: () => true, startFailure: () => null,
});

const START_REPORT_BYTES = 4_096;
const START_FAILURE = /^dure-control-plane: (.+)$/mu;

/** A file to give a new service as its stderr, which says there why it could
 * not start. It has no name any more, so nothing is left of it, and a service
 * that did start lets go of it. Null when it can't be made. */
export function openStartReport(directory = tmpdir()) {
  const path = join(directory, `dure-backend-start-${randomUUID()}`);
  try {
    const descriptor = openSync(path, "wx+", 0o600);
    unlinkSync(path);
    return descriptor;
  } catch {
    return null;
  }
}

function takeStartFailure(report) {
  try {
    const bytes = Buffer.alloc(START_REPORT_BYTES);
    const text = bytes.toString("utf8", 0, readSync(report, bytes, 0, bytes.length, 0));
    return START_FAILURE.exec(text)?.[1].replace(/\p{C}+/gu, " ").trim().slice(0, 300) || null;
  } catch {
    return null;
  } finally {
    closeSync(report);
  }
}

/** `{ processId, running, exitStatus, startFailure }` for a spawned `child`:
 * its process, whether that still runs, the status it exited with (null while
 * it runs or if it never started), and why it says in its `report` (from
 * `openStartReport`) that it could not start. One whose generation another
 * process runs has no failure. */
export function startedProcess(child, report = null) {
  let running = true;
  let exitStatus = null;
  let startFailure = null;
  const stopped = () => {
    running = false;
    if (report !== null) startFailure = takeStartFailure(report);
    report = null;
  };
  child.on("error", stopped);
  child.on("exit", (code) => {
    stopped();
    exitStatus = code;
  });
  return {
    processId: child.pid,
    exitStatus: () => exitStatus,
    running: () => running,
    startFailure: () => (exitStatus === GENERATION_RUNNING_STATUS ? null : startFailure),
  };
}

/** Starts a service that outlives this CLI; its `startedProcess`. */
export function spawnService(executable, argv, options) {
  const report = openStartReport();
  const child = spawn(executable, argv, {
    ...options, detached: true, stdio: ["ignore", "ignore", report ?? "ignore"], windowsHide: true,
  });
  child.unref();
  return startedProcess(child, report);
}

/** Why the service that `started` could not start. Nothing is said to have
 * failed once another start changed the descriptor this one set out from:
 * that one is what runs, and the next command joins it. */
export function startFailure(started, descriptorBefore, descriptorNow) {
  return isDeepStrictEqual(descriptorBefore, descriptorNow) ? started.startFailure() : null;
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

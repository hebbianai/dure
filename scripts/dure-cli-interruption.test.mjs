// What ends a CLI command that reads or waits (#3902) and tears down owned
// child process groups on timeout, abort, or termination signal (#4912).
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { runBoundedCommand } from "../cli/lib/bounded-command.mjs";
import { beforeSignalEnds, captureInterruption } from "../cli/lib/process-interrupt.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

const ENDING = ["SIGINT", "SIGTERM", "SIGHUP"];
const CLEANUP_SIGNALS = process.platform === "win32" ? ENDING : [...ENDING, "SIGALRM"];
const unix = process.platform !== "win32";
const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const moduleUrl = new URL("../cli/lib/process-interrupt.mjs", import.meta.url).href;

const cleanups = [];
afterEach(() => {
  for (const clean of cleanups.splice(0).reverse()) clean();
});

function scratch() {
  const root = mkdtempSync(join(tmpdir(), "dure-interrupt-"));
  cleanups.push(() => rmSync(root, { recursive: true, force: true }));
  return root;
}

function processAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
  } catch {
    return false;
  }
  // On Linux containers where PID 1 does not reap reparented grandchildren,
  // a SIGKILLed descendant remains in zombie ('Z') state while kill(pid, 0) succeeds.
  if (process.platform === "linux") {
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
      const end = stat.lastIndexOf(")");
      if (end !== -1 && stat[end + 2] === "Z") return false;
    } catch {
      return false;
    }
  }
  return true;
}

function readPositivePid(path) {
  if (!existsSync(path)) return null;
  const parsed = Number(readFileSync(path, "utf8").trim());
  return Number.isInteger(parsed) && parsed > 0 ? parsed : null;
}

function trackPid(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return;
  cleanups.push(() => {
    try {
      process.kill(pid, "SIGKILL");
    } catch {}
  });
}

async function waitForPid(path, timeoutMs = 10_000) {
  let pid = null;
  await waitUntil(() => {
    pid = readPositivePid(path);
    return pid !== null;
  }, timeoutMs);
  trackPid(pid);
  return pid;
}

async function waitUntil(condition, timeoutMs = 10_000) {
  const deadline = Date.now() + timeoutMs;
  while (!condition()) {
    if (Date.now() > deadline) throw new Error("condition not reached");
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

/** The listeners `act` adds to the process, by signal, as the process holds
 * them: one registered with `once` is a wrapper that names its `listener`.
 * Nothing is emitted: a test calls the one it means, as the signal would. */
function added(act) {
  const before = new Map(ENDING.map((signal) => [signal, process.rawListeners(signal)]));
  const result = act();
  const listeners = Object.fromEntries(ENDING.map((signal) =>
    [signal, process.rawListeners(signal).filter((listener) => !before.get(signal).includes(listener))]));
  return { result, listeners };
}

describe("captureInterruption", () => {
  it("aborts at Ctrl-C, hears nothing else, and leaves a second Ctrl-C to end the process", () => {
    const before = process.listenerCount("SIGINT");
    const { result: interruption, listeners } = added(() => captureInterruption());
    expect(ENDING.map((signal) => listeners[signal].length)).toEqual([1, 0, 0]);
    expect(interruption.interrupted()).toBe(false);
    // Registered once: the process drops it as it runs.
    expect(listeners.SIGINT[0].listener).toBeTypeOf("function");
    listeners.SIGINT[0]("SIGINT");
    expect(interruption.signal.aborted).toBe(true);
    expect(interruption.interrupted()).toBe(true);
    expect(interruption.by()).toBe("SIGINT");
    expect(process.listenerCount("SIGINT")).toBe(before);
    interruption.dispose();
    expect(process.listenerCount("SIGINT")).toBe(before);
  });

  it.each(ENDING)("a command that takes something back hears %s, and a repeated one, until it is done", (signal) => {
    const before = ENDING.map((name) => process.listenerCount(name));
    const { result: interruption, listeners } = added(() => captureInterruption({ takesBack: true }));
    expect(ENDING.map((name) => listeners[name].length)).toEqual([1, 1, 1]);
    // Not registered once: it stays for the next signal.
    for (const name of ENDING) expect(listeners[name][0].listener).toBeUndefined();
    listeners[signal][0](signal);
    expect(interruption.signal.aborted).toBe(true);
    expect(interruption.by()).toBe(signal);
    expect(ENDING.map((name) => process.listenerCount(name))).toEqual(before.map((count) => count + 1));
    // A second one changes nothing, and names nothing new.
    listeners.SIGINT[0]("SIGINT");
    expect(interruption.by()).toBe(signal);
    interruption.dispose();
    expect(ENDING.map((name) => process.listenerCount(name))).toEqual(before);
  });
});

describe("beforeSignalEnds and owned child process groups", () => {
  it("shares one listener per signal across multiple cleanup owners, including duplicate callbacks", () => {
    const before = CLEANUP_SIGNALS.map((name) => process.listenerCount(name));
    const shared = () => {};
    const stopFirst = beforeSignalEnds(shared);
    const stopSecond = beforeSignalEnds(shared);
    try {
      expect(CLEANUP_SIGNALS.map((name) => process.listenerCount(name))).toEqual(
        before.map((count) => count + 1),
      );
      stopFirst();
      // Stopping once is idempotent and keeps the shared listener while the second registration remains.
      stopFirst();
      expect(CLEANUP_SIGNALS.map((name) => process.listenerCount(name))).toEqual(
        before.map((count) => count + 1),
      );
    } finally {
      stopFirst();
      stopSecond();
    }
    expect(CLEANUP_SIGNALS.map((name) => process.listenerCount(name))).toEqual(before);
  });

  it("yields SIGINT to captureInterruption while still keeping signal cleanups registered", () => {
    const before = CLEANUP_SIGNALS.map((name) => process.listenerCount(name));
    const cleanUp = () => {
      throw new Error("should not run when captureInterruption owns SIGINT");
    };
    const stop = beforeSignalEnds(cleanUp);
    const interruption = captureInterruption();
    try {
      const sigintListeners = process.rawListeners("SIGINT");
      // beforeSignalEnds prepends endOnSignal; calling it while captureInterruption is active is a no-op.
      expect(() => sigintListeners[0]("SIGINT")).not.toThrow();
      expect(interruption.interrupted()).toBe(false);
      // Cleanup listeners stay attached on all CLEANUP_SIGNALS alongside captureInterruption's SIGINT.
      expect(CLEANUP_SIGNALS.map((name) => process.listenerCount(name))).toEqual(
        CLEANUP_SIGNALS.map((name, i) => before[i] + (name === "SIGINT" ? 2 : 1)),
      );
    } finally {
      interruption.dispose();
      stop();
    }
    expect(CLEANUP_SIGNALS.map((name) => process.listenerCount(name))).toEqual(before);
  });

  it.skipIf(!unix).each(["SIGALRM", "SIGTERM"])(
    "runs all registered beforeSignalEnds cleanups on %s before terminating",
    async (signal) => {
      const root = scratch();
      const readyFile = join(root, "ready");
      const readyTmp = join(root, "ready.tmp");
      const logFile = join(root, "log");
      const child = spawn(
        process.execPath,
        [
          "--input-type=module",
          "-e",
          `
            import { appendFileSync, renameSync, writeFileSync } from "node:fs";
            import { beforeSignalEnds } from ${JSON.stringify(moduleUrl)};
            beforeSignalEnds(() => appendFileSync(${JSON.stringify(logFile)}, "first\\n"));
            beforeSignalEnds(() => appendFileSync(${JSON.stringify(logFile)}, "second\\n"));
            writeFileSync(${JSON.stringify(readyTmp)}, "ok");
            renameSync(${JSON.stringify(readyTmp)}, ${JSON.stringify(readyFile)});
            setTimeout(() => {}, 30_000);
          `,
        ],
        { stdio: "ignore" },
      );
      const exited = new Promise((resolve) =>
        child.once("exit", (code, sig) => resolve({ code, sig })),
      );
      trackPid(child.pid);
      await waitUntil(() => existsSync(readyFile));
      process.kill(child.pid, signal);
      expect(await exited).toEqual({ code: null, sig: signal });
      expect(readFileSync(logFile, "utf8").trim().split("\n")).toEqual(["first", "second"]);
    },
  );

  it.skipIf(!unix)(
    "kills owned children before running earlier-registered beforeSignalEnds cleanups",
    async () => {
      const root = scratch();
      const readyFile = join(root, "ready");
      const readyTmp = join(root, "ready.tmp");
      const orderFile = join(root, "order");
      const child = spawn(
        process.execPath,
        [
          "--input-type=module",
          "-e",
          `
            import { appendFileSync, renameSync, writeFileSync } from "node:fs";
            import { beforeSignalEnds, trackOwnedChild } from ${JSON.stringify(moduleUrl)};
            // Register non-child cleanup first (as pinned SSH material does before spawning ssh).
            beforeSignalEnds(() => appendFileSync(${JSON.stringify(orderFile)}, "cleanup\\n"));
            trackOwnedChild({
              exitCode: null,
              signalCode: null,
              kill() { appendFileSync(${JSON.stringify(orderFile)}, "kill-child\\n"); },
            }, false);
            writeFileSync(${JSON.stringify(readyTmp)}, "ok");
            renameSync(${JSON.stringify(readyTmp)}, ${JSON.stringify(readyFile)});
            setTimeout(() => {}, 30_000);
          `,
        ],
        { stdio: "ignore" },
      );
      const exited = new Promise((resolve) =>
        child.once("exit", (code, sig) => resolve({ code, sig })),
      );
      trackPid(child.pid);
      await waitUntil(() => existsSync(readyFile));
      process.kill(child.pid, "SIGTERM");
      expect(await exited).toEqual({ code: null, sig: "SIGTERM" });
      expect(readFileSync(orderFile, "utf8").trim().split("\n")).toEqual([
        "kill-child",
        "cleanup",
      ]);
    },
  );

  it.skipIf(!unix).each(["timeout", "abort", "output_limit"])(
    "runBoundedCommand kills both child and grandchild process group on %s",
    async (trigger) => {
      const root = scratch();
      const gcPidFile = join(root, "gc.pid");
      const gcPidTmp = join(root, "gc.pid.tmp");
      const script = join(root, "spawn-grandchild.mjs");
      writeFileSync(
        script,
        `
          import { spawn } from "node:child_process";
          import { renameSync, writeFileSync } from "node:fs";
          const gc = spawn(process.execPath, ["-e", "setTimeout(() => {}, 30_000)"], { stdio: "ignore" });
          writeFileSync(${JSON.stringify(gcPidTmp)}, String(gc.pid));
          renameSync(${JSON.stringify(gcPidTmp)}, ${JSON.stringify(gcPidFile)});
          if (${JSON.stringify(trigger === "output_limit")}) {
            process.stdout.write("x".repeat(256));
          }
          setTimeout(() => {}, 30_000);
        `,
      );
      const controller = new AbortController();
      const pending = runBoundedCommand([process.execPath, script], {
        timeoutMs: trigger === "timeout" ? 2_500 : 15_000,
        maxCaptureBytes: trigger === "output_limit" ? 32 : 1024 * 1024,
        signal: controller.signal,
      });
      const gcPid = await waitForPid(gcPidFile);
      if (trigger === "abort") controller.abort();
      const result = await pending;
      expect(result.kind).toBe(
        trigger === "timeout" ? "timeout" : trigger === "abort" ? "aborted" : "output_limit",
      );
      await waitUntil(() => !processAlive(gcPid), 5_000);
      expect(processAlive(gcPid)).toBe(false);
    },
  );

  it.skipIf(!unix)(
    "runBoundedCommand settles promptly on timeout even when a detached grandchild keeps stdout open",
    async () => {
      const root = scratch();
      const gcPidFile = join(root, "detached-gc.pid");
      const gcPidTmp = join(root, "detached-gc.pid.tmp");
      const script = join(root, "spawn-detached-grandchild.mjs");
      writeFileSync(
        script,
        `
          import { spawn } from "node:child_process";
          import { renameSync, writeFileSync } from "node:fs";
          const gc = spawn(process.execPath, ["-e", "setTimeout(() => {}, 30_000)"], {
            detached: true,
            stdio: ["ignore", 1, 2],
          });
          gc.unref();
          writeFileSync(${JSON.stringify(gcPidTmp)}, String(gc.pid));
          renameSync(${JSON.stringify(gcPidTmp)}, ${JSON.stringify(gcPidFile)});
          setTimeout(() => {}, 30_000);
        `,
      );
      const started = Date.now();
      const pending = runBoundedCommand([process.execPath, script], { timeoutMs: 2_000 });
      await waitForPid(gcPidFile);
      const result = await pending;
      expect(result.kind).toBe("timeout");
      // Settled right after the 2 s timeout rather than waiting for the 30 s detached grandchild.
      expect(Date.now() - started).toBeLessThan(10_000);
    },
  );

  it.skipIf(!unix).each(["SIGALRM", "SIGTERM"])(
    "dure ls killed by %s terminates its hmux child and grandchild process group",
    async (signal) => {
      const root = scratch();
      const home = join(root, "home");
      const discovery = join(root, "discovery");
      mkdirSync(home, { mode: 0o700 });
      mkdirSync(discovery, { mode: 0o700 });
      const hmuxPidFile = join(root, "hmux.pid");
      const hmuxPidTmp = join(root, "hmux.pid.tmp");
      const grandchildPidFile = join(root, "grandchild.pid");
      const grandchildPidTmp = join(root, "grandchild.pid.tmp");
      const fakeHmuxScript = join(root, "fake-hmux.mjs");
      writeFileSync(
        fakeHmuxScript,
        `
          import { spawn } from "node:child_process";
          import { renameSync, writeFileSync } from "node:fs";
          const gc = spawn(process.execPath, ["-e", "setTimeout(() => {}, 30_000)"], { stdio: "ignore" });
          writeFileSync(${JSON.stringify(grandchildPidTmp)}, String(gc.pid));
          renameSync(${JSON.stringify(grandchildPidTmp)}, ${JSON.stringify(grandchildPidFile)});
          writeFileSync(${JSON.stringify(hmuxPidTmp)}, String(process.pid));
          renameSync(${JSON.stringify(hmuxPidTmp)}, ${JSON.stringify(hmuxPidFile)});
          setTimeout(() => {}, 30_000);
        `,
      );
      const fakeHmux = join(root, "fake-hmux");
      writeFileSync(
        fakeHmux,
        '#!/bin/sh\nexec "$TEST_NODE" "$TEST_HMUX_SCRIPT" "$@"\n',
        { mode: 0o755 },
      );
      const dure = spawn(process.execPath, [cliPath, "ls", "--deadline-ms", "10000"], {
        env: scriptTestEnvironment({
          HOME: home,
          DURE_HOME: home,
          HMUX_DISCOVERY_ROOT: discovery,
          DURE_HMUX_BIN: fakeHmux,
          DURE_HMUX_RUNTIME_BIN: fakeHmux,
          TEST_NODE: process.execPath,
          TEST_HMUX_SCRIPT: fakeHmuxScript,
        }),
        stdio: "ignore",
      });
      const exited = new Promise((resolve) =>
        dure.once("exit", (code, sig) => resolve({ code, sig })),
      );
      trackPid(dure.pid);
      const hmuxPid = await waitForPid(hmuxPidFile);
      const grandchildPid = await waitForPid(grandchildPidFile);
      process.kill(dure.pid, signal);
      expect(await exited).toEqual({ code: null, sig: signal });
      await waitUntil(() => !processAlive(hmuxPid) && !processAlive(grandchildPid), 5_000);
      expect(processAlive(hmuxPid)).toBe(false);
      expect(processAlive(grandchildPid)).toBe(false);
    },
  );
});

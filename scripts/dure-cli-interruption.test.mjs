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
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function trackPid(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return;
  cleanups.push(() => {
    try {
      process.kill(pid, "SIGKILL");
    } catch {}
  });
}

async function waitUntil(condition, timeoutMs = 5_000) {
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
  it("shares one listener per signal across multiple cleanup owners and releases cleanly", () => {
    const before = CLEANUP_SIGNALS.map((name) => process.listenerCount(name));
    const stopFirst = beforeSignalEnds(() => {});
    const stopSecond = beforeSignalEnds(() => {});
    try {
      expect(CLEANUP_SIGNALS.map((name) => process.listenerCount(name))).toEqual(
        before.map((count) => count + 1),
      );
      stopFirst();
      // Stopping once is idempotent and keeps the shared listener while another owner remains.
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

  it.skipIf(!unix).each(["SIGALRM", "SIGTERM"])(
    "runs all registered beforeSignalEnds cleanups on %s before terminating",
    async (signal) => {
      const root = scratch();
      const readyFile = join(root, "ready");
      const logFile = join(root, "log");
      const child = spawn(
        process.execPath,
        [
          "--input-type=module",
          "-e",
          `
            import { appendFileSync, writeFileSync } from "node:fs";
            import { beforeSignalEnds } from ${JSON.stringify(moduleUrl)};
            beforeSignalEnds(() => appendFileSync(${JSON.stringify(logFile)}, "first\\n"));
            beforeSignalEnds(() => appendFileSync(${JSON.stringify(logFile)}, "second\\n"));
            writeFileSync(${JSON.stringify(readyFile)}, "ok");
            setInterval(() => {}, 1000);
          `,
        ],
        { stdio: "ignore" },
      );
      trackPid(child.pid);
      await waitUntil(() => existsSync(readyFile));
      process.kill(child.pid, signal);
      const exit = await new Promise((resolve) =>
        child.once("exit", (code, sig) => resolve({ code, sig })),
      );
      expect(exit).toEqual({ code: null, sig: signal });
      expect(readFileSync(logFile, "utf8").trim().split("\n")).toEqual(["first", "second"]);
    },
    10_000,
  );

  it.skipIf(!unix).each(["timeout", "abort"])(
    "runBoundedCommand kills both child and grandchild process group on %s",
    async (trigger) => {
      const root = scratch();
      const gcPidFile = join(root, "gc.pid");
      const script = join(root, "spawn-grandchild.mjs");
      writeFileSync(
        script,
        `
          import { spawn } from "node:child_process";
          import { writeFileSync } from "node:fs";
          const gc = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
          writeFileSync(${JSON.stringify(gcPidFile)}, String(gc.pid));
          setInterval(() => {}, 1000);
        `,
      );
      const controller = new AbortController();
      const pending = runBoundedCommand([process.execPath, script], {
        timeoutMs: trigger === "timeout" ? 400 : 10_000,
        signal: controller.signal,
      });
      await waitUntil(() => existsSync(gcPidFile));
      const gcPid = Number(readFileSync(gcPidFile, "utf8"));
      trackPid(gcPid);
      if (trigger === "abort") controller.abort();
      const result = await pending;
      expect(result.kind).toBe(trigger === "timeout" ? "timeout" : "aborted");
      await waitUntil(() => !processAlive(gcPid), 2_000);
      expect(processAlive(gcPid)).toBe(false);
    },
    10_000,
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
      const grandchildPidFile = join(root, "grandchild.pid");
      const fakeHmux = join(root, "fake-hmux");
      writeFileSync(
        fakeHmux,
        `#!${process.execPath}
          import { spawn } from "node:child_process";
          import { writeFileSync } from "node:fs";
          const gc = spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
          writeFileSync(${JSON.stringify(grandchildPidFile)}, String(gc.pid));
          writeFileSync(${JSON.stringify(hmuxPidFile)}, String(process.pid));
          setInterval(() => {}, 1000);
        `,
        { mode: 0o755 },
      );
      const dure = spawn(process.execPath, [cliPath, "ls"], {
        env: {
          ...process.env,
          HOME: home,
          DURE_HOME: home,
          HMUX_DISCOVERY_ROOT: discovery,
          DURE_HMUX_BIN: fakeHmux,
          DURE_HMUX_RUNTIME_BIN: fakeHmux,
        },
        stdio: "ignore",
      });
      trackPid(dure.pid);
      await waitUntil(() => existsSync(hmuxPidFile));
      const hmuxPid = Number(readFileSync(hmuxPidFile, "utf8"));
      const grandchildPid = Number(readFileSync(grandchildPidFile, "utf8"));
      trackPid(hmuxPid);
      trackPid(grandchildPid);
      process.kill(dure.pid, signal);
      const exit = await new Promise((resolve) =>
        dure.once("exit", (code, sig) => resolve({ code, sig })),
      );
      expect(exit).toEqual({ code: null, sig: signal });
      await waitUntil(() => !processAlive(hmuxPid) && !processAlive(grandchildPid), 2_000);
      expect(processAlive(hmuxPid)).toBe(false);
      expect(processAlive(grandchildPid)).toBe(false);
    },
    10_000,
  );
});

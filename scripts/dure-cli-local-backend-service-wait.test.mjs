import { spawn } from "node:child_process";
import { describe, expect, it } from "vitest";
import {
  startedProcess,
  untilServiceReady,
} from "../cli/lib/local-backend-service-wait.mjs";

/** The status `serve` exits with when its generation already runs (#2119).
 * Must equal cli/lib/service-generation-running-status.json. */
const GENERATION_RUNNING_STATUS = 4;

// The wait on a clock that each poll advances, for a process that runs until
// `exitsAtMs`, exits with `exitStatus` when it does, and a service that answers
// from `answersAtMs`.
async function joins({ exitsAtMs, answersAtMs, exitStatus = null }) {
  let nowMs = 0;
  const clock = {
    now: () => nowMs,
    sleep: async (durationMs) => {
      nowMs += durationMs;
    },
  };
  const service = await untilServiceReady(
    {
      running: () => nowMs < exitsAtMs,
      exitStatus: () => (nowMs < exitsAtMs ? null : exitStatus),
    },
    async () => (nowMs >= answersAtMs ? "service" : null),
    clock,
  );
  return service === "service";
}

describe("waiting for a service the CLI started (#1976)", () => {
  it.each([
    ["a running process answers after 4 s", Infinity, 4_100, true],
    ["a running process answers just before 15 s", Infinity, 14_900, true],
    ["a running process answers after 15 s", Infinity, 15_100, false],
    ["a process that exits at once leaves 4 s", 0, 3_900, true],
    ["a process that exits at once leaves no more", 0, 4_100, false],
    ["an owner answers within 4 s of a later exit", 5_000, 8_900, true],
    ["an owner answers more than 4 s after a later exit", 5_000, 9_100, false],
    ["15 s stays the bound after a late exit", 14_000, 15_100, false],
  ])("%s", async (_, exitsAtMs, answersAtMs, joined) => {
    expect(await joins({ exitsAtMs, answersAtMs })).toBe(joined);
  });

  // A serve that lost its generation's lock exits with its own status, so the
  // owner it lost to gets the whole 15 s cap, not 4 s (#2119).
  it("waits to the 15 s cap after a serve exits because its generation runs", async () => {
    const exitsAtMs = 0;
    const exitStatus = GENERATION_RUNNING_STATUS;
    expect(await joins({ exitsAtMs, exitStatus, answersAtMs: 14_900 })).toBe(true);
    expect(await joins({ exitsAtMs, exitStatus, answersAtMs: 15_100 })).toBe(false);
  });

  // Spawned as local-backend.mjs starts a service: detached and unref'd.
  it("sees a started process stop when it exits", async () => {
    const child = spawn(process.execPath, ["-e", ""], { detached: true, stdio: "ignore" });
    const started = startedProcess(child);
    child.unref();
    expect(started.running()).toBe(true);
    await new Promise((resolve) => child.once("exit", resolve));
    expect(started.running()).toBe(false);
  });

  it("reports the real exit status of a started process", async () => {
    const child = spawn(process.execPath, ["-e", `process.exit(${GENERATION_RUNNING_STATUS})`], {
      detached: true,
      stdio: "ignore",
    });
    const started = startedProcess(child);
    child.unref();
    expect(started.exitStatus()).toBe(null);
    await new Promise((resolve) => child.once("exit", resolve));
    expect(started.exitStatus()).toBe(GENERATION_RUNNING_STATUS);
  });

  // The real path: a child's exit status reaches the wait through startedProcess,
  // with the clock advanced by hand so only the process is real.
  it("waits to the 15 s cap for a real serve that exits with the generation-running status", async () => {
    async function joinsAfterRealExit(answersAtMs) {
      const child = spawn(process.execPath, ["-e", `process.exit(${GENERATION_RUNNING_STATUS})`], {
        detached: true,
        stdio: "ignore",
      });
      const started = startedProcess(child);
      child.unref();
      let nowMs = 0;
      const clock = {
        now: () => nowMs,
        sleep: async (durationMs) => {
          if (child.exitCode === null && child.signalCode === null) {
            await new Promise((resolve) => child.once("exit", resolve));
          }
          nowMs += durationMs;
        },
      };
      const service = await untilServiceReady(
        started,
        async () => (nowMs >= answersAtMs ? "service" : null),
        clock,
      );
      return service === "service";
    }
    expect(await joinsAfterRealExit(14_900)).toBe(true);
    expect(await joinsAfterRealExit(15_100)).toBe(false);
  });

  it("sees a process that could not start as stopped", async () => {
    const child = spawn("/nonexistent/dure-control-plane", [], { stdio: "ignore" });
    const started = startedProcess(child);
    await new Promise((resolve) => child.once("error", resolve));
    expect(started.running()).toBe(false);
  });
});

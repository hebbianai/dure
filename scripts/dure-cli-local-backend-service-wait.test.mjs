import { spawn } from "node:child_process";
import { describe, expect, it } from "vitest";
import {
  startedProcess,
  untilServiceReady,
} from "../cli/lib/local-backend-service-wait.mjs";

// The wait on a clock that each poll advances, for a process that runs until
// `exitsAtMs` and a service that answers from `answersAtMs`.
async function joins({ exitsAtMs, answersAtMs }) {
  let nowMs = 0;
  const clock = {
    now: () => nowMs,
    sleep: async (durationMs) => {
      nowMs += durationMs;
    },
  };
  const service = await untilServiceReady(
    { running: () => nowMs < exitsAtMs },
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

  // Spawned as local-backend.mjs starts a service: detached and unref'd.
  it("sees a started process stop when it exits", async () => {
    const child = spawn(process.execPath, ["-e", ""], { detached: true, stdio: "ignore" });
    const started = startedProcess(child);
    child.unref();
    expect(started.running()).toBe(true);
    await new Promise((resolve) => child.once("exit", resolve));
    expect(started.running()).toBe(false);
  });

  it("sees a process that could not start as stopped", async () => {
    const child = spawn("/nonexistent/dure-control-plane", [], { stdio: "ignore" });
    const started = startedProcess(child);
    await new Promise((resolve) => child.once("error", resolve));
    expect(started.running()).toBe(false);
  });
});

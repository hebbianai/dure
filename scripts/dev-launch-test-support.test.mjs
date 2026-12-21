import { afterEach, describe, expect, it, vi } from "vitest";
import { finishDevLaunchFixtureRunner } from "./lib/dev-launch-fixture-cleanup.mjs";

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function fixture() {
  vi.useFakeTimers();
  let resolve;
  const completed = new Promise((done) => { resolve = done; });
  const child = { pid: 42, exitCode: null, signalCode: null };
  const signal = vi.spyOn(process, "kill").mockReturnValue(true);
  return {
    runner: { child, completed, processGroupId: child.pid },
    signal,
    resolve,
  };
}

describe("bounded fixture runner cleanup", () => {
  it("stops the recorded group when startup never supplied a stop marker", async () => {
    const { runner, signal, resolve } = fixture();
    const outcome = finishDevLaunchFixtureRunner(runner, { requestStop: () => false });
    expect(signal).toHaveBeenCalledExactlyOnceWith(-42, "SIGTERM");
    resolve({ code: null, signal: "SIGTERM" });
    await expect(outcome).resolves.toMatchObject({ signal: "SIGTERM" });
  });

  it("escalates an ignored TERM to KILL and reports the cleanup deadline", async () => {
    const { runner, signal, resolve } = fixture();
    signal.mockImplementation((_group, value) => {
      if (value === "SIGKILL") resolve({ code: null, signal: value });
      return true;
    });
    const failure = expect(finishDevLaunchFixtureRunner(runner, { timeoutMs: 100 }))
      .rejects.toThrow("fixture runner exit after SIGTERM exceeded 100ms");
    await vi.advanceTimersByTimeAsync(100);
    await failure;
    expect(signal.mock.calls).toEqual([[-42, "SIGTERM"], [-42, "SIGKILL"]]);
  });

  it("bounds a close promise that remains pending even after KILL", async () => {
    const { runner, signal } = fixture();
    const failure = expect(finishDevLaunchFixtureRunner(runner, { timeoutMs: 100 }))
      .rejects.toThrow("fixture runner exit after SIGKILL exceeded 100ms");
    await vi.advanceTimersByTimeAsync(200);
    await failure;
    expect(signal.mock.calls).toEqual([[-42, "SIGTERM"], [-42, "SIGKILL"]]);
  });
});

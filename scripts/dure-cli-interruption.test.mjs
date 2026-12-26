// What ends a CLI command that reads or waits (#3902).
import { describe, expect, it } from "vitest";
import { captureInterruption } from "../cli/lib/process-interrupt.mjs";

const ENDING = ["SIGINT", "SIGTERM", "SIGHUP"];
/** The listeners `act` adds to the process, by signal. Nothing is emitted:
 * a test calls the one it means, as the signal would. */
function added(act) {
  const before = new Map(ENDING.map((signal) => [signal, process.listeners(signal)]));
  const result = act();
  const listeners = Object.fromEntries(ENDING.map((signal) =>
    [signal, process.listeners(signal).filter((listener) => !before.get(signal).includes(listener))]));
  return { result, listeners };
}

describe("captureInterruption", () => {
  it("aborts at Ctrl-C, and hears nothing else", () => {
    const before = process.listenerCount("SIGINT");
    const { result: interruption, listeners } = added(() => captureInterruption());
    expect(ENDING.map((signal) => listeners[signal].length)).toEqual([1, 0, 0]);
    expect(interruption.interrupted()).toBe(false);
    listeners.SIGINT[0]();
    expect(interruption.signal.aborted).toBe(true);
    expect(interruption.interrupted()).toBe(true);
    interruption.dispose();
    expect(process.listenerCount("SIGINT")).toBe(before);
  });

  it.each(ENDING)("a command that takes something back hears %s, and a repeated one, until it is done", (signal) => {
    const before = ENDING.map((name) => process.listenerCount(name));
    const { result: interruption, listeners } = added(() => captureInterruption({ takesBack: true }));
    expect(ENDING.map((name) => listeners[name].length)).toEqual([1, 1, 1]);
    listeners[signal][0]();
    expect(interruption.signal.aborted).toBe(true);
    // Still heard: a second request to end does not end the process mid-way.
    expect(ENDING.map((name) => process.listenerCount(name))).toEqual(before.map((count) => count + 1));
    listeners[signal][0]();
    interruption.dispose();
    expect(ENDING.map((name) => process.listenerCount(name))).toEqual(before);
  });
});

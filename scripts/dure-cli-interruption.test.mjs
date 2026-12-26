// What ends a CLI command that reads or waits (#3902).
import { describe, expect, it } from "vitest";
import { captureInterruption } from "../cli/lib/process-interrupt.mjs";

const ENDING = ["SIGINT", "SIGTERM", "SIGHUP"];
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

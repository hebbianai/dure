// What ends a CLI command that reads or waits (#3902).
import { EventEmitter } from "node:events";
import { describe, expect, it } from "vitest";
import { captureInterruption } from "../cli/lib/interruption.mjs";

describe("captureInterruption", () => {
  it("aborts at the first Ctrl-C and then leaves the next one to end the process", () => {
    const source = new EventEmitter();
    const interruption = captureInterruption({ source });
    expect(interruption.interrupted()).toBe(false);
    expect(source.listenerCount("SIGTERM") + source.listenerCount("SIGHUP")).toBe(0);
    source.emit("SIGINT");
    expect(interruption.signal.aborted).toBe(true);
    expect(interruption.interrupted()).toBe(true);
    expect(source.listenerCount("SIGINT")).toBe(0);
  });

  it.each(["SIGINT", "SIGTERM", "SIGHUP"])(
    "a command that takes something back hears %s, and a repeated one too, until it is done", (signal) => {
      const source = new EventEmitter();
      const interruption = captureInterruption({ takesBack: true, source });
      source.emit(signal);
      expect(interruption.signal.aborted).toBe(true);
      // Still heard: a second request to end does not end the process mid-way.
      for (const name of ["SIGINT", "SIGTERM", "SIGHUP"]) expect(source.listenerCount(name)).toBe(1);
      source.emit(signal);
      interruption.dispose();
      for (const name of ["SIGINT", "SIGTERM", "SIGHUP"]) expect(source.listenerCount(name)).toBe(0);
    });
});

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createHubWatch, REWATCH_MAX_MS, rewatchDelay } from "./hubWatch";
import type { WatchNotice } from "./ipc";

/** A computer that takes every watch; `notify` speaks on the newest one. */
function computer() {
  const notices: ((notice: WatchNotice) => void)[] = [];
  const stops: ReturnType<typeof vi.fn>[] = [];
  const open = vi.fn(async (onNotice: (notice: WatchNotice) => void) => {
    notices.push(onNotice);
    const stop = vi.fn();
    stops.push(stop);
    return stop;
  });
  const notify = (notice: WatchNotice, index = notices.length - 1) => notices[index](notice);
  return { open, notify, stops };
}

describe("rewatchDelay", () => {
  it("watches again sooner after one ending than after a run of refusals", () => {
    expect(rewatchDelay(1, 2_000)).toBe(2_000);
    expect(rewatchDelay(2, 2_000)).toBe(4_000);
    expect(rewatchDelay(4, 2_000)).toBe(16_000);
    expect(rewatchDelay(40, 2_000)).toBe(REWATCH_MAX_MS);
  });
});

describe("createHubWatch", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("watches what the chat holds and reads again on each notice", async () => {
    const { open, notify } = computer();
    const changed = vi.fn();
    const watch = createHubWatch({ open, changed });
    watch.hold("conversation-1");
    watch.hold("conversation-1");
    await vi.advanceTimersByTimeAsync(0);
    expect(open).toHaveBeenCalledTimes(1);
    expect(watch.watched()).toBe(false);

    notify("changed");
    notify("changed");
    expect(changed).toHaveBeenCalledTimes(2);
    expect(watch.watched()).toBe(true);
  });

  it("lets go of a watch for something else, and ignores what it says after", async () => {
    const { open, notify, stops } = computer();
    const changed = vi.fn();
    const watch = createHubWatch({ open, changed });
    watch.hold("conversation-1");
    await vi.advanceTimersByTimeAsync(0);
    watch.hold("conversation-2");
    await vi.advanceTimersByTimeAsync(0);
    expect(stops[0]).toHaveBeenCalledTimes(1);
    expect(open).toHaveBeenCalledTimes(2);

    notify("changed", 0);
    expect(changed).not.toHaveBeenCalled();
    watch.hold(undefined);
    expect(stops[1]).toHaveBeenCalledTimes(1);
    notify("ended", 1);
    await vi.advanceTimersByTimeAsync(REWATCH_MAX_MS);
    expect(open).toHaveBeenCalledTimes(2);
  });

  it("stops a watch the computer took after the chat let it go", async () => {
    let take: (stop: () => void) => void = () => {};
    const open = vi.fn(() => new Promise<() => void>((resolve) => (take = resolve)));
    const watch = createHubWatch({ open, changed: vi.fn() });
    watch.hold("conversation-1");
    watch.hold(undefined);
    const stop = vi.fn();
    take(stop);
    await vi.advanceTimersByTimeAsync(0);
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("lets go while the app is in the background and watches again when it shows", async () => {
    const { open, notify, stops } = computer();
    const changed = vi.fn();
    const watch = createHubWatch({ open, changed });
    watch.hold("conversation-1");
    await vi.advanceTimersByTimeAsync(0);
    const shown = (state: DocumentVisibilityState) => {
      Object.defineProperty(document, "visibilityState", { value: state, configurable: true });
      document.dispatchEvent(new Event("visibilitychange"));
    };
    try {
      shown("hidden");
      expect(stops[0]).toHaveBeenCalledTimes(1);
      notify("ended", 0);
      await vi.advanceTimersByTimeAsync(REWATCH_MAX_MS);
      expect(open).toHaveBeenCalledTimes(1);

      shown("visible");
      await vi.advanceTimersByTimeAsync(0);
      expect(open).toHaveBeenCalledTimes(2);
      notify("changed");
      expect(changed).toHaveBeenCalledTimes(1);

      watch.hold(undefined);
      shown("hidden");
      shown("visible");
      expect(open).toHaveBeenCalledTimes(2);
    } finally {
      Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    }
  });

  it("watches again after a watch ends, later after each one not taken", async () => {
    const open = vi.fn(async () => {
      throw new Error("unreachable");
    });
    const ended = vi.fn();
    const watch = createHubWatch({ open, changed: vi.fn(), ended, rewatchMs: 2_000 });
    watch.hold("conversation-1");
    await vi.advanceTimersByTimeAsync(0);
    expect(ended).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(open).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(open).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(open).toHaveBeenCalledTimes(3);
  });
  /**
   * A watch the person brings back opens at once: the waits a run of
   * refused watches built up do not carry over to the page shown again, or
   * to the chat holding it anew (#2006).
   */
  it("opens at once when brought back, with no wait left over from before", async () => {
    const open = vi.fn(async () => {
      throw new Error("unreachable");
    });
    const watch = createHubWatch({ open, changed: vi.fn(), rewatchMs: 2_000 });
    watch.hold("conversation-1");
    await vi.advanceTimersByTimeAsync(2_000 + 4_000 + 8_000);
    expect(open).toHaveBeenCalledTimes(4);
    const shown = (state: DocumentVisibilityState) => {
      Object.defineProperty(document, "visibilityState", { value: state, configurable: true });
      document.dispatchEvent(new Event("visibilitychange"));
    };
    try {
      shown("hidden");
      shown("visible");
      await vi.advanceTimersByTimeAsync(0);
      expect(open).toHaveBeenCalledTimes(5);
      // Refused again: the first wait, not the sixteen seconds it had reached.
      await vi.advanceTimersByTimeAsync(2_000);
      expect(open).toHaveBeenCalledTimes(6);
    } finally {
      Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    }

    watch.hold(undefined);
    watch.hold("conversation-1");
    await vi.advanceTimersByTimeAsync(0);
    expect(open).toHaveBeenCalledTimes(7);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(open).toHaveBeenCalledTimes(8);
  });
});

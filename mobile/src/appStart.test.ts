import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { startWhenPicturesKept } from "./appStart";
import { forgetHeldPictures, loadChatEntry, queueKey, saveQueuedPrompt } from "./chatQueue";
import { KEPT_PICTURES_FORGET_KEY, type KeptValues } from "./keptPictures";

const key = queueKey("hub", "box", "workspace", "session");
const picture = { id: "a", mediaType: "image/png" as const, dataB64: "iVBORw0K" };

/** Kept values whose reads answer as `read` says, with every call made. */
function values(read: () => Promise<readonly (readonly [string, unknown])[]>) {
  const calls: string[] = [];
  const kept: KeptValues = {
    entries: () => {
      calls.push("entries");
      return read();
    },
    put: async (name) => void calls.push(`put ${name === key ? "key" : name}`),
    remove: async (name) => void calls.push(`remove ${name === key ? "key" : name}`),
  };
  return { calls, kept };
}

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  forgetHeldPictures(localStorage);
});

afterEach(() => {
  vi.useRealTimers();
});

describe("starting the app with kept pictures", () => {
  it("starts at once where the WebView keeps no pictures", () => {
    const start = vi.fn();
    startWhenPicturesKept({ start, storage: localStorage, values: undefined, forget: async () => true });
    expect(start).toHaveBeenCalledTimes(1);
  });

  it("starts at once when no stored message names pictures, and sweeps the store behind it", async () => {
    const start = vi.fn();
    const { calls, kept } = values(async () => [["gone", { savedAtMs: Date.now(), pictures: [picture] }]]);
    startWhenPicturesKept({ start, storage: localStorage, values: kept, forget: async () => true });
    expect(start).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(0);
    expect(calls).toEqual(["entries", "remove gone"]);
  });

  it("takes the pictures back first, then starts once", async () => {
    saveQueuedPrompt(localStorage, key, { text: "look", pictures: [picture], target: { terminalEpoch: "e" }, queuedAtMs: 1 });
    forgetHeldPictures(localStorage);
    const start = vi.fn(() => {
      expect(loadChatEntry(localStorage, key)).toMatchObject({ prompt: { pictures: [picture] } });
    });
    const { kept } = values(async () => [[key, { savedAtMs: Date.now(), pictures: [picture] }]]);
    startWhenPicturesKept({ start, storage: localStorage, values: kept, forget: async () => true });
    await vi.advanceTimersByTimeAsync(0);
    expect(start).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(start).toHaveBeenCalledTimes(1);
  });

  it("never waits past 1.5 s for a store that does not answer, and keeps pictures in memory", async () => {
    saveQueuedPrompt(localStorage, key, { text: "look", pictures: [picture], target: { terminalEpoch: "e" }, queuedAtMs: 1 });
    forgetHeldPictures(localStorage);
    const start = vi.fn();
    const { kept } = values(() => new Promise(() => {}));
    startWhenPicturesKept({ start, storage: localStorage, values: kept, forget: async () => true });
    await vi.advanceTimersByTimeAsync(1_499);
    expect(start).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(start).toHaveBeenCalledTimes(1);
    saveQueuedPrompt(localStorage, key, { text: "look", pictures: [picture], target: { terminalEpoch: "e" }, queuedAtMs: 1 });
    expect(loadChatEntry(localStorage, key)).toMatchObject({ prompt: { pictures: [picture] } });
  });

  it("starts at once on a store that fails to open, and holds this run's pictures in memory", async () => {
    const start = vi.fn();
    const { kept } = values(() => Promise.reject(new Error("open failed")));
    startWhenPicturesKept({ start, storage: localStorage, values: kept, forget: async () => true });
    await vi.advanceTimersByTimeAsync(0);
    expect(start).toHaveBeenCalledTimes(1);
    saveQueuedPrompt(localStorage, key, { text: "look", pictures: [picture], target: { terminalEpoch: "e" }, queuedAtMs: 1 });
    expect(loadChatEntry(localStorage, key)).toMatchObject({ prompt: { pictures: [picture] } });
  });

  it("finishes a forget's delete before anything reads the kept pictures", async () => {
    localStorage.setItem(KEPT_PICTURES_FORGET_KEY, "1");
    const order: string[] = [];
    const { calls, kept } = values(async () => {
      order.push("read");
      return [];
    });
    const forget = vi.fn(async () => {
      order.push("delete");
      return true;
    });
    startWhenPicturesKept({ start: vi.fn(), storage: localStorage, values: kept, forget });
    await vi.advanceTimersByTimeAsync(0);
    expect(order).toEqual(["delete", "read"]);
    expect(calls).toEqual(["entries"]);
    expect(localStorage.getItem(KEPT_PICTURES_FORGET_KEY)).toBeNull();
  });

  it("reads nothing while the delete still fails or is held up, and starts anyway", async () => {
    for (const forget of [async () => false, () => new Promise<boolean>(() => {})]) {
      localStorage.setItem(KEPT_PICTURES_FORGET_KEY, "1");
      const start = vi.fn();
      const { calls, kept } = values(async () => []);
      startWhenPicturesKept({ start, storage: localStorage, values: kept, forget });
      await vi.advanceTimersByTimeAsync(1_500);
      expect(start).toHaveBeenCalledTimes(1);
      expect(calls).toEqual([]);
      expect(localStorage.getItem(KEPT_PICTURES_FORGET_KEY)).toBe("1");
      // Nor is anything written there this run.
      saveQueuedPrompt(localStorage, key, { text: "look", pictures: [picture], target: { terminalEpoch: "e" }, queuedAtMs: 1 });
      await vi.advanceTimersByTimeAsync(0);
      expect(calls).toEqual([]);
    }
  });
});

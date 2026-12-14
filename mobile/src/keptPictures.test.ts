import { describe, expect, it } from "vitest";
import { forgetHeldPictures, keepPicturesIn, loadChatEntry, queueKey, saveQueuedPrompt } from "./chatQueue";
import {
  budgetedPictureStore,
  forgetKeptPictures,
  indexedDbValues,
  type KeptValues,
} from "./keptPictures";
import type { PromptPicture } from "./promptPictures";

/** Kept values in a map, with every removal asked for. */
function memoryValues(initial: [string, unknown][] = []) {
  const map = new Map<string, unknown>(initial);
  const removed: string[] = [];
  const values: KeptValues = {
    entries: async () => [...map.entries()],
    put: async (key, value) => void map.set(key, value),
    remove: async (key) => {
      removed.push(key);
      map.delete(key);
    },
  };
  return { map, removed, values };
}

const DAY = 24 * 60 * 60 * 1000;
const picture = (id: string, dataB64 = "iVBORw0K"): PromptPicture => ({ id, mediaType: "image/png", dataB64 });
const set = (savedAtMs: number, ...pictures: PromptPicture[]) => ({ savedAtMs, pictures });

describe("kept pictures", () => {
  it("reads back the sets it wrote, as pictures only", async () => {
    const { map, values } = memoryValues();
    const store = budgetedPictureStore(values, { now: () => 1_000 });
    await store.put("a", [{ ...picture("1"), extra: "dropped" } as PromptPicture, picture("2")]);
    expect(map.get("a")).toEqual(set(1_000, picture("1"), picture("2")));
    const again = budgetedPictureStore(values, { now: () => 2_000 });
    expect(await again.readAll()).toEqual(new Map([["a", [picture("1"), picture("2")]]]));
  });

  it("never keeps a file's own bytes, only redrawn pictures", async () => {
    const { map, removed, values } = memoryValues([["a", set(1, picture("1"))]]);
    const store = budgetedPictureStore(values, { now: () => 1 });
    await store.readAll();
    await store.put("a", [picture("1"), { ...picture("2", "R0lGODlh"), mediaType: "image/gif", original: true }]);
    expect(map.has("a")).toBe(false);
    expect(removed).toEqual(["a"]);
  });

  it("removes a value that is not a set this app wrote", async () => {
    const broken: [string, unknown][] = [
      ["bare", [picture("1")]],
      ["undated", { pictures: [picture("1")] }],
      ["empty", set(1)],
      ["six", set(1, ...Array.from({ length: 6 }, (_, index) => picture(String(index))))],
      ["type", set(1, { ...picture("1"), mediaType: "image/svg+xml" as PromptPicture["mediaType"] })],
      ["bytes", set(1, picture("1", "not base64!"))],
      ["none", set(1, picture("1", ""))],
      ["unpadded", set(1, picture("1", "AAA"))],
      ["oversize", set(1, picture("1", "A".repeat(Math.ceil((10 * 1024 * 1024) / 3) * 4 + 4)))],
      ["twice", set(1, picture("1"), picture("1"))],
      ["text", "iVBORw0K"],
    ];
    const { removed, values } = memoryValues([...broken, ["good", set(1, picture("1"))]]);
    const store = budgetedPictureStore(values, { now: () => 1 });
    expect(await store.readAll()).toEqual(new Map([["good", [picture("1")]]]));
    expect(removed).toEqual(broken.map(([key]) => key));
  });

  it("drops a set older than seven days at start", async () => {
    const now = 100 * DAY;
    const { removed, values } = memoryValues([
      ["old", set(now - 7 * DAY - 1, picture("1"))],
      ["week", set(now - 7 * DAY, picture("2"))],
    ]);
    expect([...(await budgetedPictureStore(values, { now: () => now }).readAll()).keys()]).toEqual(["week"]);
    expect(removed).toEqual(["old"]);
  });

  it("keeps the newest sets within its budget at start, evicting the oldest", async () => {
    const { removed, values } = memoryValues([
      ["oldest", set(1, picture("1", "AAAA"))],
      ["newest", set(3, picture("3", "CCCC"))],
      ["middle", set(2, picture("2", "BBBB"))],
    ]);
    const store = budgetedPictureStore(values, { budget: 8, now: () => 4 });
    expect([...(await store.readAll()).keys()]).toEqual(["newest", "middle"]);
    expect(removed).toEqual(["oldest"]);
  });

  it("makes room for a new set by evicting the oldest first", async () => {
    let clock = 10;
    const { map, removed, values } = memoryValues();
    const store = budgetedPictureStore(values, { budget: 12, now: () => clock++ });
    await store.put("a", [picture("1", "AAAA")]);
    await store.put("b", [picture("2", "BBBB")]);
    await store.put("c", [picture("3", "CCCC")]);
    // Replacing a set counts it once.
    await store.put("c", [picture("3", "DDDD")]);
    expect(removed).toEqual([]);
    await store.put("d", [picture("4", "EEEEEEEE")]);
    expect(removed).toEqual(["a", "b"]);
    expect([...map.keys()]).toEqual(["c", "d"]);
    // A set larger than the whole budget is not kept, and evicts nothing.
    await store.put("e", [picture("5", "F".repeat(16))]);
    expect([...map.keys()]).toEqual(["c", "d"]);
  });

  it("says so on a message whose set was evicted, once the app opens again", async () => {
    const { values } = memoryValues();
    let clock = 1;
    const limits = { budget: 12, now: () => clock++ };
    const storage = new Map<string, string>();
    const local = {
      getItem: (name: string) => storage.get(name) ?? null,
      setItem: (name: string, value: string) => void storage.set(name, value),
      removeItem: (name: string) => void storage.delete(name),
    };
    const older = queueKey("hub", "box", "workspace", "older");
    const newer = queueKey("hub", "box", "workspace", "newer");
    const prompt = (dataB64: string) => ({
      text: "look",
      pictures: [picture("1", dataB64)],
      target: { terminalEpoch: "e" },
      queuedAtMs: 1,
    });
    await keepPicturesIn(local, budgetedPictureStore(values, limits));
    saveQueuedPrompt(local, older, prompt("AAAAAAAA"));
    saveQueuedPrompt(local, newer, prompt("BBBBBBBB"));
    await new Promise((resolve) => setTimeout(resolve, 0));

    // Opened again: the newer set is back, the evicted one says it is gone.
    forgetHeldPictures(local);
    await keepPicturesIn(local, budgetedPictureStore(values, limits));
    expect(loadChatEntry(local, newer)).toMatchObject({ prompt: { pictures: [picture("1", "BBBBBBBB")] } });
    expect(loadChatEntry(local, older)).toMatchObject({ picturesLost: true });
  });

  it("keeps nothing where the WebView has no IndexedDB, and has nothing to forget there", async () => {
    expect(indexedDbValues(undefined)).toBeUndefined();
    await expect(forgetKeptPictures(undefined)).resolves.toBe(true);
  });

  describe("forgetting", () => {
    /** An IDBFactory whose delete succeeds, fails or is held up, and that lists `left`. */
    function factory(outcome: "success" | "error" | "blocked-then-success", left: string[] = []) {
      return {
        deleteDatabase: () => {
          const request = {} as IDBOpenDBRequest & { onblocked?: () => void };
          setTimeout(() => {
            if (outcome === "error") request.onerror?.(new Event("error"));
            else if (outcome === "success") request.onsuccess?.(new Event("success"));
            else {
              request.onblocked?.();
              setTimeout(() => request.onsuccess?.(new Event("success")), 5);
            }
          });
          return request;
        },
        databases: async () => left.map((name) => ({ name, version: 1 })),
      } as unknown as IDBFactory;
    }

    it("says the kept pictures are gone only once the delete finished and nothing lists them", async () => {
      await expect(forgetKeptPictures(factory("success"))).resolves.toBe(true);
      await expect(forgetKeptPictures(factory("blocked-then-success"))).resolves.toBe(true);
      await expect(forgetKeptPictures(factory("error"))).resolves.toBe(false);
      await expect(forgetKeptPictures(factory("success", ["dure-chat-pictures"]))).resolves.toBe(false);
    });
  });
});

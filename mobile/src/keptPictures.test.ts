import { describe, expect, it } from "vitest";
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

const picture = (id: string, dataB64 = "iVBORw0K"): PromptPicture => ({ id, mediaType: "image/png", dataB64 });

describe("kept pictures", () => {
  it("reads back the sets it wrote, as pictures only", async () => {
    const { map, values } = memoryValues();
    const store = budgetedPictureStore(values);
    await store.put("a", [{ ...picture("1"), extra: "dropped" } as PromptPicture, picture("2")]);
    expect(map.get("a")).toEqual([picture("1"), picture("2")]);
    expect(await budgetedPictureStore(values).readAll()).toEqual(new Map([["a", [picture("1"), picture("2")]]]));
  });

  it("removes a value that is not a set this app wrote", async () => {
    const broken: [string, unknown][] = [
      ["empty", []],
      ["six", Array.from({ length: 6 }, (_, index) => picture(String(index)))],
      ["type", [{ ...picture("1"), mediaType: "image/svg+xml" }]],
      ["bytes", [picture("1", "not base64!")]],
      ["none", [picture("1", "")]],
      ["object", { id: "1" }],
      ["text", "iVBORw0K"],
    ];
    const { removed, values } = memoryValues([...broken, ["good", [picture("1")]]]);
    expect(await budgetedPictureStore(values).readAll()).toEqual(new Map([["good", [picture("1")]]]));
    expect(removed).toEqual(broken.map(([key]) => key));
  });

  it("keeps no more than its budget, and removes a set that would not fit", async () => {
    const { map, removed, values } = memoryValues([
      ["a", [picture("1", "AAAA")]],
      ["b", [picture("2", "BBBBBBBB")]],
    ]);
    const store = budgetedPictureStore(values, 10);
    // Read in order: the second set would pass the budget.
    expect([...(await store.readAll()).keys()]).toEqual(["a"]);
    expect(removed).toEqual(["b"]);
    await store.put("c", [picture("3", "CCCCCC")]);
    expect(map.has("c")).toBe(true);
    // Replacing a set counts it once.
    await store.put("c", [picture("3", "DDDDDD")]);
    expect(map.get("c")).toEqual([picture("3", "DDDDDD")]);
    await store.put("d", [picture("4", "EEEE")]);
    expect(map.has("d")).toBe(false);
    expect(removed).toEqual(["b", "d"]);
    await store.remove("a");
    await store.put("d", [picture("4", "EEEE")]);
    expect(map.has("d")).toBe(true);
  });

  it("keeps nothing where the WebView has no IndexedDB, and forgetting there does nothing", async () => {
    expect(indexedDbValues(undefined)).toBeUndefined();
    await expect(forgetKeptPictures(undefined)).resolves.toBeUndefined();
  });
});

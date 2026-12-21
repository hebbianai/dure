import { afterEach, describe, expect, it, vi } from "vitest";
import { loadChatEntry, queueKey, saveQueuedPrompt } from "./chatQueue";
import { KEPT_PICTURES_FORGET_KEY } from "./keptPictures";
import { forgetEverything } from "./phoneForget";
import { seenPictures } from "./talkFiles";

afterEach(() => {
  vi.unstubAllGlobals();
});

/** An IndexedDB whose delete finishes when `finish` is called, or fails. */
function deletingIndexedDb() {
  const deleted: string[] = [];
  let request: { onsuccess?: () => void; onerror?: () => void } = {};
  vi.stubGlobal("indexedDB", {
    deleteDatabase: (name: string) => {
      deleted.push(name);
      request = {};
      return request;
    },
  });
  return { deleted, finish: () => request.onsuccess?.(), fail: () => request.onerror?.() };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("forgetting this phone", () => {
  it("clears its storage and the pictures held for this run, and deletes the kept ones", async () => {
    const database = deletingIndexedDb();
    const key = queueKey("hub", "box", "workspace", "session");
    saveQueuedPrompt(localStorage, key, {
      text: "look",
      pictures: [{ id: "a", mediaType: "image/png", dataB64: "iVBORw0K" }],
      target: { terminalEpoch: "epoch" },
      queuedAtMs: 1,
    });
    localStorage.setItem("dure.settings", "{}");
    seenPictures.keep("att-1", "data:image/png;base64,iVBORw0K");

    forgetEverything();

    expect(seenPictures.get("att-1")).toBeUndefined();
    expect(database.deleted).toEqual(["dure-chat-pictures"]);
    // Until the delete is confirmed, the next start would finish it first.
    expect(Object.keys(localStorage)).toEqual([KEPT_PICTURES_FORGET_KEY]);
    database.finish();
    await settle();
    expect(localStorage.length).toBe(0);
    // Stored again with a count, the pictures held before the forget are not its own.
    localStorage.setItem(
      "dure.chat.queue.v1",
      JSON.stringify({
        version: 1,
        prompts: { [key]: { kind: "queued", text: "look", target: { terminalEpoch: "epoch" }, queuedAtMs: 1, pictures: 1 } },
      }),
    );
    expect(loadChatEntry(localStorage, key)).toMatchObject({ picturesLost: true });
  });

  it("keeps the mark when the delete fails, for the next start to finish", async () => {
    const database = deletingIndexedDb();
    forgetEverything();
    database.fail();
    await settle();
    expect(localStorage.getItem(KEPT_PICTURES_FORGET_KEY)).toBe("1");
  });
});

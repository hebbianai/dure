import { afterEach, describe, expect, it, vi } from "vitest";
import { loadChatEntry, queueKey, saveQueuedPrompt } from "./chatQueue";
import { forgetEverything } from "./phoneForget";

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("forgetting this phone", () => {
  it("clears its storage, the pictures held for this run and the kept ones", () => {
    const deleted: string[] = [];
    const request = {} as IDBOpenDBRequest;
    vi.stubGlobal("indexedDB", {
      deleteDatabase: (name: string) => {
        deleted.push(name);
        return request;
      },
    });
    const key = queueKey("hub", "box", "workspace", "session");
    saveQueuedPrompt(localStorage, key, {
      text: "look",
      pictures: [{ id: "a", mediaType: "image/png", dataB64: "iVBORw0K" }],
      target: { terminalEpoch: "epoch" },
      queuedAtMs: 1,
    });
    localStorage.setItem("dure.settings", "{}");

    forgetEverything();

    expect(localStorage.length).toBe(0);
    expect(deleted).toEqual(["dure-chat-pictures"]);
    // Stored again with a count, the pictures held before the forget are not its own.
    localStorage.setItem(
      "dure.chat.queue.v1",
      JSON.stringify({ version: 1, prompts: { [key]: { kind: "queued", text: "look", target: { terminalEpoch: "epoch" }, queuedAtMs: 1, pictures: 1 } } }),
    );
    expect(loadChatEntry(localStorage, key)).toMatchObject({ picturesLost: true });
  });
});

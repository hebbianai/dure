import { beforeEach, describe, expect, it } from "vitest";
import {
  afterDelivery,
  CHAT_QUEUE_STORAGE_KEY,
  type DeliveryResult,
  deliveryDue,
  editQueuedPrompt,
  enqueuePrompt,
  forgetHeldPictures,
  keepPicturesIn,
  loadChatEntry,
  moveChatEntry,
  MAX_AGENT_PROMPT_BYTES,
  NOT_SENT_CODES,
  normalizePrompt,
  type PictureStore,
  type QueuedPrompt,
  queueKey,
  returnToComposer,
  saveQueuedPrompt,
  saveReturnedDraft,
  serverQueueKey,
  settleDelivery,
} from "./chatQueue";
import { noteText } from "./chatCopy";
import { t } from "./i18n";
import type { ConversationRefusal } from "./conversationRefusalWire";
import type { AgentPromptAnswer } from "./agentPromptCommands";
import type { PromptPicture } from "./promptPictures";

const TARGET = { terminalEpoch: "terminal-1", conversationId: "conversation-1" };

function queued(text = "run the tests"): QueuedPrompt {
  return { text, target: TARGET, queuedAtMs: 1_000 };
}

function answer(value: AgentPromptAnswer): DeliveryResult {
  return { kind: "answer", answer: value };
}

function refused(code: ConversationRefusal): DeliveryResult {
  return answer({ state: "refused", code, detail: "why" });
}

describe("normalizePrompt", () => {
  it("turns carriage returns into line feeds, as the computer does", () => {
    expect(normalizePrompt("one\r\ntwo\rthree")).toEqual({ ok: true, text: "one\ntwo\nthree" });
  });

  it("refuses an empty prompt, a control character and a prompt over the limit", () => {
    expect(normalizePrompt("  \n\t ")).toEqual({ ok: false, problem: { kind: "empty" } });
    expect(normalizePrompt("ring\u0007")).toEqual({ ok: false, problem: { kind: "control" } });
    expect(normalizePrompt("tab\tand\nline").ok).toBe(true);
    const long = "가".repeat(MAX_AGENT_PROMPT_BYTES / 3 + 1);
    expect(normalizePrompt(long)).toEqual({
      ok: false,
      problem: { kind: "too_long", bytes: MAX_AGENT_PROMPT_BYTES + 3, limit: MAX_AGENT_PROMPT_BYTES },
    });
    expect(normalizePrompt("x".repeat(MAX_AGENT_PROMPT_BYTES)).ok).toBe(true);
  });
});

describe("enqueuePrompt", () => {
  it("queues a prompt for the process and conversation it was written for", () => {
    expect(enqueuePrompt(undefined, "run the tests", TARGET, 5)).toEqual({
      kind: "queued",
      added: false,
      prompt: { text: "run the tests", target: TARGET, queuedAtMs: 5 },
    });
  });

  it("adds a second send to the queued prompt instead of dropping either", () => {
    const result = enqueuePrompt(queued(), "and lint", { terminalEpoch: "terminal-2" }, 9);
    expect(result).toEqual({
      kind: "queued",
      added: true,
      // The first prompt's target and time stand: it was written for that conversation.
      prompt: { text: "run the tests\n\nand lint", target: TARGET, queuedAtMs: 1_000 },
    });
  });

  it("changes nothing when the two together would be too long", () => {
    const full = queued("x".repeat(MAX_AGENT_PROMPT_BYTES - 2));
    const result = enqueuePrompt(full, "more", TARGET, 9);
    expect(result.kind).toBe("invalid");
    if (result.kind === "invalid") expect(result.problem.kind).toBe("too_long");
  });

  it("refuses an empty draft without touching the queue", () => {
    expect(enqueuePrompt(queued(), "   ", TARGET, 9)).toEqual({
      kind: "invalid",
      problem: { kind: "empty" },
    });
  });
});

describe("editing and giving text back", () => {
  it("puts the queued prompt in front of what is already typed", () => {
    expect(editQueuedPrompt(queued(), "")).toBe("run the tests");
    expect(editQueuedPrompt(queued(), "half a thought")).toBe("run the tests\n\nhalf a thought");
    expect(returnToComposer("returned", "  ")).toBe("returned");
  });
});

describe("deliveryDue", () => {
  it("delivers only a queued prompt, one at a time, to an agent that takes it", () => {
    expect(deliveryDue(queued(), "idle", false)).toBe(true);
    expect(deliveryDue(queued(), "while_working", false)).toBe(true);
    expect(deliveryDue(undefined, "idle", false)).toBe(false);
    expect(deliveryDue(queued(), "idle", true)).toBe(false);
    expect(deliveryDue(queued(), "while_working", true)).toBe(false);
    expect(deliveryDue(queued(), "later", false)).toBe(false);
    expect(deliveryDue(queued(), "later", false, true)).toBe(false);
  });

  /** Runtime records arrive with every step of a turn; each must not ask again. */
  it("tries a prompt kept during a turn again only on the retry floor, or at idle", () => {
    const kept = { ...queued(), wait: "not_idle" as const };
    expect(deliveryDue(kept, "while_working", false)).toBe(false);
    expect(deliveryDue(kept, "while_working", false, true)).toBe(true);
    expect(deliveryDue(kept, "idle", false)).toBe(true);
  });
});

describe("settleDelivery", () => {
  it("is sent once the computer wrote it", () => {
    expect(
      settleDelivery(queued(), answer({ state: "written_to_pty", record_id: "record-1" })),
    ).toEqual({ kind: "sent", text: "run the tests" });
  });

  it.each(["not_idle", "attention_pending", "probe_timeout"] as const)(
    "keeps it queued after %s and says why",
    (code) => {
      expect(settleDelivery(queued(), refused(code))).toEqual({
        kind: "kept",
        prompt: { ...queued(), wait: code },
      });
    },
  );

  it.each([
    "identity_changed",
    "unsupported_runtime",
    "unavailable",
    "session_not_found",
    "input_draft_pending",
    "conversation_unknown",
    "invalid_request",
    "rate_limited",
    "remote_unsupported",
    "unknown",
  ] as const)("stops after %s and gives the text back", (code) => {
    expect(settleDelivery(queued(), refused(code))).toEqual({
      kind: "returned",
      text: "run the tests",
      reason: code,
    });
  });

  /** #2323: past the computer's picture limit the note says about how long
   * until pictures may go again, counted from when the answer arrived. */
  it("says when pictures may go again after rate_limited", () => {
    const limited = (retry_after_ms?: number) =>
      settleDelivery(queued(), answer({ state: "refused", code: "rate_limited", retry_after_ms }), 1_000);
    const given = limited(190_000);
    expect(given).toEqual({ kind: "returned", text: "run the tests", reason: "rate_limited", retryAtMs: 191_000 });
    const said = (nowMs: number) => noteText({ kind: "returned", reason: "rate_limited", retryAtMs: 191_000 }, nowMs);
    expect(said(1_000)).toBe(t("chat.returned.rateLimitedFor", { wait: "4 min" }));
    expect(said(190_000)).toBe(t("chat.returned.rateLimitedFor", { wait: "1 min" }));
    // Once they may, and from a computer that names no wait it could keep, no time.
    expect(said(191_000)).toBe(t("chat.returned.rateLimited"));
    for (const wait of [undefined, -1, 60 * 60_000 + 1]) expect(limited(wait)).not.toHaveProperty("retryAtMs");
    expect(limited(60 * 60_000)).toHaveProperty("retryAtMs", 1_000 + 60 * 60_000);
    // Another refusal has no such wait, whatever it carries.
    expect(settleDelivery(queued(), answer({ state: "refused", code: "unavailable", retry_after_ms: 5 }), 0))
      .not.toHaveProperty("retryAtMs");
  });

  it("keeps when pictures may go again with the words it gave back", () => {
    const key = "session-limited";
    saveReturnedDraft(localStorage, key, "look", "rate_limited", [], 191_000);
    expect(loadChatEntry(localStorage, key)).toEqual({
      kind: "returned",
      text: "look",
      reason: "rate_limited",
      retryAtMs: 191_000,
    });
    saveReturnedDraft(localStorage, key, "", "rate_limited");
  });

  it("gives the text back unsent-or-not when the answer was lost after writing", () => {
    expect(settleDelivery(queued(), answer({ state: "unknown", detail: "lost" }))).toEqual({
      kind: "returned",
      text: "run the tests",
      reason: "uncertain",
    });
  });

  it.each(["hub_unreachable", "hub_computer_offline", "server_unreachable"])(
    "keeps it queued after %s, which proves nothing was written",
    (code) => {
      expect(NOT_SENT_CODES.has(code)).toBe(true);
      expect(settleDelivery(queued(), { kind: "error", error: { code, message: "offline" } })).toEqual({
        kind: "kept",
        prompt: { ...queued(), wait: "unreachable" },
      });
    },
  );

  /** Never sent again by itself: none of these proves the prompt was not written. */
  it.each([
    { code: "hub_join", message: "the task panicked" },
    { code: "hub_protocol", message: "broken frame" },
    { code: "hub_unknown", message: "pairing removed" },
    { code: "hub_refused", message: "device revoked" },
    { code: "conversation_no_answer", message: "closed" },
    { code: "something_new", message: "" },
    new Error("not a command error"),
    "a string",
  ])("gives the text back to check first after %o", (error) => {
    expect(settleDelivery(queued(), { kind: "error", error })).toEqual({
      kind: "returned",
      text: "run the tests",
      reason: "uncertain",
    });
  });

  it("reads a refusal without a code as one that stops", () => {
    expect(settleDelivery(queued(), answer({ state: "refused" }))).toEqual({
      kind: "returned",
      text: "run the tests",
      reason: "unknown",
    });
  });
});

describe("afterDelivery", () => {
  const delivered = queued("first");
  const grown: QueuedPrompt = { ...delivered, text: "first\n\nsecond" };

  it("empties the queue once the prompt was sent", () => {
    expect(afterDelivery(delivered, delivered, { kind: "sent", text: "first" })).toEqual({
      sent: "first",
    });
  });

  it("keeps what was added during the delivery queued after the rest was sent", () => {
    expect(afterDelivery(delivered, grown, { kind: "sent", text: "first" })).toEqual({
      sent: "first",
      queued: { text: "second", target: TARGET, queuedAtMs: 1_000 },
    });
  });

  it("keeps the whole prompt, additions included, when not now", () => {
    const kept = { kind: "kept", prompt: { ...delivered, wait: "not_idle" } } as const;
    expect(afterDelivery(delivered, grown, kept)).toEqual({ queued: { ...grown, wait: "not_idle" } });
  });

  it("gives everything back, additions included, when it stops", () => {
    const returned = { kind: "returned", text: "first", reason: "identity_changed" } as const;
    expect(afterDelivery(delivered, grown, returned)).toEqual({
      returned: { text: "first\n\nsecond", reason: "identity_changed" },
    });
  });
});

describe("the persisted queue", () => {
  beforeEach(() => localStorage.clear());

  const first = queueKey("hub-1", "box-1", "workspace-1", "session-1");
  const second = queueKey("hub-1", "box-1", "workspace-1", "session-2");

  it("keeps a server session's prompt apart from a computer's with the same names", () => {
    const server = serverQueueKey("hub-1", "workspace-1", "session-1");
    expect(server).not.toBe(queueKey("hub-1", "ssh", "workspace-1", "session-1"));
    saveQueuedPrompt(localStorage, server, queued("on the server"));
    saveQueuedPrompt(localStorage, first, queued("on the computer"));
    expect(loadChatEntry(localStorage, server)).toEqual({ kind: "queued", prompt: queued("on the server") });
    expect(loadChatEntry(localStorage, first)).toEqual({ kind: "queued", prompt: queued("on the computer") });
  });

  it("keeps one prompt per session across loads", () => {
    saveQueuedPrompt(localStorage, first, queued("first"));
    saveQueuedPrompt(localStorage, second, { ...queued("second"), wait: "not_idle" });
    expect(loadChatEntry(localStorage, first)).toEqual({ kind: "queued", prompt: queued("first") });
    // Why the last attempt waited belongs to that run, not to the stored prompt.
    expect(loadChatEntry(localStorage, second)).toEqual({ kind: "queued", prompt: queued("second") });
  });

  it("forgets a session's prompt and clears the store when none are left", () => {
    saveQueuedPrompt(localStorage, first, queued());
    saveQueuedPrompt(localStorage, first, undefined);
    expect(loadChatEntry(localStorage, first)).toBeUndefined();
    expect(localStorage.getItem(CHAT_QUEUE_STORAGE_KEY)).toBeNull();
  });

  it("reads a prompt left mid-delivery as interrupted, never as due", () => {
    saveQueuedPrompt(localStorage, first, queued(), true);
    expect(loadChatEntry(localStorage, first)).toEqual({
      kind: "queued",
      prompt: { ...queued(), interrupted: true },
    });
    saveQueuedPrompt(localStorage, first, queued());
    expect(loadChatEntry(localStorage, first)).toEqual({ kind: "queued", prompt: queued() });
  });

  it("keeps text given back to the composer, with why, until it is cleared", () => {
    saveReturnedDraft(localStorage, first, "check this", "uncertain");
    expect(loadChatEntry(localStorage, first)).toEqual({
      kind: "returned",
      text: "check this",
      reason: "uncertain",
    });
    // Sending it queues it in its place.
    saveQueuedPrompt(localStorage, first, queued("check this"));
    expect(loadChatEntry(localStorage, first)?.kind).toBe("queued");
    saveReturnedDraft(localStorage, first, "again", "identity_changed");
    saveReturnedDraft(localStorage, first, "  ", "identity_changed");
    expect(loadChatEntry(localStorage, first)).toBeUndefined();
  });

  it("keeps a prompt written before any conversation was known", () => {
    const early = { text: "hi", target: { terminalEpoch: "terminal-1" }, queuedAtMs: 3 };
    saveQueuedPrompt(localStorage, first, early);
    expect(loadChatEntry(localStorage, first)).toEqual({ kind: "queued", prompt: early });
  });

  it("reads broken or foreign storage as nothing stored, and never throws", () => {
    localStorage.setItem(CHAT_QUEUE_STORAGE_KEY, "{not json");
    expect(loadChatEntry(localStorage, first)).toBeUndefined();
    localStorage.setItem(
      CHAT_QUEUE_STORAGE_KEY,
      JSON.stringify({ version: 1, prompts: { [first]: { kind: "queued", text: 4, target: {} } } }),
    );
    expect(loadChatEntry(localStorage, first)).toBeUndefined();
    const throwing = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("blocked");
      },
      removeItem: () => {
        throw new Error("blocked");
      },
    };
    expect(loadChatEntry(throwing, first)).toBeUndefined();
    expect(() => saveQueuedPrompt(throwing, first, queued())).not.toThrow();
    expect(() => saveReturnedDraft(throwing, first, "x", "uncertain")).not.toThrow();
    expect(loadChatEntry(undefined, first)).toBeUndefined();
  });
});

describe("pictures with a prompt", () => {
  const picture = (id: string): PromptPicture => ({ id, mediaType: "image/png", dataB64: "iVBORw0K" });
  const key = queueKey("hub-1", "box-1", "workspace-1", "session-pictures");

  /** Another storage with the same stored text: the app opened again. */
  function reopened(): Pick<Storage, "getItem" | "setItem" | "removeItem"> {
    const raw = new Map([[CHAT_QUEUE_STORAGE_KEY, localStorage.getItem(CHAT_QUEUE_STORAGE_KEY) ?? ""]]);
    return {
      getItem: (name) => raw.get(name) ?? null,
      setItem: (name, value) => void raw.set(name, value),
      removeItem: (name) => void raw.delete(name),
    };
  }

  beforeEach(() => {
    localStorage.clear();
    // Each test starts as a fresh run: nothing held, no picture store.
    forgetHeldPictures(localStorage);
  });

  it("needs no words beside a picture", () => {
    expect(normalizePrompt("  ", true)).toEqual({ ok: true, text: "" });
    const result = enqueuePrompt(undefined, "", TARGET, 1_000, [picture("a")]);
    expect(result).toEqual({
      kind: "queued",
      added: false,
      prompt: { text: "", pictures: [picture("a")], target: TARGET, queuedAtMs: 1_000 },
    });
  });

  it("adds a send's pictures after the queued ones, up to five", () => {
    const first = enqueuePrompt(undefined, "look", TARGET, 1_000, [picture("a"), picture("b")]);
    if (first.kind !== "queued") throw new Error("queued");
    const added = enqueuePrompt(first.prompt, "", TARGET, 2_000, [picture("c")]);
    expect(added).toMatchObject({ kind: "queued", added: true, prompt: { text: "look" } });
    expect(added.kind === "queued" && added.prompt.pictures?.map((each) => each.id)).toEqual(["a", "b", "c"]);

    const over = enqueuePrompt(first.prompt, "more", TARGET, 2_000, ["c", "d", "e", "f"].map(picture));
    expect(over).toEqual({ kind: "invalid", problem: { kind: "pictures", limit: 5 } });
  });

  it("joins words added to pictures alone without a blank line in front", () => {
    const first = enqueuePrompt(undefined, "", TARGET, 1_000, [picture("a")]);
    if (first.kind !== "queued") throw new Error("queued");
    const added = enqueuePrompt(first.prompt, "what is this?", TARGET, 2_000);
    expect(added.kind === "queued" && added.prompt.text).toBe("what is this?");
  });

  it("keeps what a send added during the delivery, pictures included", () => {
    // The queue tells a picture by the object it is, as the composer hands it on.
    const [a, b] = [picture("a"), picture("b")];
    const delivered: QueuedPrompt = { ...queued("look"), pictures: [a] };
    const now: QueuedPrompt = { ...delivered, text: "look\n\nand this", pictures: [a, b] };
    expect(afterDelivery(delivered, now, { kind: "sent", text: "look" })).toEqual({
      sent: "look",
      queued: { text: "and this", pictures: [b], target: TARGET, queuedAtMs: 1_000 },
    });
    const picturesOnly: QueuedPrompt = { ...delivered, pictures: [a, b] };
    expect(afterDelivery(delivered, picturesOnly, { kind: "sent", text: "look" })).toEqual({
      sent: "look",
      queued: { text: "", pictures: [b], target: TARGET, queuedAtMs: 1_000 },
    });
    const wordsAfterPictures: QueuedPrompt = { ...queued(""), pictures: [a] };
    expect(
      afterDelivery(wordsAfterPictures, { ...wordsAfterPictures, text: "why?" }, { kind: "sent", text: "" }),
    ).toEqual({ sent: "", queued: { text: "why?", target: TARGET, queuedAtMs: 1_000 } });
    // Pictures that are not the delivered ones in front: what was added cannot be told.
    expect(
      afterDelivery(delivered, { ...now, pictures: [picture("a"), b] }, { kind: "sent", text: "look" }),
    ).toEqual({ sent: "look" });
  });

  it("gives the pictures back with the words", () => {
    const delivered: QueuedPrompt = { ...queued("look"), pictures: [picture("a")] };
    const now: QueuedPrompt = { ...delivered, pictures: [picture("a"), picture("b")] };
    expect(afterDelivery(delivered, now, { kind: "returned", text: "look", reason: "identity_changed" })).toEqual({
      returned: { text: "look", pictures: [picture("a"), picture("b")], reason: "identity_changed" },
    });
  });

  it("holds the pictures while the app runs, and says they are gone once it opened again", () => {
    const prompt: QueuedPrompt = { ...queued("look"), pictures: [picture("a"), picture("b")] };
    saveQueuedPrompt(localStorage, key, prompt);
    expect(JSON.parse(localStorage.getItem(CHAT_QUEUE_STORAGE_KEY) ?? "{}").prompts[key].pictures).toEqual(["a", "b"]);
    expect(loadChatEntry(localStorage, key)).toEqual({ kind: "queued", prompt });
    expect(loadChatEntry(reopened(), key)).toEqual({ kind: "queued", prompt: queued("look"), picturesLost: true });

    saveReturnedDraft(localStorage, key, "", "identity_changed", [picture("a")]);
    expect(loadChatEntry(localStorage, key)).toEqual({
      kind: "returned",
      text: "",
      pictures: [picture("a")],
      reason: "identity_changed",
    });
    // Opened again without them: the reason says so, and storage stops naming them.
    const storage = reopened();
    expect(loadChatEntry(storage, key)).toEqual({
      kind: "returned",
      text: "",
      reason: "pictures_lost",
      picturesLost: true,
    });
    expect(loadChatEntry(storage, key)).toBeUndefined();
    saveReturnedDraft(storage, key, "see this", "uncertain", [picture("c")]);
    const later = reopened();
    later.setItem(CHAT_QUEUE_STORAGE_KEY, storage.getItem(CHAT_QUEUE_STORAGE_KEY) ?? "");
    expect(loadChatEntry(later, key)).toMatchObject({ reason: "uncertain_pictures_lost" });
    expect(loadChatEntry(later, key)).toEqual({ kind: "returned", text: "see this", reason: "uncertain_pictures_lost" });

    saveReturnedDraft(localStorage, key, "", "identity_changed");
    expect(loadChatEntry(localStorage, key)).toBeUndefined();
  });

  /** A picture store in memory, with every write it was asked for. */
  function memoryStore(kept = new Map<string, readonly PromptPicture[]>()) {
    const writes: string[] = [];
    const store: PictureStore = {
      readAll: async () => new Map(kept),
      put: async (name, pictures) => {
        writes.push(`put ${name === key ? "key" : name} ${pictures.length}`);
        kept.set(name, pictures);
      },
      remove: async (name) => {
        writes.push(`remove ${name === key ? "key" : name}`);
        kept.delete(name);
      },
    };
    return { kept, writes, store };
  }
  const written = () => new Promise((resolve) => setTimeout(resolve, 0));

  it("keeps the pictures in the picture store, and an app opened again takes them back", async () => {
    const first = memoryStore();
    await keepPicturesIn(localStorage, first.store);
    const prompt: QueuedPrompt = { ...queued("look"), pictures: [picture("a"), picture("b")] };
    saveQueuedPrompt(localStorage, key, prompt);
    // Marking the delivery keeps the same pictures: nothing more is written.
    saveQueuedPrompt(localStorage, key, prompt, true);
    await written();
    expect(first.writes).toEqual(["put key 2"]);

    const storage = reopened();
    await keepPicturesIn(storage, memoryStore(first.kept).store);
    expect(loadChatEntry(storage, key)).toEqual({ kind: "queued", prompt: { ...prompt, interrupted: true } });

    saveReturnedDraft(localStorage, key, "", "identity_changed", [picture("a")]);
    saveReturnedDraft(localStorage, key, "", "identity_changed");
    await written();
    expect(first.writes).toEqual(["put key 2", "put key 1", "remove key"]);
  });

  it.each([false, true])("recovers pictures if the app closes during a queue move (sending %s)", async (sending) => {
    const first = memoryStore();
    await keepPicturesIn(localStorage, first.store);
    const prompt = { ...queued("check"), pictures: [picture("a")] };
    saveQueuedPrompt(localStorage, key, prompt, sending);
    await written();
    const next = queueKey("hub-1", "box-1", "workspace-1", "next");
    const target = { terminalEpoch: "new" };
    moveChatEntry(localStorage, key, next, target);
    // Only the synchronous queue write survived. IndexedDB still has the old key.
    const storage = reopened();
    const restarted = memoryStore(new Map(first.kept));
    await keepPicturesIn(storage, restarted.store);
    expect(loadChatEntry(storage, key)).toBeUndefined();
    expect(loadChatEntry(storage, next)).toEqual({
      kind: "queued", prompt: { ...prompt, target, ...(sending ? { interrupted: true } : {}) },
    });
    await written();
    expect([...restarted.kept]).toEqual([[next, prompt.pictures]]);
    expect([...first.kept]).toEqual([[next, prompt.pictures]]);
  });

  it("removes a kept set no stored entry counts, and writes what this run holds instead", async () => {
    saveQueuedPrompt(localStorage, key, { ...queued("look"), pictures: [picture("a")] });
    const other = queueKey("hub-1", "box-1", "workspace-1", "gone");
    const { writes, store } = memoryStore(
      new Map([
        [key, [picture("x"), picture("y")]],
        [other, [picture("z")]],
      ]),
    );
    await keepPicturesIn(localStorage, store);
    await written();
    // This run's set stays and replaces the kept one; the one nothing counts goes.
    expect(loadChatEntry(localStorage, key)).toMatchObject({ prompt: { pictures: [picture("a")] } });
    expect(writes).toEqual([`remove ${other}`, "put key 1"]);

    const storage = reopened();
    const counted = memoryStore(new Map([[key, [picture("x"), picture("y")]]]));
    await keepPicturesIn(storage, counted.store);
    await written();
    // Two kept for an entry that counts one: they are not its pictures.
    expect(loadChatEntry(storage, key)).toMatchObject({ picturesLost: true });
    expect(counted.writes).toEqual(["remove key"]);
  });

  it("takes nothing back once the app opened without it, still sweeps, and keeps writing", async () => {
    saveQueuedPrompt(localStorage, key, { ...queued("look"), pictures: [picture("a")] });
    const storage = reopened();
    const gone = queueKey("hub-1", "box-1", "workspace-1", "gone");
    const { writes, store } = memoryStore(
      new Map([
        [key, [picture("a")]],
        [gone, [picture("z")]],
      ]),
    );
    await keepPicturesIn(storage, store, () => true);
    expect(loadChatEntry(storage, key)).toMatchObject({ picturesLost: true });
    saveQueuedPrompt(storage, key, { ...queued("again"), pictures: [picture("b")] });
    await written();
    expect(writes).toEqual([`remove ${gone}`, "put key 1"]);
  });

  it("takes back only the set whose ids its message names, never an older one", async () => {
    // Kept for an earlier message: same count, other pictures.
    const { writes, store } = memoryStore(new Map([[key, [picture("old-1"), picture("old-2")]]]));
    saveQueuedPrompt(localStorage, key, { ...queued("look"), pictures: [picture("a"), picture("b")] });
    forgetHeldPictures(localStorage);
    await keepPicturesIn(reopened(), store);
    await written();
    expect(loadChatEntry(reopened(), key)).toMatchObject({ picturesLost: true });
    expect(writes).toEqual(["remove key"]);
    // A count an older build stored names no set.
    const counted = memoryStore(new Map([[key, [picture("a")]]]));
    localStorage.setItem(
      CHAT_QUEUE_STORAGE_KEY,
      JSON.stringify({ version: 1, prompts: { [key]: { kind: "returned", text: "", reason: "uncertain", pictures: 1 } } }),
    );
    await keepPicturesIn(reopened(), counted.store);
    await written();
    expect(counted.writes).toEqual(["remove key"]);
  });

  it("never shows pictures this run holds for a message storage now names others for", () => {
    saveQueuedPrompt(localStorage, key, { ...queued("look"), pictures: [picture("b")] });
    // Another view of the same storage saved this session's message since.
    const stored = JSON.parse(localStorage.getItem(CHAT_QUEUE_STORAGE_KEY) ?? "{}");
    stored.prompts[key].pictures = ["a"];
    localStorage.setItem(CHAT_QUEUE_STORAGE_KEY, JSON.stringify(stored));
    expect(loadChatEntry(localStorage, key)).toMatchObject({ picturesLost: true });
    expect(loadChatEntry(localStorage, key)).not.toHaveProperty("prompt.pictures");
  });

  it("writes nothing when a message keeps the same pictures, and removes them once it has none", async () => {
    saveQueuedPrompt(localStorage, key, { ...queued("look"), pictures: [picture("a")] });
    const storage = reopened();
    // An app that opened without its pictures still removes them with the message.
    const { writes, store } = memoryStore(new Map([[key, [picture("a")]]]));
    await keepPicturesIn(storage, store, () => true);
    saveReturnedDraft(storage, key, "look", "uncertain", [{ ...picture("a") }]);
    await written();
    expect(writes).toEqual([]);
    saveReturnedDraft(storage, key, "", "uncertain");
    await written();
    expect(writes).toEqual(["remove key"]);
  });

  it("removes a message's pictures from the store as soon as it is sent, cancelled or resolved", async () => {
    const { kept, writes, store } = memoryStore();
    await keepPicturesIn(localStorage, store);
    // Sent, or cancelled from the queue: the stored prompt goes, and its pictures.
    saveQueuedPrompt(localStorage, key, { ...queued("look"), pictures: [picture("a")] });
    saveQueuedPrompt(localStorage, key, undefined);
    // Given back with its pictures, then sent or cleared from the composer.
    saveReturnedDraft(localStorage, key, "look", "identity_changed", [picture("a")]);
    saveReturnedDraft(localStorage, key, "", "identity_changed");
    await written();
    expect(writes).toEqual(["put key 1", "remove key", "put key 1", "remove key"]);
    expect(kept.size).toBe(0);
  });

  it("leaves nothing behind a removal that failed: the next start sweeps it", async () => {
    const kept = new Map<string, readonly PromptPicture[]>();
    const store: PictureStore = {
      readAll: async () => new Map(kept),
      put: async (name, pictures) => void kept.set(name, pictures),
      remove: async () => {
        throw new Error("blocked");
      },
    };
    await keepPicturesIn(localStorage, store);
    saveQueuedPrompt(localStorage, key, { ...queued("look"), pictures: [picture("a")] });
    saveQueuedPrompt(localStorage, key, undefined);
    await written();
    expect(kept.has(key)).toBe(true);

    const next = memoryStore(kept);
    await keepPicturesIn(reopened(), next.store);
    await written();
    expect(next.writes).toEqual(["remove key"]);
    expect(kept.size).toBe(0);
  });

  it("writes nothing once the phone forgot, even a write that was waiting", async () => {
    const { kept, store } = memoryStore();
    await keepPicturesIn(localStorage, store);
    saveQueuedPrompt(localStorage, key, { ...queued("look"), pictures: [picture("a")] });
    forgetHeldPictures(localStorage);
    saveQueuedPrompt(localStorage, key, { ...queued("again"), pictures: [picture("b")] });
    await written();
    expect(kept.size).toBe(0);
  });

  it("holds a set for this run when the store fails, and writes the next", async () => {
    let failing = true;
    const kept = new Map<string, readonly PromptPicture[]>();
    const store: PictureStore = {
      readAll: async () => {
        throw new Error("blocked");
      },
      put: async (name, pictures) => {
        if (failing) throw new Error("full");
        kept.set(name, pictures);
      },
      remove: async (name) => void kept.delete(name),
    };
    await keepPicturesIn(localStorage, store);
    const prompt: QueuedPrompt = { ...queued("look"), pictures: [picture("a")] };
    saveQueuedPrompt(localStorage, key, prompt);
    await written();
    expect(loadChatEntry(localStorage, key)).toEqual({ kind: "queued", prompt });
    failing = false;
    saveQueuedPrompt(localStorage, key, { ...prompt, pictures: [picture("b")] });
    await written();
    expect(kept.get(key)).toEqual([picture("b")]);
  });

  it("holds nothing once the phone forgets", () => {
    saveQueuedPrompt(localStorage, key, { ...queued("look"), pictures: [picture("a")] });
    forgetHeldPictures(localStorage);
    expect(loadChatEntry(localStorage, key)).toMatchObject({ picturesLost: true });
  });
});

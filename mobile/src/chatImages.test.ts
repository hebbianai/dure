import { describe, expect, it, vi } from "vitest";
import {
  askable,
  askByRecord,
  createImageCache,
  createImageReads,
  MAX_CHAT_IMAGE_BYTES,
  presentImages,
} from "./chatImages";
import type { ConversationImage } from "./conversationEntryWire";
import type { ConversationImageAnswer } from "./ipc";

function image(index: number, overrides: Partial<ConversationImage> = {}): ConversationImage {
  return {
    record: 4_096,
    index,
    media_type: "image/png",
    byte_size: 2_048,
    width: 640,
    height: 480,
    paste_id: index + 1,
    ...overrides,
  };
}

const PNG: ConversationImageAnswer = { outcome: "image", media_type: "image/png", data_b64: "iVBORw0KGgo=" };

/** An ask whose answers the test gives when it chooses. */
function heldAsk() {
  const answers: Array<(answer: ConversationImageAnswer) => void> = [];
  const ask = vi.fn(
    () =>
      new Promise<ConversationImageAnswer>((resolve) => {
        answers.push(resolve);
      }),
  );
  return { ask, answer: (value: ConversationImageAnswer) => answers.shift()?.(value) };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("presentImages", () => {
  it("takes out the tokens of the images the message names", () => {
    expect(presentImages("[Image #1] what is wrong here?", [image(0)])).toEqual({
      text: "what is wrong here?",
      images: [image(0)],
    });
    expect(presentImages("[Image #1]\n[Image #2]", [image(0), image(1)]).text).toBe("");
  });

  it("keeps a token with no image, and every token of a message that names none", () => {
    expect(presentImages("[Image #1] and [Image #4]", [image(0)]).text).toBe("and [Image #4]");
    expect(presentImages("[Image #1] from a computer that names none").text).toBe(
      "[Image #1] from a computer that names none",
    );
  });
});

describe("askable", () => {
  it("asks only for an inline image of a type the phone draws, within the computer's bound", () => {
    expect(askable(image(0))).toBe(true);
    expect(askable(image(0, { byte_size: MAX_CHAT_IMAGE_BYTES }))).toBe(true);
    expect(askable(image(0, { byte_size: MAX_CHAT_IMAGE_BYTES + 1 }))).toBe(false);
    expect(askable(image(0, { byte_size: 0 }))).toBe(false);
    expect(askable(image(0, { media_type: "image/tiff" }))).toBe(false);
    expect(askable(image(0, { media_type: "" }))).toBe(false);
  });

  it("leaves a picture attached as a file to the computer, which named no size or type", () => {
    expect(askable({ record: 4_096, index: 3, attached: true })).toBe(true);
  });
});

describe("createImageReads", () => {
  it("reads an image once, and draws it from what it kept afterwards", async () => {
    const ask = vi.fn(async () => PNG);
    const reads = createImageReads(ask);
    const [first, second] = await Promise.all([
      reads.read("conversation-1", image(0)),
      reads.read("conversation-1", image(0)),
    ]);
    expect(first).toEqual({ kind: "image", url: "data:image/png;base64,iVBORw0KGgo=" });
    expect(second).toEqual(first);
    expect(reads.known("conversation-1", image(0))).toEqual(first);
    expect(ask).toHaveBeenCalledTimes(1);
    expect(ask).toHaveBeenCalledWith("conversation-1", image(0));
    // Another conversation's record is another image.
    expect(reads.known("conversation-2", image(0))).toBeUndefined();
  });

  it("reads a picture attached as a file apart from an inline image in the same place", async () => {
    const ask = vi.fn(async () => PNG);
    const reads = createImageReads(ask);
    const attached: ConversationImage = { record: 4_096, index: 0, attached: true };
    await reads.read("conversation-1", image(0));
    expect(reads.known("conversation-1", attached)).toBeUndefined();
    await reads.read("conversation-1", attached);
    expect(ask).toHaveBeenLastCalledWith("conversation-1", attached);
    expect(ask).toHaveBeenCalledTimes(2);
  });

  it("asks nothing for an image it could not show, and nothing without a way to ask", async () => {
    const ask = vi.fn(async () => PNG);
    expect(await createImageReads(ask).read("c", image(0, { byte_size: 0 }))).toEqual({ kind: "unavailable" });
    expect(ask).not.toHaveBeenCalled();
    expect(await createImageReads(undefined).read("c", image(0))).toEqual({ kind: "unavailable" });
  });

  it("keeps an unavailable answer but asks again after a refusal or a failure", async () => {
    const answers: Array<ConversationImageAnswer | Error> = [
      { outcome: "unavailable" },
      { outcome: "refused", code: "probe_timeout" },
      new Error("unreachable"),
      PNG,
    ];
    const ask = vi.fn(async () => {
      const next = answers.shift();
      if (next instanceof Error) throw next;
      return next ?? PNG;
    });
    const reads = createImageReads(ask);
    expect(await reads.read("c", image(0))).toEqual({ kind: "unavailable" });
    expect(await reads.read("c", image(0))).toEqual({ kind: "unavailable" });
    expect(ask).toHaveBeenCalledTimes(1);

    // A refusal and a failure got no answer; neither is kept, and the third
    // ask shows the image.
    expect(await reads.read("c", image(1))).toEqual({ kind: "failed" });
    expect(reads.known("c", image(1))).toBeUndefined();
    expect(await reads.read("c", image(1))).toEqual({ kind: "failed" });
    expect(await reads.read("c", image(1))).toMatchObject({ kind: "image" });
    expect(ask).toHaveBeenCalledTimes(4);
  });

  it("does not draw an answer of a type the phone does not show", async () => {
    const reads = createImageReads(async () => ({ outcome: "image", media_type: "image/svg+xml", data_b64: "PHN2Zz4=" }));
    expect(await reads.read("c", image(0))).toEqual({ kind: "unavailable" });
  });

  it("asks the computer at most `parallel` questions at once", async () => {
    const { ask, answer } = heldAsk();
    const reads = createImageReads(ask, { parallel: 2 });
    const all = Promise.all([0, 1, 2, 3].map((index) => reads.read("c", image(index))));
    await flush();
    expect(ask).toHaveBeenCalledTimes(2);
    answer(PNG);
    await flush();
    expect(ask).toHaveBeenCalledTimes(3);
    answer(PNG);
    answer(PNG);
    await flush();
    answer(PNG);
    expect(await all).toHaveLength(4);
    expect(ask).toHaveBeenCalledTimes(4);
  });

  it("sends no queued ask once the chat closes, and answers every later one failed", async () => {
    const { ask, answer } = heldAsk();
    const reads = createImageReads(ask, { parallel: 1 });
    const first = reads.read("c", image(0));
    const queued = [reads.read("c", image(1)), reads.read("c", image(2))];
    await flush();
    expect(ask).toHaveBeenCalledTimes(1);
    reads.dispose();
    expect(await Promise.all(queued)).toEqual([{ kind: "failed" }, { kind: "failed" }]);
    // The ask already sent still settles, and nothing queued goes after it.
    answer(PNG);
    expect(await first).toMatchObject({ kind: "image" });
    await flush();
    expect(await reads.read("c", image(3))).toEqual({ kind: "failed" });
    expect(ask).toHaveBeenCalledTimes(1);
  });

  it("counts a picture two chats read at once only once", async () => {
    const cache = createImageCache(10);
    cache.keep("a", "12345");
    cache.keep("a", "12345");
    cache.keep("b", "12345");
    expect([cache.get("a"), cache.get("b")]).toEqual(["12345", "12345"]);
    // Over the limit: the one used longest ago goes.
    cache.keep("c", "12345");
    expect([cache.get("a"), cache.get("b"), cache.get("c")]).toEqual([undefined, "12345", "12345"]);
  });

  it("asks again in the next chat for what this one found unavailable", async () => {
    const cache = createImageCache();
    const ask = vi.fn(async (): Promise<ConversationImageAnswer> => ({ outcome: "unavailable" }));
    const first = createImageReads(ask, { cache });
    await first.read("cnv-1", image(0));
    expect(await first.read("cnv-1", image(0))).toEqual({ kind: "unavailable" });
    expect(ask).toHaveBeenCalledTimes(1);

    const second = createImageReads(ask, { cache });
    expect(second.known("cnv-1", image(0))).toBeUndefined();
    await second.read("cnv-1", image(0));
    expect(ask).toHaveBeenCalledTimes(2);
  });

  it("draws what an earlier chat read from the cache they share", async () => {
    const cache = createImageCache();
    const ask = vi.fn(async () => PNG);
    const first = createImageReads(ask, { cache });
    const read = await first.read("cnv-1", image(0));
    first.dispose();

    const second = createImageReads(ask, { cache });
    expect(second.known("cnv-1", image(0))).toEqual(read);
    expect(await second.read("cnv-1", image(0))).toEqual(read);
    expect(second.known("cnv-2", image(0))).toBeUndefined();
    expect(second.known("cnv-1", image(0, { file: "att-1" }))).toBeUndefined();
    expect(ask).toHaveBeenCalledTimes(1);
  });

  it("lets the least recently used images go past what it keeps", async () => {
    const url = "data:image/png;base64,iVBORw0KGgo=";
    const reads = createImageReads(async () => PNG, { cache: createImageCache(url.length * 2) });
    await reads.read("c", image(0));
    await reads.read("c", image(1));
    // Using the first again makes the second the oldest.
    expect(reads.known("c", image(0))).toBeDefined();
    await reads.read("c", image(2));
    expect(reads.known("c", image(1))).toBeUndefined();
    expect(reads.known("c", image(0))).toBeDefined();
    expect(reads.known("c", image(2))).toBeDefined();
  });
});

describe("askByRecord", () => {
  const UNAVAILABLE: ConversationImageAnswer = { outcome: "unavailable" };
  const REFUSED: ConversationImageAnswer = { outcome: "refused", code: "probe_timeout" };
  /** An answer at its place or line, as a server sends it. */
  const at = (index: number, answer: ConversationImageAnswer) => ({ ...answer, index });
  // What a server found unavailable is kept for the run: each test asks about its own conversation.
  let conversations = 0;
  const conversation = () => {
    conversations += 1;
    return `conversation-${conversations}`;
  };

  it("reads a message's record once for all of its thumbnails", async () => {
    const c = conversation();
    const read = vi.fn(async () => [at(0, PNG), at(1, UNAVAILABLE)]);
    const ask = askByRecord(read);
    const answers = await Promise.all([ask(c, image(0)), ask(c, image(1)), ask(c, image(0))]);
    expect(answers).toEqual([at(0, PNG), at(1, UNAVAILABLE), at(0, PNG)]);
    // A place past what the record holds has nothing to show.
    expect(await ask(c, image(5))).toEqual(UNAVAILABLE);
    expect(read).toHaveBeenCalledTimes(1);
    expect(read).toHaveBeenCalledWith(c, 4_096, false);

    // Another record, or the same place in another conversation, is read anew.
    const d = conversation();
    await ask(c, image(0, { record: 8_192 }));
    await ask(d, image(0));
    expect(read.mock.calls).toEqual([
      [c, 4_096, false],
      [c, 8_192, false],
      [d, 4_096, false],
    ]);
  });

  it("reads a message's pictures attached as files apart from its inline images, by their lines", async () => {
    const c = conversation();
    const read = vi.fn(async (_: string, __: number, attached: boolean) =>
      attached ? [at(2, PNG)] : [at(0, UNAVAILABLE)],
    );
    const ask = askByRecord(read);
    expect(await ask(c, { record: 4_096, index: 2, attached: true })).toEqual(at(2, PNG));
    // The inline image at place 0 is another read, and another answer.
    expect(await ask(c, image(0))).toEqual(at(0, UNAVAILABLE));
    // A line the server named no picture for has nothing to show.
    expect(await ask(c, { record: 4_096, index: 0, attached: true })).toEqual(UNAVAILABLE);
    expect(read.mock.calls).toEqual([
      [c, 4_096, true],
      [c, 4_096, false],
    ]);
  });

  it("asks no more this run for what a server could not show", async () => {
    vi.useFakeTimers();
    try {
      const c = conversation();
      const read = vi.fn(async () => [at(0, UNAVAILABLE), at(1, PNG)]);
      await askByRecord(read, { keptMs: 1 })(c, { record: 64, index: 0, attached: true });
      await vi.advanceTimersByTimeAsync(10);
      // Another chat of the same run: unavailable stays so, unread.
      const again = askByRecord(read, { keptMs: 1 });
      expect(await again(c, { record: 64, index: 0, attached: true })).toEqual(UNAVAILABLE);
      expect(read).toHaveBeenCalledTimes(1);
      // An inline image unavailable at that place keeps no attached picture from showing.
      expect(await again(c, { record: 64, index: 1, attached: true })).toEqual(at(1, PNG));
      const inline = vi.fn(async (_: string, __: number, attached: boolean) =>
        attached ? [at(0, PNG)] : [at(0, UNAVAILABLE)],
      );
      const d = conversation();
      const both = askByRecord(inline, { keptMs: 1 });
      expect(await both(d, image(0))).toEqual(at(0, UNAVAILABLE));
      expect(await both(d, { record: 4_096, index: 0, attached: true })).toEqual(at(0, PNG));
    } finally {
      vi.useRealTimers();
    }
  });

  it("asks again at once for a picture the server did not reach in time, without refusing the rest", async () => {
    const c = conversation();
    const late = at(0, { outcome: "refused", code: "probe_timeout" });
    const read = vi
      .fn<(conversationId: string, record: number, attached: boolean) => Promise<readonly ConversationImageAnswer[]>>()
      .mockResolvedValueOnce([late, at(1, PNG)])
      .mockResolvedValue([at(0, PNG), at(1, PNG)]);
    // The default keep time: a refused picture's next ask still reaches the server.
    const ask = askByRecord(read);
    // One read for both: a refusal at line 0 is that picture's, not the record's.
    const first = await Promise.all([
      ask(c, { record: 64, index: 1, attached: true }),
      ask(c, { record: 64, index: 0, attached: true }),
    ]);
    expect(first).toEqual([at(1, PNG), late]);
    await flush();
    expect(await ask(c, { record: 64, index: 0, attached: true })).toEqual(at(0, PNG));
    expect(read).toHaveBeenCalledTimes(2);
  });

  it("answers every image with a refusal, and does not keep it or a failed read", async () => {
    const c = conversation();
    const read = vi
      .fn<(conversationId: string, record: number, attached: boolean) => Promise<readonly ConversationImageAnswer[]>>()
      .mockResolvedValueOnce([REFUSED])
      .mockRejectedValueOnce(new Error("unreachable"))
      .mockResolvedValue([at(0, PNG)]);
    const ask = askByRecord(read);
    const refused = await Promise.all([ask(c, image(0)), ask(c, image(1))]);
    expect(refused).toEqual([REFUSED, REFUSED]);
    await flush();
    await expect(ask(c, image(0))).rejects.toThrow("unreachable");
    await flush();
    expect(await ask(c, image(0))).toEqual(at(0, PNG));
    expect(read).toHaveBeenCalledTimes(3);
  });

  it("lets go of a record's images once the rest of its thumbnails had time to ask", async () => {
    vi.useFakeTimers();
    try {
      const c = conversation();
      const read = vi.fn(async () => [at(0, PNG)]);
      const ask = askByRecord(read, { keptMs: 10_000 });
      await ask(c, image(0));
      await vi.advanceTimersByTimeAsync(9_000);
      await ask(c, image(0));
      expect(read).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(2_000);
      await ask(c, image(0));
      expect(read).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });
});

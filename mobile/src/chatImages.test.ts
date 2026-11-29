import { describe, expect, it, vi } from "vitest";
import { askable, createImageReads, MAX_CHAT_IMAGE_BYTES, presentImages } from "./chatImages";
import type { ConversationImage, ConversationImageAnswer } from "./ipc";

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

  it("lets the least recently used images go past what it keeps", async () => {
    const url = "data:image/png;base64,iVBORw0KGgo=";
    const reads = createImageReads(async () => PNG, { keptChars: url.length * 2 });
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

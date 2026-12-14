import { describe, expect, it } from "vitest";
import type { PromptPicture } from "./promptPictures";
import { heldPictures, holdSentPictures } from "./sentPictures";

const picture = (id: string): PromptPicture => ({ id, mediaType: "image/png", dataB64: "iVBORw0K" });
const file = (path: string) => {
  const name = path.slice(path.lastIndexOf("/") + 1);
  return { path, name, label: name };
};

describe("the pictures this phone sent", () => {
  it("holds them by the path each was saved at, and names the rest", () => {
    holdSentPictures(["/a/0-image.png", "/a/1-image.png"], [picture("a0"), picture("a1")]);
    const { pictures, others } = heldPictures([file("/a/0-image.png"), file("/elsewhere/notes.txt"), file("/a/1-image.png")]);
    expect(pictures.map((each) => each.id)).toEqual(["a0", "a1"]);
    expect(others.map((each) => each.name)).toEqual(["notes.txt"]);
    holdSentPictures(undefined, [picture("x")]);
    holdSentPictures(["/b/0-image.png"], undefined);
    expect(heldPictures([file("/b/0-image.png")]).pictures).toEqual([]);
  });

  it("asks the computer for a picture it names that this phone does not hold", () => {
    holdSentPictures(["/c/0-image.png"], [picture("c0")]);
    const named = { record: 9, index: 1, attached: true } as const;
    const { pictures, asked, others } = heldPictures([
      { ...file("/c/0-image.png"), picture: { record: 9, index: 0, attached: true } },
      { ...file("/c/1-image.png"), picture: named },
      file("/c/2-notes.txt"),
    ]);
    // What the phone holds shows from memory, by its file's label, though the computer names it too.
    expect(pictures.map((each) => each.id)).toEqual(["c0"]);
    expect(heldPictures([{ ...file("/c/0-image.png"), label: "Picture 2" }]).labels).toEqual(["Picture 2"]);
    expect(asked).toEqual([named]);
    expect(others.map((each) => each.name)).toEqual(["2-notes.txt"]);
  });

  it("never gives a held path another picture", () => {
    holdSentPictures(["/same/0-image.png"], [picture("first")]);
    holdSentPictures(["/same/0-image.png"], [picture("second")]);
    expect(heldPictures([file("/same/0-image.png")]).pictures.map((each) => each.id)).toEqual(["first"]);
  });

  it("lets the oldest go once they hold more than 64 MB", () => {
    const large = (id: string): PromptPicture => ({ id, mediaType: "image/gif", dataB64: "R".repeat(13 * 1024 * 1024) });
    for (let index = 0; index < 6; index += 1) holdSentPictures([`/large/${index}`], [large(`g${index}`)]);
    expect(heldPictures([file("/large/0")]).pictures).toEqual([]);
    expect(heldPictures([file("/large/5")]).pictures.map((each) => each.id)).toEqual(["g5"]);
  });
});

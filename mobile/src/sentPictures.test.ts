import { describe, expect, it } from "vitest";
import type { PromptPicture } from "./promptPictures";
import { heldPictures, holdSentPictures } from "./sentPictures";

const picture = (id: string): PromptPicture => ({ id, mediaType: "image/png", dataB64: "iVBORw0K" });
const file = (path: string) => ({ path, name: path.slice(path.lastIndexOf("/") + 1) });

describe("the pictures this phone sent", () => {
  it("holds them by the path each was saved at, and names the rest", () => {
    holdSentPictures(["/a/0-image.png", "/a/1-image.png"], [picture("a0"), picture("a1")]);
    const { pictures, names } = heldPictures([file("/a/0-image.png"), file("/elsewhere/notes.txt"), file("/a/1-image.png")]);
    expect(pictures.map((each) => each.id)).toEqual(["a0", "a1"]);
    expect(names).toEqual(["notes.txt"]);
    holdSentPictures(undefined, [picture("x")]);
    holdSentPictures(["/b/0-image.png"], undefined);
    expect(heldPictures([file("/b/0-image.png")]).pictures).toEqual([]);
  });

  it("lets the oldest go past thirty", () => {
    for (let index = 0; index < 31; index += 1) holdSentPictures([`/many/${index}`], [picture(`m${index}`)]);
    expect(heldPictures([file("/many/0")]).pictures).toEqual([]);
    expect(heldPictures([file("/many/30")]).pictures.map((each) => each.id)).toEqual(["m30"]);
  });
});

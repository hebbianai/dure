import { describe, expect, it, vi } from "vitest";
import { type ComposerPicturesOptions, createComposerPictures, pictureStrip } from "./composerPictures";
import type { PreparedPicture, PromptPicture } from "./promptPictures";

const picture = (id: string): PromptPicture => ({ id, mediaType: "image/png", dataB64: "iVBORw0K" });

/** Each file's text names the picture it becomes; "bad" is refused as unreadable. */
async function prepare(file: Blob): Promise<PreparedPicture> {
  const name = await file.text();
  return name === "bad" ? { ok: false, problem: "unreadable" } : { ok: true, picture: picture(name) };
}

function open(overrides: Partial<ComposerPicturesOptions> = {}) {
  const changed = vi.fn();
  const refused = vi.fn();
  const pictures = createComposerPictures({ offered: true, changed, refused, prepare, ...overrides });
  return { pictures, changed, refused };
}

const files = (...names: string[]) => names.map((name) => new Blob([name]));
const ids = (pictures: readonly PromptPicture[]) => pictures.map((each) => each.id);

/** Paste or drop `items` into `field`, with or without text beside them; whether the field's own handling was stopped. */
function put(field: HTMLElement, items: Blob[], { text = false, kind = "paste" } = {}): boolean {
  const event = new Event(kind, { cancelable: true });
  Object.defineProperty(event, kind === "paste" ? "clipboardData" : "dataTransfer", {
    value: {
      files: items.map((item) => new File([item], "picture.png", { type: "image/png" })),
      types: text ? ["Files", "text/plain"] : ["Files"],
    },
  });
  field.dispatchEvent(event);
  return event.defaultPrevented;
}

describe("the composer's pictures", () => {
  it("adds pictures in the order they were chosen, each with its way out", async () => {
    const { pictures, changed } = open();
    expect(pictures.attach?.querySelector("button")?.getAttribute("aria-label")).toBe("Attach pictures");
    expect(pictures.attach?.querySelector("input")?.accept).toBe("image/png,image/jpeg,image/gif,image/webp");
    expect(pictures.tray.hidden).toBe(true);

    const adding = pictures.add(files("a", "b"));
    expect(pictures.preparing).toBe(true);
    expect(pictures.tray.querySelectorAll(".chat__picture--preparing")).toHaveLength(2);
    await adding;
    expect(pictures.preparing).toBe(false);
    expect(ids(pictures.pictures)).toEqual(["a", "b"]);
    expect(pictures.tray.hidden).toBe(false);
    expect(pictures.tray.querySelectorAll("img")).toHaveLength(2);

    pictures.tray.querySelector<HTMLButtonElement>('[aria-label="Remove picture 1"]')?.click();
    expect(ids(pictures.pictures)).toEqual(["b"]);
    expect(changed).toHaveBeenCalled();
  });

  it("keeps to five and says why it took fewer, or none", async () => {
    const { pictures, refused } = open();
    await pictures.add(files("a", "b", "c", "d", "e", "f"));
    expect(ids(pictures.pictures)).toEqual(["a", "b", "c", "d", "e"]);
    expect(refused).toHaveBeenCalledWith("count");
    await pictures.add(files("g"));
    expect(ids(pictures.pictures)).toHaveLength(5);
  });

  it("leaves out a picture that cannot go, and says why", async () => {
    const { pictures, refused } = open();
    await pictures.add(files("a", "bad", "c"));
    expect(ids(pictures.pictures)).toEqual(["a", "c"]);
    expect(refused).toHaveBeenCalledWith("unreadable");
    const failing = open({ prepare: () => Promise.reject(new Error("decoder")) });
    await failing.pictures.add(files("a"));
    expect(failing.pictures.pictures).toEqual([]);
    expect(failing.refused).toHaveBeenCalledWith("unreadable");
  });

  it("makes one picture ready at a time, even across two adds", async () => {
    let running = 0;
    let most = 0;
    const slow = async (file: Blob): Promise<PreparedPicture> => {
      running += 1;
      most = Math.max(most, running);
      await new Promise((resolve) => setTimeout(resolve, 5));
      running -= 1;
      return prepare(file);
    };
    const { pictures } = open({ prepare: slow });
    await Promise.all([pictures.add(files("a", "b")), pictures.add(files("c"))]);
    expect(most).toBe(1);
    expect(ids(pictures.pictures)).toEqual(["a", "b", "c"]);
  });

  it("keeps every picture put back, and says when that makes more than five", async () => {
    const { pictures, refused } = open();
    await pictures.add(files("d", "e", "f"));
    pictures.putBack([picture("a"), picture("b"), picture("c")]);
    expect(ids(pictures.pictures)).toEqual(["a", "b", "c", "d", "e", "f"]);
    expect(refused).toHaveBeenCalledWith("count");
  });

  it("keeps a picture's square while it stays in the row", async () => {
    const { pictures } = open();
    await pictures.add(files("a", "b"));
    const second = pictures.tray.querySelectorAll(".chat__picture")[1];
    pictures.tray.querySelector<HTMLButtonElement>('[aria-label="Remove picture 1"]')?.click();
    expect(pictures.tray.querySelector(".chat__picture")).toBe(second);
    expect(second?.getAttribute("aria-label")).toBe("Picture 1");
  });

  it("puts pictures taken back in front, and empties for a sent message", async () => {
    const { pictures } = open();
    await pictures.add(files("c"));
    pictures.putBack([picture("a"), picture("b")]);
    expect(ids(pictures.pictures)).toEqual(["a", "b", "c"]);
    // One being made ready when the message went is not added to the next.
    const late = pictures.add(files("d"));
    pictures.clear();
    await late;
    expect(pictures.pictures).toEqual([]);
    expect(pictures.preparing).toBe(false);
    expect(pictures.tray.hidden).toBe(true);
  });

  it("takes a pasted or dropped picture, and lets text with it go in as text", async () => {
    const { pictures } = open();
    const field = document.createElement("textarea");
    pictures.listen(field);
    expect(put(field, files("a"))).toBe(true);
    expect(put(field, files("b"), { text: true })).toBe(false);
    expect(put(field, files("c"), { kind: "drop" })).toBe(true);
    await vi.waitFor(() => expect(ids(pictures.pictures)).toEqual(["a", "b", "c"]));
    expect(put(field, [], { text: true })).toBe(false);
  });

  it("offers no button where the computer takes no pictures, and says so only on an attempt", () => {
    const { pictures, refused } = open({ offered: false });
    const field = document.createElement("textarea");
    pictures.listen(field);
    expect(pictures.attach).toBeUndefined();
    expect(refused).not.toHaveBeenCalled();
    put(field, files("a"));
    expect(refused).toHaveBeenCalledWith("unavailable");
    put(field, files("b"), { kind: "drop" });
    expect(refused).toHaveBeenCalledTimes(2);
    expect(pictures.pictures).toEqual([]);
  });

  it("dims the attach button at the limit, and lights it again below it", async () => {
    const { pictures } = open();
    const button = pictures.attach?.querySelector("button");
    await pictures.add(files("a", "b", "c", "d"));
    expect(button?.disabled).toBe(false);
    await pictures.add(files("e"));
    expect(button?.disabled).toBe(true);
    pictures.tray.querySelector<HTMLButtonElement>('[aria-label="Remove picture 1"]')?.click();
    expect(button?.disabled).toBe(false);
  });

  it("draws a message's pictures as the conversation draws its images, and none as nothing", () => {
    expect(pictureStrip([])).toBeUndefined();
    expect(pictureStrip()).toBeUndefined();
    const strip = pictureStrip([picture("a"), picture("b")]);
    if (!strip) throw new Error("a strip");
    expect(strip.className).toBe("chat__images");
    const images = strip.querySelectorAll<HTMLImageElement>(".chat__image--local img");
    expect([...images].map((image) => image.src)).toEqual([
      "data:image/png;base64,iVBORw0K",
      "data:image/png;base64,iVBORw0K",
    ]);
  });
});

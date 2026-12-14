import { describe, expect, it, vi } from "vitest";
import { base64ToBytes } from "@/lib/platform/base64";
import {
  MAX_PICTURE_BYTES,
  MAX_PICTURE_EDGE,
  fittedSize,
  isAnimatedWebp,
  pictureType,
  pictureUrl,
  preparePicture,
  type Redraw,
} from "./promptPictures";

const PNG = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
const JPEG = [0xff, 0xd8, 0xff, 0xe0];
const ascii = (text: string) => [...text].map((char) => char.charCodeAt(0));

/** Bytes that start as a picture of that kind, padded to `length`. */
function bytes(head: number[], length = 64): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(Math.max(length, head.length));
  out.set(head);
  return out;
}

const webp = (flags = 0) => bytes([...ascii("RIFF"), 0, 0, 0, 0, ...ascii("WEBPVP8X"), 10, 0, 0, 0, flags]);
const blob = (content: Uint8Array<ArrayBuffer>, type = "") => new Blob([content], { type });

/** A redraw that encodes to fixed bytes, and records what it was asked. */
function fakeRedraw({ transparent = false, png = 2_000, jpeg = 500 } = {}) {
  const asked: string[] = [];
  const redraw: Redraw = async (_picture, edge, opaque) => {
    asked.push(`redraw ${edge}${opaque ? " opaque" : ""}`);
    return {
      transparent,
      encode: async (type) => {
        asked.push(type);
        return blob(type === "image/png" ? bytes(PNG, png) : bytes(JPEG, jpeg));
      },
      release: () => asked.push("release"),
    };
  };
  return { redraw, asked };
}

describe("pictureType", () => {
  it("names a picture by its leading bytes, as the computer does", () => {
    expect(pictureType(bytes(PNG))).toBe("image/png");
    expect(pictureType(bytes(JPEG))).toBe("image/jpeg");
    expect(pictureType(bytes(ascii("GIF89a")))).toBe("image/gif");
    expect(pictureType(bytes(ascii("GIF87a")))).toBe("image/gif");
    expect(pictureType(webp())).toBe("image/webp");
    expect(pictureType(bytes(ascii("....ftypheic")))).toBeUndefined();
    expect(pictureType(new Uint8Array(0))).toBeUndefined();
  });

  it("tells an animated WebP by its extended header", () => {
    expect(isAnimatedWebp(webp(0x02))).toBe(true);
    expect(isAnimatedWebp(webp(0x10))).toBe(false);
    expect(isAnimatedWebp(bytes([...ascii("RIFF"), 0, 0, 0, 0, ...ascii("WEBPVP8 ")]))).toBe(false);
  });
});

describe("fittedSize", () => {
  it("keeps the longest edge at 2048 and the shape as it was", () => {
    expect(fittedSize(4032, 3024)).toEqual({ width: MAX_PICTURE_EDGE, height: 1536 });
    expect(fittedSize(1170, 2532)).toEqual({ width: 946, height: MAX_PICTURE_EDGE });
    expect(fittedSize(800, 600)).toEqual({ width: 800, height: 600 });
    expect(fittedSize(10_000, 1)).toEqual({ width: MAX_PICTURE_EDGE, height: 1 });
  });
});

describe("preparePicture", () => {
  it("draws a photo again as a JPEG, so nothing but its pixels goes", async () => {
    const { redraw, asked } = fakeRedraw();
    const prepared = await preparePicture(blob(bytes(JPEG, 5_000_000), "image/jpeg"), redraw);
    // A JPEG cannot be transparent, so it is not searched for it; its canvas is given back.
    expect(asked).toEqual([`redraw ${MAX_PICTURE_EDGE} opaque`, "image/jpeg", "release"]);
    if (!prepared.ok) throw new Error(prepared.problem);
    expect(prepared.picture.mediaType).toBe("image/jpeg");
    expect(base64ToBytes(prepared.picture.dataB64)).toEqual(bytes(JPEG, 500));
    expect(pictureUrl(prepared.picture)).toBe(`data:image/jpeg;base64,${prepared.picture.dataB64}`);
  });

  it("keeps a small PNG a PNG, and makes a large opaque one a JPEG", async () => {
    const small = fakeRedraw({ png: 300_000 });
    const screenshot = await preparePicture(blob(bytes(PNG)), small.redraw);
    expect(screenshot.ok && screenshot.picture.mediaType).toBe("image/png");
    expect(small.asked).toEqual([`redraw ${MAX_PICTURE_EDGE}`, "image/png", "release"]);

    const large = fakeRedraw({ png: 3_000_000 });
    const photo = await preparePicture(blob(bytes(PNG)), large.redraw);
    expect(photo.ok && photo.picture.mediaType).toBe("image/jpeg");
  });

  it("keeps transparency, from a PNG or a still WebP", async () => {
    for (const source of [bytes(PNG), webp()]) {
      const { redraw } = fakeRedraw({ transparent: true, png: 3_000_000 });
      const prepared = await preparePicture(blob(source), redraw);
      expect(prepared.ok && prepared.picture.mediaType).toBe("image/png");
    }
  });

  it("sends a GIF or an animated WebP as it is, never marked redrawn", async () => {
    const redraw = vi.fn<Redraw>();
    for (const source of [bytes(ascii("GIF89a"), 900), webp(0x02)]) {
      const prepared = await preparePicture(blob(source), redraw);
      if (!prepared.ok) throw new Error(prepared.problem);
      expect(base64ToBytes(prepared.picture.dataB64)).toEqual(source);
      expect(prepared.picture).not.toHaveProperty("redrawn");
    }
    expect(redraw).not.toHaveBeenCalled();
  });

  it("marks every picture it drew again", async () => {
    for (const source of [bytes(PNG), bytes(JPEG), webp()]) {
      const prepared = await preparePicture(blob(source), fakeRedraw().redraw);
      expect(prepared.ok && prepared.picture.redrawn).toBe(true);
    }
  });

  it("says why a picture cannot go", async () => {
    const { redraw } = fakeRedraw();
    expect(await preparePicture(blob(bytes(ascii("....ftypheic"))), redraw)).toEqual({ ok: false, problem: "type" });
    expect(await preparePicture(blob(bytes(ascii("GIF89a"), MAX_PICTURE_BYTES + 1)), redraw)).toEqual({
      ok: false,
      problem: "size",
    });
    expect(await preparePicture(blob(bytes(JPEG)), async () => undefined)).toEqual({ ok: false, problem: "unreadable" });
    const unencodable: Redraw = async () => ({ transparent: false, encode: async () => undefined, release: () => {} });
    expect(await preparePicture(blob(bytes(JPEG)), unencodable)).toEqual({ ok: false, problem: "unreadable" });
  });

  it("gives each picture its own id", async () => {
    const { redraw } = fakeRedraw();
    const [first, second] = await Promise.all([
      preparePicture(blob(bytes(JPEG)), redraw),
      preparePicture(blob(bytes(JPEG)), redraw),
    ]);
    expect(first.ok && second.ok && first.picture.id !== second.picture.id).toBe(true);
  });
});

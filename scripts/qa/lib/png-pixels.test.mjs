import { crc32, deflateSync } from "node:zlib";
import { describe, expect, it } from "vitest";
import { png } from "./png-fixture.mjs";
import { colorShare, pngPixels } from "./png-pixels.mjs";

function paeth(left, up, upLeft) {
  const estimate = left + up - upLeft;
  const [a, b, c] = [left, up, upLeft].map((value) => Math.abs(estimate - value));
  if (a <= b && a <= c) return left;
  return b <= c ? up : upLeft;
}

/** An RGBA PNG whose row y uses PNG filter `y % 5`, as a capture tool may;
 * at depth 16 each channel's low byte is 0x5a. */
function filteredRgba(width, height, paint, depth = 8) {
  const step = depth === 16 ? 8 : 4;
  const stride = width * step;
  const raw = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const pixel = paint(x, y);
      raw.set(depth === 16 ? pixel.flatMap((value) => [value, 0x5a]) : pixel, y * stride + x * step);
    }
  }
  const rows = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const filter = y % 5;
    rows[y * (stride + 1)] = filter;
    for (let x = 0; x < stride; x += 1) {
      const at = y * stride + x;
      const left = x >= step ? raw[at - step] : 0;
      const up = y > 0 ? raw[at - stride] : 0;
      const upLeft = y > 0 && x >= step ? raw[at - stride - step] : 0;
      const predictor = [0, left, up, (left + up) >> 1, paeth(left, up, upLeft)][filter];
      rows[y * (stride + 1) + 1 + x] = (raw[at] - predictor) & 0xff;
    }
  }
  const chunk = (type, data) => {
    const length = Buffer.alloc(4);
    length.writeUInt32BE(data.length);
    const tagged = Buffer.concat([Buffer.from(type, "ascii"), data]);
    const checksum = Buffer.alloc(4);
    checksum.writeUInt32BE(crc32(tagged));
    return Buffer.concat([length, tagged, checksum]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([depth, 6, 0, 0, 0], 8);
  const compressed = deflateSync(rows);
  const half = compressed.length >> 1;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    // Captures split their image data over several chunks.
    chunk("IDAT", compressed.subarray(0, half)),
    chunk("IDAT", compressed.subarray(half)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

describe("png pixels", () => {
  it("reads an RGB PNG pixel for pixel", () => {
    const { width, height, channels, data } = pngPixels(png(3, 2, (x, y) => [x * 10, y * 20, 7]));
    expect({ width, height, channels }).toEqual({ width: 3, height: 2, channels: 3 });
    expect([...data]).toEqual([0, 0, 7, 10, 0, 7, 20, 0, 7, 0, 20, 7, 10, 20, 7, 20, 20, 7]);
  });

  it.each([8, 16])("undoes every row filter of a %d-bit RGBA PNG", (depth) => {
    const paint = (x, y) => [(x * 37 + y * 11) & 0xff, (x * y * 5) & 0xff, (255 - x * 3) & 0xff, 200 + (y % 50)];
    const { channels, data } = pngPixels(filteredRgba(40, 12, paint, depth));
    const expected = [];
    for (let y = 0; y < 12; y += 1) for (let x = 0; x < 40; x += 1) expected.push(...paint(x, y));
    expect(channels).toBe(4);
    expect([...data]).toEqual(expected);
  });

  it("counts the share of pixels near a colour", () => {
    // A quarter of the picture is near the mark, as a colour-managed capture shifts it.
    const picture = filteredRgba(20, 20, (x, y) => (x < 10 && y < 10 ? [200, 50, 170, 255] : [255, 255, 255, 255]));
    expect(colorShare(picture, [214, 28, 186], 40)).toBe(0.25);
    expect(colorShare(picture, [214, 28, 186], 10)).toBe(0);
  });

  it("refuses what it can't read", () => {
    expect(() => pngPixels(Buffer.from("not a png"))).toThrow("not a PNG");
    const fourBit = png(1, 1, () => [0, 0, 0]);
    fourBit[24] = 4;
    expect(() => pngPixels(fourBit)).toThrow("unsupported PNG: depth 4");
  });
});

import { inflateSync } from "node:zlib";

const SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
/** Channels of each non-palette colour type. */
const CHANNELS = { 0: 1, 2: 3, 4: 2, 6: 4 };

function paeth(left, up, upLeft) {
  const estimate = left + up - upLeft;
  const toLeft = Math.abs(estimate - left);
  const toUp = Math.abs(estimate - up);
  const toUpLeft = Math.abs(estimate - upLeft);
  if (toLeft <= toUp && toLeft <= toUpLeft) return left;
  return toUp <= toUpLeft ? up : upLeft;
}

/** What PNG row filter `filter` adds back to a byte. */
function predict(filter, left, up, upLeft) {
  switch (filter) {
    case 0: return 0;
    case 1: return left;
    case 2: return up;
    case 3: return (left + up) >> 1;
    case 4: return paeth(left, up, upLeft);
    default: throw new Error(`unknown PNG row filter ${filter}`);
  }
}

/** The pixels of a non-interlaced 8- or 16-bit PNG, such as `screencapture`
 * writes: `{ width, height, channels, data }` with the filters undone and one
 * byte per channel (the high byte of a 16-bit one). */
export function pngPixels(png) {
  if (!png.subarray(0, 8).equals(SIGNATURE)) throw new Error("not a PNG");
  let header;
  const compressed = [];
  for (let offset = 8; offset < png.length; ) {
    const length = png.readUInt32BE(offset);
    const type = png.toString("ascii", offset + 4, offset + 8);
    const data = png.subarray(offset + 8, offset + 8 + length);
    if (type === "IHDR") header = data;
    if (type === "IDAT") compressed.push(data);
    if (type === "IEND") break;
    offset += 12 + length;
  }
  if (!header) throw new Error("PNG without a header");
  const width = header.readUInt32BE(0);
  const height = header.readUInt32BE(4);
  const [depth, colorType, , , interlace] = header.subarray(8, 13);
  const channels = CHANNELS[colorType];
  if ((depth !== 8 && depth !== 16) || !channels || interlace !== 0) {
    throw new Error(`unsupported PNG: depth ${depth}, colour type ${colorType}, interlace ${interlace}`);
  }
  const rows = inflateSync(Buffer.concat(compressed));
  const bytes = depth / 8;
  const step = channels * bytes;
  const stride = width * step;
  const raw = new Uint8Array(stride * height);
  for (let y = 0; y < height; y += 1) {
    const filter = rows[y * (stride + 1)];
    const source = y * (stride + 1) + 1;
    const row = y * stride;
    for (let x = 0; x < stride; x += 1) {
      const left = x >= step ? raw[row + x - step] : 0;
      const up = y > 0 ? raw[row - stride + x] : 0;
      const upLeft = y > 0 && x >= step ? raw[row - stride + x - step] : 0;
      raw[row + x] = (rows[source + x] + predict(filter, left, up, upLeft)) & 0xff;
    }
  }
  const data = bytes === 1 ? raw : raw.filter((_, index) => index % 2 === 0);
  return { width, height, channels, data };
}

/** The share of a PNG's pixels within `tolerance` of `rgb` in every channel. */
export function colorShare(png, rgb, tolerance) {
  const { width, height, channels, data } = pngPixels(png);
  if (channels < 3) return 0;
  let matching = 0;
  for (let pixel = 0; pixel < data.length; pixel += channels) {
    if (rgb.every((value, channel) => Math.abs(data[pixel + channel] - value) <= tolerance)) {
      matching += 1;
    }
  }
  return matching / (width * height);
}

/**
 * The pictures a person sends with a prompt from the Chat tab (#1749): which
 * ones can go, and each made ready to go.
 *
 * The computer takes PNG, JPEG, GIF and WebP, at most five a message and
 * 10 MiB each (`dure_hub_protocol::prompt_image`), and checks every picture
 * again. The phone keeps to the same limits so it can say why before anything
 * leaves, and it makes each picture small first: drawn again with its longest
 * edge at most 2048 px and encoded afresh. A camera photo of several MB then
 * goes as a few hundred KB, and what the file carried besides its pixels,
 * such as where it was taken, stays on the phone. A GIF or an animated WebP
 * goes as it is, so it keeps moving.
 */

import { bytesToBase64 } from "@/lib/platform/base64";

/** The protocol's `MAX_PROMPT_IMAGES`: the desktop's per-message limit. */
export const MAX_PROMPT_PICTURES = 5;

/** The protocol's `MAX_PROMPT_IMAGE_BYTES`. */
export const MAX_PICTURE_BYTES = 10 * 1024 * 1024;

/** The longest edge a picture is drawn at; the agent scales larger ones down anyway. */
export const MAX_PICTURE_EDGE = 2048;

const JPEG_QUALITY = 0.85;

/**
 * A PNG without transparency stays a PNG up to this size once drawn again,
 * so a screenshot's text stays sharp. A larger one is a photo saved as PNG.
 */
const SHARP_PNG_BYTES = 1024 * 1024;

/** The types every client draws and the computer reads back. */
export type PictureType = "image/png" | "image/jpeg" | "image/gif" | "image/webp";

/** One picture ready to go: its type and its bytes, in base64 as the app hands bytes to Rust. */
export interface PromptPicture {
  /** Tells two pictures apart in the composer, even with the same bytes. */
  readonly id: string;
  readonly mediaType: PictureType;
  readonly dataB64: string;
  /**
   * Drawn again on a canvas, which keeps nothing of the file it came from.
   * Only such a picture is kept past the app (keptPictures.ts); a GIF or an
   * animated WebP goes as the file's own bytes and is not.
   */
  readonly redrawn?: true;
}

/** Why a picture cannot go. */
export type PictureProblem =
  /** Not PNG, JPEG, GIF or WebP. */
  | "type"
  /** Over 10 MiB even after it was made small. */
  | "size"
  /** More than five in one message. */
  | "count"
  /** Its bytes do not draw. */
  | "unreadable";

export type PreparedPicture =
  | { readonly ok: true; readonly picture: PromptPicture }
  | { readonly ok: false; readonly problem: PictureProblem };

/** The protocol's `PromptImageType::sniff`: the type a picture's leading bytes show. */
export function pictureType(bytes: Uint8Array): PictureType | undefined {
  const starts = (...prefix: number[]) => prefix.every((byte, index) => bytes[index] === byte);
  const text = (from: number, word: string) =>
    [...word].every((char, index) => bytes[from + index] === char.charCodeAt(0));
  if (starts(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a)) return "image/png";
  if (starts(0xff, 0xd8, 0xff)) return "image/jpeg";
  if (text(0, "GIF87a") || text(0, "GIF89a")) return "image/gif";
  if (bytes.length >= 12 && text(0, "RIFF") && text(8, "WEBP")) return "image/webp";
  return undefined;
}

/**
 * A WebP whose extended header says it is animated: a `VP8X` chunk first,
 * with its animation flag set.
 */
export function isAnimatedWebp(bytes: Uint8Array): boolean {
  const VP8X = [0x56, 0x50, 0x38, 0x58];
  return VP8X.every((byte, index) => bytes[12 + index] === byte) && ((bytes[20] ?? 0) & 0x02) !== 0;
}

/** `width`×`height` with its longest edge at most `edge`, never larger than it was. */
export function fittedSize(width: number, height: number, edge = MAX_PICTURE_EDGE): { width: number; height: number } {
  const scale = Math.min(1, edge / Math.max(width, height));
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
  };
}

/** A picture drawn again at its fitted size, ready to encode. */
interface Redrawn {
  /** Some pixel is not fully opaque. */
  readonly transparent: boolean;
  /** Undefined when the platform cannot encode it. */
  encode(type: "image/png" | "image/jpeg", quality?: number): Promise<Blob | undefined>;
  /** Give back the memory it was drawn in. */
  release(): void;
}

/**
 * How a picture is drawn again; the canvas in the app, a stand-in in tests.
 * An `opaque` picture (a JPEG) is not searched for transparency.
 */
export type Redraw = (picture: Blob, edge: number, opaque: boolean) => Promise<Redrawn | undefined>;

/** An id no picture of another run has either: a kept set is matched by its ids. */
function pictureId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(8));
  return `picture-${Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

/**
 * Make one picture ready to go, or say why it cannot. A still picture is drawn
 * again at its fitted size: as PNG when it is transparent, or when it was a
 * PNG that stays small (a screenshot); otherwise as JPEG.
 */
export async function preparePicture(picture: Blob, redraw: Redraw = redrawOnCanvas): Promise<PreparedPicture> {
  const head = new Uint8Array(await picture.slice(0, 32).arrayBuffer());
  const type = pictureType(head);
  if (!type) return { ok: false, problem: "type" };
  let output: Blob | undefined = picture;
  if (type !== "image/gif" && !(type === "image/webp" && isAnimatedWebp(head))) {
    const drawn = await redraw(picture, MAX_PICTURE_EDGE, type === "image/jpeg");
    if (!drawn) return { ok: false, problem: "unreadable" };
    try {
      const png = type === "image/png" || drawn.transparent ? await drawn.encode("image/png") : undefined;
      output = png && (drawn.transparent || png.size <= SHARP_PNG_BYTES)
        ? png
        : await drawn.encode("image/jpeg", JPEG_QUALITY);
    } finally {
      drawn.release();
    }
  }
  if (!output) return { ok: false, problem: "unreadable" };
  if (output.size > MAX_PICTURE_BYTES) return { ok: false, problem: "size" };
  const bytes = new Uint8Array(await output.arrayBuffer());
  // The type is what the bytes show, whatever the encoder was asked for.
  const mediaType = pictureType(bytes);
  if (!mediaType || bytes.length === 0) return { ok: false, problem: "unreadable" };
  const ready = { id: pictureId(), mediaType, dataB64: bytesToBase64(bytes) };
  return { ok: true, picture: output === picture ? ready : { ...ready, redrawn: true } };
}

/** Where a picture is shown on the phone: its own bytes, with nothing to release. */
export function pictureUrl(picture: PromptPicture): string {
  return `data:${picture.mediaType};base64,${picture.dataB64}`;
}

/**
 * Draw `picture` on a canvas at its fitted size, upright as its photo's
 * orientation says, so it keeps nothing of the file it came from. The canvas
 * is emptied once encoded: the platform caps what all canvases may hold.
 */
const redrawOnCanvas: Redraw = async (picture, edge, opaque) => {
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(picture, { imageOrientation: "from-image" }).catch(
      // An older WebKit knows no "from-image" and refuses the option; its own
      // default then decides (to check on a device).
      () => createImageBitmap(picture),
    );
  } catch {
    return undefined;
  }
  try {
    const { width, height } = fittedSize(bitmap.width, bitmap.height, edge);
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d");
    if (!context) return undefined;
    context.drawImage(bitmap, 0, 0, width, height);
    let transparent = false;
    if (!opaque) {
      const pixels = context.getImageData(0, 0, width, height).data;
      for (let alpha = 3; alpha < pixels.length; alpha += 4) {
        if (pixels[alpha] !== 255) {
          transparent = true;
          break;
        }
      }
    }
    return {
      transparent,
      encode: (type, quality) =>
        new Promise<Blob | undefined>((resolve) => canvas.toBlob((blob) => resolve(blob ?? undefined), type, quality)),
      release: () => {
        canvas.width = 0;
        canvas.height = 0;
      },
    };
  } finally {
    bitmap.close();
  }
};

/**
 * The images a person attached to a message in Chat (#951), as logic.
 *
 * A transcript answer names each image by its place in the provider's
 * transcript (`ConversationImage`), never by its bytes, so the chat's polls
 * stay small however many screenshots the conversation holds. The chat asks
 * for one image's bytes (`ConversationImageV1`) when its thumbnail comes into
 * view and keeps what it read while it stays open. Which tokens leave the
 * text and how big a thumbnail is are the desktop's rules
 * (`@/lib/agents/chat/imagePresentation`), so a message looks alike on both.
 */

import { withoutImageTokens } from "@/lib/agents/chat/imagePresentation";
import type { ConversationImage, ConversationImageAnswer } from "./ipc";

/** The largest image the computer sends, decoded (`MAX_CONVERSATION_IMAGE_BYTES`). */
export const MAX_CHAT_IMAGE_BYTES = 10 * 1024 * 1024;

/** The image types the phone draws, as the provider names them. */
const SHOWN_TYPES: ReadonlySet<string> = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);

/**
 * A person's message as its bubble shows it: the images it names, and its
 * text without the `[Image #N]` tokens that stand for them. A token with no
 * image stays as written, and so does every token of a message from a
 * computer that names no images.
 */
export function presentImages(
  text: string,
  images: readonly ConversationImage[] = [],
): { readonly text: string; readonly images: readonly ConversationImage[] } {
  const shown = new Set(images.flatMap((image) => (image.paste_id === undefined ? [] : [image.paste_id])));
  return { text: withoutImageTokens(text, shown), images };
}

/**
 * Whether asking could show the image: the transcript holds it inline, the
 * phone draws its type, and the computer would send it. One that fails any
 * of these is unavailable without a question.
 */
export function askable(image: ConversationImage): boolean {
  const size = image.byte_size ?? 0;
  return size > 0 && size <= MAX_CHAT_IMAGE_BYTES && SHOWN_TYPES.has(image.media_type ?? "");
}

/** What the chat learned of one image. */
export type ImageRead = { readonly kind: "image"; readonly url: string } | { readonly kind: "unavailable" };

const UNAVAILABLE: ImageRead = { kind: "unavailable" };

/** One answer as what the chat shows, and whether asking again could change it. */
function fromAnswer(answer: ConversationImageAnswer): { readonly read: ImageRead; readonly keep: boolean } {
  if (answer.outcome === "image" && answer.data_b64 && SHOWN_TYPES.has(answer.media_type ?? "")) {
    return { read: { kind: "image", url: `data:${answer.media_type};base64,${answer.data_b64}` }, keep: true };
  }
  // `unavailable` says the same however often it is asked. A refusal (the
  // conversation moved, the computer was busy) may not, so the next showing
  // asks again.
  return { read: UNAVAILABLE, keep: answer.outcome === "unavailable" };
}

export interface ImageReads {
  /** What a read already found, to draw without waiting. */
  known(conversationId: string, image: ConversationImage): ImageRead | undefined;
  /** The image's bytes, or that it cannot be shown. Never rejects. */
  read(conversationId: string, image: ConversationImage): Promise<ImageRead>;
}

export interface ImageReadOptions {
  /** Questions to the computer at once; each is its own connection. */
  readonly parallel?: number;
  /** How much of what was read is kept, in characters of its data URL. */
  readonly keptChars?: number;
}

/** How the chat asks the computer for one image's bytes. */
export type AskImage = (conversationId: string, image: ConversationImage) => Promise<ConversationImageAnswer>;

/**
 * One chat's image reads. A read in flight is shared by every thumbnail of
 * that image; what was read, or found unavailable, is kept for the next
 * paint, the most recently used first, within `keptChars`. A question that
 * failed is not kept, so the next showing asks again.
 *
 * A chat whose other side answers no image reads (a server) has no `ask`:
 * its messages name no images, and one that did would read as unavailable.
 */
export function createImageReads(
  ask: AskImage | undefined,
  { parallel = 2, keptChars = 48 * 1024 * 1024 }: ImageReadOptions = {},
): ImageReads {
  const kept = new Map<string, ImageRead>();
  const pending = new Map<string, Promise<ImageRead>>();
  const waiting: Array<() => void> = [];
  let keptSize = 0;
  let asking = 0;

  const keyOf = (conversationId: string, image: ConversationImage) =>
    JSON.stringify([conversationId, image.record, image.index]);
  const sizeOf = (read: ImageRead) => (read.kind === "image" ? read.url.length : 0);

  const keep = (key: string, read: ImageRead) => {
    kept.set(key, read);
    keptSize += sizeOf(read);
    for (const [oldest, value] of kept) {
      if (keptSize <= keptChars || oldest === key) break;
      kept.delete(oldest);
      keptSize -= sizeOf(value);
    }
  };

  const turn = <T>(run: () => Promise<T>): Promise<T> =>
    new Promise<T>((resolve, reject) => {
      const start = () => {
        asking += 1;
        run()
          .then(resolve, reject)
          .finally(() => {
            asking -= 1;
            waiting.shift()?.();
          });
      };
      if (asking < parallel) start();
      else waiting.push(start);
    });

  const known = (conversationId: string, image: ConversationImage) => {
    const key = keyOf(conversationId, image);
    const read = kept.get(key);
    if (read) {
      // Used again: the last to leave.
      kept.delete(key);
      kept.set(key, read);
    }
    return read;
  };

  const read = (conversationId: string, image: ConversationImage): Promise<ImageRead> => {
    if (!ask || !askable(image)) return Promise.resolve(UNAVAILABLE);
    const key = keyOf(conversationId, image);
    const found = known(conversationId, image) ?? pending.get(key);
    if (found) return Promise.resolve(found);
    const asked = turn(() => ask(conversationId, image))
      .then(fromAnswer, () => ({ read: UNAVAILABLE, keep: false }))
      .then((answer) => {
        pending.delete(key);
        if (answer.keep) keep(key, answer.read);
        return answer.read;
      });
    pending.set(key, asked);
    return asked;
  };

  return { known, read };
}

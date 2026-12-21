/**
 * The images a person attached to a message in Chat (#951), as logic.
 *
 * A transcript answer names each image by its place in the provider's
 * transcript (`ConversationImage`), never by its bytes, so the chat's polls
 * stay small however many screenshots the conversation holds. The chat asks
 * for one image's bytes (`ConversationImageV1`) when its thumbnail comes into
 * view and keeps what it read while it stays open; a server answers a
 * message's images together, so its thumbnails share one ask
 * ([`askByRecord`]). Which tokens leave the
 * text and how big a thumbnail is are the desktop's rules
 * (`@/lib/agents/chat/imagePresentation`), so a message looks alike on both.
 */

import { withoutImageTokens } from "@/lib/agents/chat/imagePresentation";
import type { ConversationImage } from "./conversationEntryWire";
import type { ConversationImageAnswer } from "./ipc";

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
  // A picture attached as a file is the computer's to judge: its answer
  // named no size or type.
  if (image.attached) return true;
  const size = image.byte_size ?? 0;
  return size > 0 && size <= MAX_CHAT_IMAGE_BYTES && SHOWN_TYPES.has(image.media_type ?? "");
}

/**
 * What the chat learned of one image: its bytes; that it cannot be shown,
 * which asking again would only repeat; or that this ask got no answer (the
 * computer was busy or unreachable, or the conversation moved), which a
 * later ask may.
 */
export type ImageRead =
  | { readonly kind: "image"; readonly url: string }
  | { readonly kind: "unavailable" }
  | { readonly kind: "failed" };

const UNAVAILABLE: ImageRead = { kind: "unavailable" };
const FAILED: ImageRead = { kind: "failed" };

/** One answer as what the chat shows. */
function fromAnswer(answer: ConversationImageAnswer): ImageRead {
  if (answer.outcome === "image") {
    return answer.data_b64 && SHOWN_TYPES.has(answer.media_type ?? "")
      ? { kind: "image", url: `data:${answer.media_type};base64,${answer.data_b64}` }
      : UNAVAILABLE;
  }
  return answer.outcome === "unavailable" ? UNAVAILABLE : FAILED;
}

/**
 * How long a thumbnail waits before asking again after each failed ask, in
 * milliseconds. Past the last, it waits for a tap.
 */
export const IMAGE_RETRY_DELAYS_MS: readonly number[] = [2_000, 5_000, 12_000];

export interface ImageReads {
  /** What a read already found, to draw without waiting. */
  known(conversationId: string, image: ConversationImage): ImageRead | undefined;
  /** The image's bytes, or why not. Never rejects. */
  read(conversationId: string, image: ConversationImage): Promise<ImageRead>;
  /**
   * The chat closed: asks still waiting for their turn are not sent and
   * read as `failed`, and so does every later ask.
   */
  dispose(): void;
}

/** Pictures that were read, as their data URLs, by the image's key. */
export interface ImageCache {
  get(key: string): string | undefined;
  keep(key: string, url: string): void;
  clear(): void;
}

/** Keeps the most recently used pictures, within `keptChars` of their data URLs. */
export function createImageCache(keptChars = 48 * 1024 * 1024): ImageCache {
  const kept = new Map<string, string>();
  let keptSize = 0;
  const take = (key: string) => {
    const url = kept.get(key);
    kept.delete(key);
    keptSize -= url?.length ?? 0;
    return url;
  };
  const keep = (key: string, url: string) => {
    take(key);
    kept.set(key, url);
    keptSize += url.length;
    for (const oldest of kept.keys()) {
      if (keptSize <= keptChars || oldest === key) break;
      take(oldest);
    }
  };
  return {
    keep,
    clear() {
      kept.clear();
      keptSize = 0;
    },
    get(key) {
      const url = take(key);
      // Used again: the last to leave.
      if (url !== undefined) keep(key, url);
      return url;
    },
  };
}

export interface ImageReadOptions {
  /** Questions to the computer at once; each is its own connection. */
  readonly parallel?: number;
  /** Where the pictures read are kept: the chat's own, unless they outlive the chat. */
  readonly cache?: ImageCache;
}

/** How the chat asks the computer for one image's bytes. */
export type AskImage = (conversationId: string, image: ConversationImage) => Promise<ConversationImageAnswer>;

/**
 * One answer of a server's per-record read: the place or reference line it
 * answers (`index`), none for a refusal of the whole record.
 */
type PlacedAnswer = ConversationImageAnswer & { readonly index?: number | null };

/**
 * How the chat asks a server for every image of one message's record, or
 * with `attached` its pictures attached as files: each answer by its place
 * or line, or the one refusal.
 */
export type AskRecordImages = (
  conversationId: string,
  record: number,
  attached: boolean,
) => Promise<readonly PlacedAnswer[]>;

const NOT_THERE: ConversationImageAnswer = { outcome: "unavailable" };

/** The refusal a record's answer is, if it is one. */
const refusal = (record: readonly PlacedAnswer[]) =>
  record[0]?.outcome === "refused" && record[0].index == null ? record[0] : undefined;

/**
 * The images and attached pictures a server said it cannot show, kept for
 * this run as the computer keeps them, so no chat asks for them again.
 */
const unavailableThisRun = new Set<string>();

/**
 * Ask a side that answers a message's images together (a server, which
 * reads the record once per request) one image at a time, as the chat does:
 * the thumbnails of one message share one read of its record, and its
 * pictures attached as files another. What was read is kept for `keptMs`,
 * long enough for the rest of the message's thumbnails to take theirs. A
 * refusal answers for every image of the record; neither it nor a read that
 * failed is kept, so the next ask reads again. One found unavailable is not
 * asked for again this run.
 */
export function askByRecord(read: AskRecordImages, { keptMs = 10_000 } = {}): AskImage {
  const reads = new Map<string, Promise<readonly PlacedAnswer[]>>();
  return (conversationId, image) => {
    const attached = image.attached === true;
    const place = JSON.stringify([conversationId, image.record, image.index, attached]);
    if (unavailableThisRun.has(place)) return Promise.resolve(NOT_THERE);
    const key = JSON.stringify([conversationId, image.record, attached]);
    let answers = reads.get(key);
    if (!answers) {
      const reading = read(conversationId, image.record, attached);
      answers = reading;
      reads.set(key, reading);
      const forget = () => {
        if (reads.get(key) === reading) reads.delete(key);
      };
      // A refusal, of the record or of one picture, is asked about again.
      const refused = (record: readonly PlacedAnswer[]) => record.some((each) => each.outcome === "refused");
      reading.then((record) => (refused(record) ? forget() : setTimeout(forget, keptMs)), forget);
    }
    return answers.then((record) => {
      const answer = refusal(record) ?? record.find((each) => each.index === image.index) ?? NOT_THERE;
      if (answer.outcome === "unavailable") unavailableThisRun.add(place);
      return answer;
    });
  };
}

/**
 * One chat's image reads. A read in flight is shared by every thumbnail of
 * that image. A picture that was read is kept in `cache` for the next paint,
 * and one found unavailable is remembered while this chat is open. An ask that
 * failed is not kept, so the next one asks again.
 *
 * A chat whose other side answers no image reads has no `ask`: its messages
 * name no images, and one that did would read as unavailable.
 */
export function createImageReads(
  ask: AskImage | undefined,
  { parallel = 2, cache = createImageCache() }: ImageReadOptions = {},
): ImageReads {
  const unavailable = new Set<string>();
  const pending = new Map<string, Promise<ImageRead>>();
  /** Asks waiting for their turn: start one, or give it up unsent. */
  const waiting: Array<{ readonly start: () => void; readonly drop: () => void }> = [];
  let asking = 0;
  let disposed = false;

  const keyOf = (conversationId: string, image: ConversationImage) =>
    image.file ?? JSON.stringify([conversationId, image.record, image.index, image.attached === true]);

  /** `run`'s answer in its turn, at most `parallel` at once; `FAILED` unsent once disposed. */
  const turn = (run: () => Promise<ImageRead>): Promise<ImageRead> =>
    new Promise<ImageRead>((resolve) => {
      const start = () => {
        asking += 1;
        run()
          .then(resolve, () => resolve(FAILED))
          .finally(() => {
            asking -= 1;
            if (!disposed) waiting.shift()?.start();
          });
      };
      if (disposed) resolve(FAILED);
      else if (asking < parallel) start();
      else waiting.push({ start, drop: () => resolve(FAILED) });
    });

  const known = (conversationId: string, image: ConversationImage): ImageRead | undefined => {
    const key = keyOf(conversationId, image);
    const url = cache.get(key);
    if (url !== undefined) return { kind: "image", url };
    return unavailable.has(key) ? UNAVAILABLE : undefined;
  };

  const read = (conversationId: string, image: ConversationImage): Promise<ImageRead> => {
    if (!ask || !askable(image)) return Promise.resolve(UNAVAILABLE);
    const key = keyOf(conversationId, image);
    const found = known(conversationId, image) ?? pending.get(key);
    if (found) return Promise.resolve(found);
    const asked = turn(() => ask(conversationId, image).then(fromAnswer)).then((answer) => {
      pending.delete(key);
      // `unavailable` says the same however often it is asked; a failure
      // may not, so it is asked again next time.
      if (answer.kind === "image") cache.keep(key, answer.url);
      else if (answer.kind === "unavailable") unavailable.add(key);
      return answer;
    });
    pending.set(key, asked);
    return asked;
  };

  const dispose = () => {
    disposed = true;
    for (const queued of waiting.splice(0)) queued.drop();
  };

  return { known, read, dispose };
}

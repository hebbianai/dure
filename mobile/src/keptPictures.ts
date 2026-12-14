// The pictures of queued and given-back prompts outlive the app here, in the
// WebView's IndexedDB: localStorage, which keeps the rest of the queue
// (chatQueue.ts), cannot hold them.
//
// - Only redrawn pictures are kept, never a file's own bytes (`original`).
// - A set is kept for seven days at most, and all sets for 64 MiB of base64.
//   A set that would pass the budget evicts the oldest first. A message whose
//   set was evicted or dropped holds it while the app runs; opened again, it
//   says its pictures are gone.
// - Forgetting this phone deletes the database (`forgetKeptPictures`); a
//   delete that could not finish is tried again at the next start, before
//   anything reads it (`KEPT_PICTURES_FORGET_KEY`).

import type { PictureStore } from "./chatQueue";
import { MAX_PICTURE_BYTES, MAX_PROMPT_PICTURES, type PromptPicture } from "./promptPictures";

const MAX_KEPT_PICTURES_BASE64 = 64 * 1024 * 1024;
const MAX_KEPT_PICTURES_AGE_MS = 7 * 24 * 60 * 60 * 1000;
const DATABASE = "dure-chat-pictures";
const PICTURES = "pictures";
const TYPES: ReadonlySet<string> = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);
const BASE64 = /^[A-Za-z0-9+/]*={0,2}$/;
/** One picture's base64 at most: its byte limit, in whole groups of four. */
const MAX_PICTURE_BASE64 = Math.ceil(MAX_PICTURE_BYTES / 3) * 4;

/** In localStorage while a forget's delete of the kept pictures has not finished. */
export const KEPT_PICTURES_FORGET_KEY = "dure.chat.pictures.forget";

/** The key-value store the budget is kept over: IndexedDB, or a map in tests. */
export interface KeptValues {
  entries(): Promise<readonly (readonly [string, unknown])[]>;
  put(key: string, value: unknown): Promise<void>;
  remove(key: string): Promise<void>;
}

interface KeptSet {
  readonly savedAtMs: number;
  readonly pictures: readonly PromptPicture[];
}

/** A kept value as a set, or undefined when it is not one this app wrote. */
function keptSetOf(value: unknown): KeptSet | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { savedAtMs, pictures: items } = value as Record<string, unknown>;
  if (typeof savedAtMs !== "number" || !Number.isFinite(savedAtMs)) return undefined;
  if (!Array.isArray(items) || items.length === 0 || items.length > MAX_PROMPT_PICTURES) return undefined;
  const pictures: PromptPicture[] = [];
  for (const item of items as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { id, mediaType, dataB64 } = item as Record<string, unknown>;
    if (typeof id !== "string" || typeof mediaType !== "string" || !TYPES.has(mediaType)) return undefined;
    if (typeof dataB64 !== "string" || dataB64 === "" || dataB64.length % 4 !== 0) return undefined;
    if (dataB64.length > MAX_PICTURE_BASE64 || !BASE64.test(dataB64)) return undefined;
    if (pictures.some((picture) => picture.id === id)) return undefined;
    pictures.push({ id, mediaType: mediaType as PromptPicture["mediaType"], dataB64 });
  }
  return { savedAtMs, pictures };
}

const sizeOf = (pictures: readonly PromptPicture[]) =>
  pictures.reduce((sum, picture) => sum + picture.dataB64.length, 0);

interface Limits {
  readonly budget?: number;
  readonly maxAgeMs?: number;
  readonly now?: () => number;
}

/**
 * A picture store over `values`, within the budget and the age above. A
 * value that is not a set, is too old, or is past the budget is removed as it
 * is read, the oldest first. A set with a file's own bytes, or larger than
 * the whole budget, is removed rather than written.
 */
export function budgetedPictureStore(
  values: KeptValues,
  { budget = MAX_KEPT_PICTURES_BASE64, maxAgeMs = MAX_KEPT_PICTURES_AGE_MS, now = Date.now }: Limits = {},
): PictureStore {
  const kept = new Map<string, { readonly size: number; readonly savedAtMs: number }>();
  const spent = () => [...kept.values()].reduce((sum, set) => sum + set.size, 0);
  const remove = async (key: string) => {
    kept.delete(key);
    await values.remove(key);
  };
  return {
    async readAll() {
      const sets: [string, KeptSet][] = [];
      for (const [key, value] of await values.entries()) {
        const set = keptSetOf(value);
        if (set && now() - set.savedAtMs <= maxAgeMs) sets.push([key, set]);
        else await values.remove(key);
      }
      // Newest first, while they fit; the older rest are evicted.
      const pictures = new Map<string, readonly PromptPicture[]>();
      for (const [key, set] of sets.sort(([, a], [, b]) => b.savedAtMs - a.savedAtMs)) {
        const size = sizeOf(set.pictures);
        if (spent() + size > budget) {
          await values.remove(key);
          continue;
        }
        kept.set(key, { size, savedAtMs: set.savedAtMs });
        pictures.set(key, set.pictures);
      }
      return pictures;
    },
    async put(key, pictures) {
      const size = sizeOf(pictures);
      if (pictures.some((picture) => picture.original) || size > budget) return remove(key);
      kept.delete(key);
      const oldestFirst = [...kept].sort(([, a], [, b]) => a.savedAtMs - b.savedAtMs);
      for (const [oldest] of oldestFirst) {
        if (spent() + size <= budget) break;
        await remove(oldest);
      }
      const savedAtMs = now();
      await values.put(key, {
        savedAtMs,
        pictures: pictures.map(({ id, mediaType, dataB64 }) => ({ id, mediaType, dataB64 })),
      });
      kept.set(key, { size, savedAtMs });
    },
    remove,
  };
}

function settled<T>(request: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

/** IndexedDB as kept values, or undefined where the WebView has none. */
export function indexedDbValues(factory: IDBFactory | undefined = globalThis.indexedDB): KeptValues | undefined {
  if (!factory) return undefined;
  let opened: Promise<IDBDatabase> | undefined;
  const database = () => {
    opened ??= new Promise<IDBDatabase>((resolve, reject) => {
      const request = factory.open(DATABASE, 1);
      request.onupgradeneeded = () => request.result.createObjectStore(PICTURES);
      request.onsuccess = () => {
        const connection = request.result;
        // Forgetting deletes the database: let it go, and open afresh after.
        connection.onversionchange = () => {
          connection.close();
          opened = undefined;
        };
        // The WebView dropped it (iOS can, in the background): open afresh.
        connection.onclose = () => {
          opened = undefined;
        };
        resolve(connection);
      };
      request.onerror = () => {
        opened = undefined;
        reject(request.error);
      };
    });
    return opened;
  };
  /** Run `use`; after a failure the next use opens the database afresh. */
  const using = async <T>(use: (connection: IDBDatabase) => Promise<T>): Promise<T> => {
    try {
      return await use(await database());
    } catch (error) {
      opened = undefined;
      throw error;
    }
  };
  const write = (act: (store: IDBObjectStore) => IDBRequest) =>
    using(async (connection) => {
      const transaction = connection.transaction(PICTURES, "readwrite");
      act(transaction.objectStore(PICTURES));
      await new Promise<void>((resolve, reject) => {
        transaction.oncomplete = () => resolve();
        transaction.onerror = () => reject(transaction.error);
        transaction.onabort = () => reject(transaction.error);
      });
    });
  return {
    entries: () =>
      using(async (connection) => {
        const store = connection.transaction(PICTURES, "readonly").objectStore(PICTURES);
        const [keys, items] = await Promise.all([settled(store.getAllKeys()), settled(store.getAll())]);
        return keys.flatMap((key, index) => (typeof key === "string" ? [[key, items[index]] as const] : []));
      }),
    put: (key, value) => write((store) => store.put(value, key)),
    remove: (key) => write((store) => store.delete(key)),
  };
}

/**
 * Delete every kept picture with the database, and say whether it is gone:
 * the delete finished and, where the WebView lists its databases, it is no
 * longer listed. A delete another connection holds up finishes when that
 * connection lets go. Never rejects.
 */
export async function forgetKeptPictures(factory: IDBFactory | undefined = globalThis.indexedDB): Promise<boolean> {
  if (!factory) return true;
  try {
    await settled(factory.deleteDatabase(DATABASE));
    if (typeof factory.databases !== "function") return true;
    return !(await factory.databases()).some((database) => database.name === DATABASE);
  } catch {
    return false;
  }
}

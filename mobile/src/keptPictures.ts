// The pictures of queued and given-back prompts outlive the app here, in the
// WebView's IndexedDB: localStorage, which keeps the rest of the queue
// (chatQueue.ts), cannot hold them. Only a budget's worth is kept; a set past
// it lives while the app runs, as before.

import type { PictureStore } from "./chatQueue";
import { MAX_PROMPT_PICTURES, type PromptPicture } from "./promptPictures";

/** The base64 kept at most, over every session. */
const MAX_KEPT_PICTURES_BASE64 = 64 * 1024 * 1024;

const DATABASE = "dure-chat-pictures";
const PICTURES = "pictures";
const TYPES: ReadonlySet<string> = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);
const BASE64 = /^[A-Za-z0-9+/]*={0,2}$/;

/** The key-value store the budget is kept over: IndexedDB, or a map in tests. */
export interface KeptValues {
  entries(): Promise<readonly (readonly [string, unknown])[]>;
  put(key: string, value: unknown): Promise<void>;
  remove(key: string): Promise<void>;
}

/** A kept value as pictures, or undefined when it is not a set this app wrote. */
function picturesOf(value: unknown): readonly PromptPicture[] | undefined {
  if (!Array.isArray(value) || value.length === 0 || value.length > MAX_PROMPT_PICTURES) return undefined;
  const pictures: PromptPicture[] = [];
  for (const item of value as unknown[]) {
    if (typeof item !== "object" || item === null) return undefined;
    const { id, mediaType, dataB64 } = item as Record<string, unknown>;
    if (typeof id !== "string" || typeof mediaType !== "string" || !TYPES.has(mediaType)) return undefined;
    if (typeof dataB64 !== "string" || dataB64 === "" || !BASE64.test(dataB64)) return undefined;
    pictures.push({ id, mediaType: mediaType as PromptPicture["mediaType"], dataB64 });
  }
  return pictures;
}

const sizeOf = (pictures: readonly PromptPicture[]) =>
  pictures.reduce((sum, picture) => sum + picture.dataB64.length, 0);

/**
 * A picture store over `values` that keeps at most `budget` base64 bytes. A
 * value that is not a picture set, or that does not fit, is removed as it is
 * read; a set that would not fit is removed rather than written.
 */
export function budgetedPictureStore(values: KeptValues, budget = MAX_KEPT_PICTURES_BASE64): PictureStore {
  const sizes = new Map<string, number>();
  const spent = () => [...sizes.values()].reduce((sum, size) => sum + size, 0);
  const remove = async (key: string) => {
    sizes.delete(key);
    await values.remove(key);
  };
  return {
    async readAll() {
      const kept = new Map<string, readonly PromptPicture[]>();
      for (const [key, value] of await values.entries()) {
        const pictures = picturesOf(value);
        if (pictures && spent() + sizeOf(pictures) <= budget) {
          kept.set(key, pictures);
          sizes.set(key, sizeOf(pictures));
        } else {
          await remove(key);
        }
      }
      return kept;
    },
    async put(key, pictures) {
      const others = spent() - (sizes.get(key) ?? 0);
      if (others + sizeOf(pictures) > budget) return remove(key);
      await values.put(key, pictures.map(({ id, mediaType, dataB64 }) => ({ id, mediaType, dataB64 })));
      sizes.set(key, sizeOf(pictures));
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
        resolve(connection);
      };
      request.onerror = () => {
        opened = undefined;
        reject(request.error);
      };
    });
    return opened;
  };
  const write = async (act: (store: IDBObjectStore) => IDBRequest) => {
    const transaction = (await database()).transaction(PICTURES, "readwrite");
    act(transaction.objectStore(PICTURES));
    await new Promise<void>((resolve, reject) => {
      transaction.oncomplete = () => resolve();
      transaction.onerror = () => reject(transaction.error);
      transaction.onabort = () => reject(transaction.error);
    });
  };
  return {
    async entries() {
      const store = (await database()).transaction(PICTURES, "readonly").objectStore(PICTURES);
      const [keys, items] = await Promise.all([settled(store.getAllKeys()), settled(store.getAll())]);
      return keys.flatMap((key, index) => (typeof key === "string" ? [[key, items[index]] as const] : []));
    },
    put: (key, value) => write((store) => store.put(value, key)),
    remove: (key) => write((store) => store.delete(key)),
  };
}

/** The phone forgets: every kept picture goes with the database. Never rejects. */
export function forgetKeptPictures(factory: IDBFactory | undefined = globalThis.indexedDB): Promise<void> {
  if (!factory) return Promise.resolve();
  return settled(factory.deleteDatabase(DATABASE)).then(
    () => undefined,
    () => undefined,
  );
}

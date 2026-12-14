import { keepPicturesIn, storedEntriesNamePictures } from "./chatQueue";
import { budgetedPictureStore, KEPT_PICTURES_FORGET_KEY, type KeptValues } from "./keptPictures";

/** How long the app waits for the pictures kept from its last run. */
const KEPT_PICTURES_WAIT_MS = 1_500;

interface AppStart {
  readonly start: () => void;
  readonly storage: Pick<Storage, "getItem" | "setItem" | "removeItem"> | undefined;
  /** The kept pictures' store, or none where the WebView has no IndexedDB. */
  readonly values: KeptValues | undefined;
  /** Delete the kept pictures, saying whether they are gone (`forgetKeptPictures`). */
  readonly forget: () => Promise<boolean>;
  readonly waitMs?: number;
}

/**
 * Start the app once the pictures kept from its last run are taken back, or
 * after `waitMs` at most: a store that is slow, fails or never opens leaves
 * this run's pictures in memory only. With no stored message naming
 * pictures, it starts at once and the store is swept behind it. A forget
 * whose delete did not finish is finished first; until it is, the kept
 * pictures are neither read nor written.
 */
export function startWhenPicturesKept({ start, storage, values, forget, waitMs = KEPT_PICTURES_WAIT_MS }: AppStart): void {
  if (!storage || !values) {
    start();
    return;
  }
  let started = false;
  const go = () => {
    if (started) return;
    started = true;
    start();
  };
  if (storedEntriesNamePictures(storage)) setTimeout(go, waitMs);
  else go();
  const restore = async () => {
    if (storage.getItem(KEPT_PICTURES_FORGET_KEY) !== null) {
      if (!(await forget())) return;
      storage.removeItem(KEPT_PICTURES_FORGET_KEY);
    }
    await keepPicturesIn(storage, budgetedPictureStore(values), () => started);
  };
  // A storage that throws holds nothing to take back.
  void restore().catch(() => undefined).then(go);
}

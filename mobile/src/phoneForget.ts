import { forgetHeldPictures } from "./chatQueue";
import { forgetKeptPictures, KEPT_PICTURES_FORGET_KEY } from "./keptPictures";
import { forgetLeftItems } from "./personalKept";
import { seenPictures } from "./talkFiles";

/**
 * This phone forgets everything, not just its hosts. The origin holds only
 * the app-owned stores and no dependency writes there:
 * - localStorage (settings, commands, key strip, the chat queue). A
 *   whole-origin clear is the one authority for "this phone forgets": it
 *   covers the next store without another edit, and a store an older build
 *   left behind too.
 * - IndexedDB's kept pictures (keptPictures.ts), which go with their database,
 *   and the pictures held for this run. Until the delete is confirmed, a mark
 *   in localStorage has the next start finish it before anything reads them.
 * The pictures agents sent, and the files left in a field, are only in memory,
 * and go from there.
 *
 * `Webview::clear_all_browsing_data()` would do the same from Rust, but it is
 * fire-and-forget on both platforms and unobservable in jsdom.
 */
export function forgetEverything(): void {
  seenPictures.clear();
  forgetLeftItems();
  try {
    forgetHeldPictures(localStorage);
    localStorage.clear();
    localStorage.setItem(KEPT_PICTURES_FORGET_KEY, "1");
  } catch {
    // Private mode or a blocked store: nothing was kept to forget.
  }
  void forgetKeptPictures().then((gone) => {
    if (!gone) return;
    try {
      localStorage.removeItem(KEPT_PICTURES_FORGET_KEY);
    } catch {
      // The next start deletes again, which finds nothing.
    }
  });
}

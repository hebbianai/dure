import { forgetHeldPictures } from "./chatQueue";
import { forgetKeptPictures } from "./keptPictures";

/**
 * This phone forgets everything, not just its hosts. The origin holds only
 * the app-owned stores and no dependency writes there:
 * - localStorage (settings, commands, key strip, the chat queue). A
 *   whole-origin clear is the one authority for "this phone forgets": it
 *   covers the next store without another edit, and a store an older build
 *   left behind too.
 * - IndexedDB's kept pictures (keptPictures.ts), which go with their database,
 *   and the pictures held for this run.
 *
 * `Webview::clear_all_browsing_data()` would do the same from Rust, but it is
 * fire-and-forget on both platforms and unobservable in jsdom.
 */
export function forgetEverything(): void {
  try {
    localStorage.clear();
    forgetHeldPictures(localStorage);
  } catch {
    // Private mode or a blocked store: nothing was kept to forget.
  }
  void forgetKeptPictures();
}

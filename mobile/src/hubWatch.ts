/**
 * Holding a watch on what a chat shows (#592, #827): one owner of when a
 * watch is open, opened again and let go, for every chat the computer can
 * tell of a change (`ipc.hubAgentChatWatch`, `ipc.hubConversationWatch`).
 *
 * A chat says what it wants watched, or nothing (`hold`). The watch opens,
 * and each notice asks the chat to read again (`changed`); the computer's
 * first notice comes as it takes the watch. A watch that ends is opened again
 * later, after a longer wait each time the computer would not take one
 * (`rewatchDelay`). A notice from an earlier watch is ignored, and a watch
 * the computer takes after the chat let it go is stopped at once.
 *
 * While the app is in the background nothing is watched: the watch is let go
 * when the page is hidden and opened again when it shows, so the computer
 * follows nothing for a phone nobody is looking at.
 */

import type { WatchNotice } from "./ipc";

/** How long a chat waits to watch again after a watch ended. */
const REWATCH_MS = 2_000;

/** The longest wait before watching again, however many watches ended in a row. */
export const REWATCH_MAX_MS = 60_000;

/**
 * How long to wait before watching again after `endings` watches in a row
 * ended without the computer taking them: doubled each time, so a computer
 * that keeps refusing costs at most one try a minute.
 */
export function rewatchDelay(endings: number, baseMs: number = REWATCH_MS): number {
  return Math.min(REWATCH_MAX_MS, baseMs * 2 ** Math.max(0, endings - 1));
}

export interface HubWatchOptions {
  /** Open a watch: resolves with the function that stops it, once the computer was reached. */
  readonly open: (onNotice: (notice: WatchNotice) => void) => Promise<() => void>;
  /** Read again: the computer took the watch, or told of a change. */
  readonly changed: () => void;
  /** The watch ended: the chat asks on its interval until one is taken again. */
  readonly ended?: () => void;
  /** The first wait before watching again (`rewatchDelay`). */
  readonly rewatchMs?: number;
}

export interface HubWatch {
  /**
   * Watch `key` — what the chat shows, such as one conversation — or nothing
   * when `undefined`. Another key lets the open watch go and opens a new one;
   * the same key keeps it.
   */
  hold(key: string | undefined): void;
  /** The computer took the open watch: changes arrive as they happen. */
  watched(): boolean;
}

const pageHidden = () => typeof document !== "undefined" && document.visibilityState === "hidden";

export function createHubWatch(options: HubWatchOptions): HubWatch {
  const rewatchMs = options.rewatchMs ?? REWATCH_MS;
  /** What the chat wants watched. */
  let wanted: string | undefined;
  /** A watch is asked for or open. */
  let open = false;
  let watched = false;
  /** Stops the open watch, once the computer took the request. */
  let stop: (() => void) | undefined;
  /** Names the current watch, so a late notice from an earlier one is ignored. */
  let generation = 0;
  /** Watches that ended in a row before the computer took one. */
  let endings = 0;
  let retry: ReturnType<typeof setTimeout> | undefined;

  function release(): void {
    generation += 1;
    stop?.();
    stop = undefined;
    open = false;
    watched = false;
    if (retry !== undefined) clearTimeout(retry);
    retry = undefined;
  }

  function watch(): void {
    if (wanted === undefined || open || pageHidden()) return;
    const current = ++generation;
    const isCurrent = () => current === generation;
    open = true;
    const ended = () => {
      if (!isCurrent()) return;
      release();
      endings += 1;
      if (wanted === undefined || pageHidden()) return;
      retry = setTimeout(() => {
        retry = undefined;
        watch();
      }, rewatchDelay(endings, rewatchMs));
      options.ended?.();
    };
    options
      .open((notice) => {
        if (!isCurrent()) return;
        if (notice === "ended") {
          ended();
          return;
        }
        watched = true;
        endings = 0;
        options.changed();
      })
      .then(
        (stopWatch) => {
          if (isCurrent()) stop = stopWatch;
          else stopWatch();
        },
        ended,
      );
  }

  const pageShown = () => {
    if (pageHidden()) release();
    else watch();
  };

  return {
    hold(key) {
      if (key === wanted) return;
      if (typeof document !== "undefined" && (wanted === undefined) !== (key === undefined)) {
        if (key === undefined) document.removeEventListener("visibilitychange", pageShown);
        else document.addEventListener("visibilitychange", pageShown);
      }
      wanted = key;
      release();
      watch();
    },
    watched: () => watched,
  };
}

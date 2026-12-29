/**
 * Holding a watch on what a chat shows (#592, #827, #2006): one owner of when
 * a watch is open, opened again and let go, for every chat that can be told
 * of a change (`ipc.hubAgentChatWatch`, `ipc.hubConversationWatch`) or handed
 * what changed (`ipc.sshConversationFollow`).
 *
 * A chat says what it wants watched, or nothing (`hold`). The watch opens,
 * and each notice goes to the chat (`changed`); the first comes as the watch
 * is taken. A watch that ends is opened again later, after a longer wait each
 * time one ended without being taken (`rewatchDelay`). A notice from an
 * earlier watch is ignored, and a watch taken after the chat let it go is
 * stopped at once.
 *
 * While the app is in the background nothing is watched: the watch is let go
 * when the page is hidden and opened again when it shows, so nothing is
 * followed for a phone nobody is looking at. A watch the person brings back
 * (the page shown again, or the chat holding it anew) opens at once, with no
 * wait left over from before.
 */


import type { AgentLoadNotice } from "./agentLoadWire";
import type { WatchNotice } from "./ipc";

export type ChatWatch = (
  onNotice: (notice: WatchNotice) => void,
  onLoad: (notice: AgentLoadNotice) => void,
) => Promise<() => void>;

export interface ChatWatchLoad {
  read(notice: AgentLoadNotice): void;
  ended(): void;
}

/** Both callbacks must pass the same generation check, including on a rewatch. */
export function createChatWatch(open: ChatWatch, load: ChatWatchLoad, options: Omit<HubWatchOptions, "open">) {
  return createHubWatch<"changed" | AgentLoadNotice>({
    ...options,
    open: (notify) => open(notify, notify),
    changed: (event) => event === "changed" ? options.changed(event) : load.read(event),
    ended: () => { load.ended(); options.ended?.(); },
  });
}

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

/**
 * What a watch hears: `N` (a change, or what changed), or that it is over.
 * A computer's watch only says `changed`; a server's followed transcript
 * hands over each answer.
 */
export interface HubWatchOptions<N = "changed"> {
  /** Open a watch: resolves with the function that stops it, once it was taken. */
  readonly open: (onNotice: (notice: N | "ended") => void) => Promise<() => void>;
  /** The watch was taken, or told of a change: what it said. */
  readonly changed: (notice: N) => void;
  /** The watch ended: the chat asks on its interval until one is taken again. */
  readonly ended?: () => void;
  /** The first wait before watching again (`rewatchDelay`). */
  readonly rewatchMs?: number;
}

export interface HubWatch {
  /**
   * Watch `key` — what the chat shows, such as one conversation — or nothing
   * when `undefined`. Another key lets the open watch go and opens a new one;
   * the same key keeps it. When a provisional key becomes known, a live
   * watch on `keepOpenFrom` already covers it, but a retry should not wait.
   */
  hold(key: string | undefined, keepOpenFrom?: string): void;
  /** The computer took the open watch: changes arrive as they happen. */
  watched(): boolean;
}

const pageHidden = () => typeof document !== "undefined" && document.visibilityState === "hidden";

export function createHubWatch<N = "changed">(options: HubWatchOptions<N>): HubWatch {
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
        options.changed(notice as N);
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
    if (pageHidden()) {
      release();
      return;
    }
    endings = 0;
    watch();
  };

  return {
    hold(key, keepOpenFrom) {
      if (key === wanted) return;
      if (open && wanted === keepOpenFrom && key !== undefined) {
        wanted = key;
        return;
      }
      if (typeof document !== "undefined" && (wanted === undefined) !== (key === undefined)) {
        if (key === undefined) document.removeEventListener("visibilitychange", pageShown);
        else document.addEventListener("visibilitychange", pageShown);
      }
      wanted = key;
      endings = 0;
      release();
      watch();
    },
    watched: () => watched,
  };
}

/**
 * When a chat asks for its transcript again, besides a turn starting or
 * ending (#361, #592, #827, #2006): on a slow interval while it is shown, and
 * through a computer's watch while shown or a server's stream while working.
 *
 * A computer's watch (`watch`) says the transcript grew, and the chat reads
 * it with its cursor. A server, where every read is a new SSH exec channel,
 * hands the answers over on one stream instead (`follow`), and only once an
 * answer named where its read ended, which only a server that serves the
 * stream does. While a watch is open and answering the interval asks nothing;
 * while one waits to be opened again (`hubWatch.ts`), the interval keeps the
 * chat moving.
 */

import type { ChatTranscript } from "./chat";
import { isCommandError } from "./commandError";
import { type ChatWatch, type ChatWatchLoad, createChatWatch, createHubWatch } from "./hubWatch";
import type { ConversationCursor, ConversationTranscriptAnswer } from "./ipc";
import type { FollowNotice } from "./watchCommands";

/** What can tell a chat that its transcript grew. */
export interface ChatWatchSources {
  /**
   * Be told when the transcript grows (`ipc.hubConversationWatch`). Given
   * only when the catalog entry carries `chat_watch`.
   */
  readonly watch?: ChatWatch;
  /**
   * Be handed each answer as the transcript grows, read on from `after`
   * (`ipc.sshConversationFollow`). Given for a server's session.
   */
  readonly follow?: (
    after: ConversationCursor | undefined,
    onNotice: (notice: FollowNotice) => void,
  ) => Promise<() => void>;
}

/** The chat the schedule asks for. */
export interface ChatScheduleTarget {
  /** What the chat shows now. */
  readonly shown: () => ChatTranscript | undefined;
  /** Read the transcript again. */
  readonly refresh: () => void;
  /** What else the interval asks for. */
  readonly tick: () => void;
  /** An answer a server's stream handed over, read on from the cursor `from`. */
  readonly offer: (answer: ConversationTranscriptAnswer, from: ConversationCursor | undefined) => void;
}

export interface ChatSchedule {
  /** Ask on the interval, or stop. */
  poll(on: boolean): void;
  /** Hold a watch while `wanted`, or let it go. */
  hold(wanted: boolean): void;
}

/** An answer a server's stream handed over, and the cursor it read on from. */
interface FollowedAnswer {
  readonly answer: ConversationTranscriptAnswer;
  readonly from: ConversationCursor | undefined;
}

export function createChatSchedule(
  sources: ChatWatchSources & { readonly pollMs: number; readonly load: ChatWatchLoad },
  target: ChatScheduleTarget,
): ChatSchedule {
  let timer: ReturnType<typeof setInterval> | undefined;
  let wanted = false;
  /** A server that refused the stream is not asked for it again. */
  let followRefused = false;
  const watcher = sources.watch
    ? createChatWatch(sources.watch, sources.load, { changed: () => target.refresh() })
    : sources.follow
      ? createHubWatch<FollowedAnswer>({
          open: openFollow(sources.follow),
          changed: ({ answer, from }) => target.offer(answer, from),
        })
      : undefined;

  // A hub watches the session even before it has a transcript. Keep that
  // watch for the first conversation, then renew when the conversation changes.
  let firstConversation: string | undefined;
  function key(): string | undefined {
    const shown = target.shown();
    if (!wanted || (sources.follow && (followRefused || !shown?.cursor?.transcript))) return undefined;
    if (sources.watch) {
      firstConversation ??= shown?.conversationId;
      return shown?.conversationId === firstConversation ? "initial" : `conversation:${shown?.conversationId}`;
    }
    return shown?.conversationId;
  }

  /** Open the stream from what is shown now: each answer read on from the one before it. */
  function openFollow(follow: NonNullable<ChatWatchSources["follow"]>) {
    return (onNotice: (notice: FollowedAnswer | "ended") => void) => {
      let from = target.shown()?.cursor;
      return follow(from, (notice) => {
        if (notice === "ended") {
          onNotice("ended");
          return;
        }
        const read = from;
        from = notice.answer.cursor ?? from;
        onNotice({ answer: notice.answer, from: read });
      }).catch((error: unknown) => {
        if (isCommandError(error) && error.code === "conversation_server_update_required") {
          followRefused = true;
          watcher?.hold(key());
        }
        throw error;
      });
    };
  }

  return {
    poll(on) {
      if (!on) {
        if (timer !== undefined) clearInterval(timer);
        timer = undefined;
        return;
      }
      if (timer !== undefined) return;
      timer = setInterval(() => {
        if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
        // A watch that is open and answering tells of every change.
        if (!watcher?.watched()) target.refresh();
        target.tick();
      }, sources.pollMs);
    },
    hold(next) {
      wanted = next;
      watcher?.hold(key());
    },
  };
}

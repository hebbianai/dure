/**
 * One message of a session's chat log (`chat.chatLines`): a bubble with the
 * pictures it names, a compaction's folded row (`chatSummaryRow.ts`), or
 * Dure's inbox wake (`chatInboxWakeRow.ts`); and the log of a transcript's
 * lines that every chat of a terminal agent draws ([`createTranscriptLog`]).
 */

import { type ChatRow, type ChatTranscript, chatLines } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import type { ChatFrame, LogRow } from "./chatFrame";
import type { AskImage } from "./chatImages";
import { type ChatImages, createChatImages } from "./chatImagesView";
import { inboxWakeRow } from "./chatInboxWakeRow";
import { messageRow } from "./chatMessageRow";
import { summaryRow } from "./chatSummaryRow";
import { toolRunRow } from "./chatToolRun";
import { isToolRun } from "./chatTools";
import { messagePictures, picturesKey } from "./messagePictures";
import { heldPictures } from "./sentPictures";

export interface ChatLogRowOptions {
  readonly copyText: CopyText;
  readonly images: ChatImages;
  /** Images are named by their place in this conversation's transcript. */
  readonly conversationId: string | undefined;
  /** The summaries and inbox wakes the person opened, by row key. */
  readonly opened: Set<string>;
}

export function chatLogRow(row: ChatRow, options: ChatLogRowOptions): LogRow {
  const { copyText, images, conversationId, opened } = options;
  // Pictures this phone sent show while it holds them, then the ones the
  // computer shows when asked; other files by name.
  const files = heldPictures(row.files);
  const key = JSON.stringify([
    row.role,
    row.text,
    row.truncated,
    picturesKey(conversationId, row.images, files),
    row.summary,
    row.inboxWake,
    row.replyTo,
  ]);
  const { summary, inboxWake } = row;
  if (summary) return { key, draw: () => summaryRow(summary, copyText, opened, key) };
  // Opened, a wake stays open while a later answer names more of its
  // messages: its prompt, which names the wake, keys it.
  if (inboxWake) {
    return { key, draw: () => inboxWakeRow(inboxWake, copyText, opened, JSON.stringify(["inbox_wake", row.text])) };
  }
  return {
    key,
    draw: () =>
      messageRow(
        row.role,
        row.text,
        row.truncated,
        copyText,
        messagePictures(images, conversationId, row.images, files),
        files.others,
        row.replyTo,
      ),
  };
}

interface TranscriptLog {
  /** Draw `transcript`'s messages, or none before the first read. */
  show(transcript: ChatTranscript | undefined): void;
  dispose(): void;
}

/**
 * A terminal agent's transcript in `frame`'s log, as its live chat
 * (`chatView.ts`) and its ended one (`endedChatView.ts`) both draw it: the
 * pictures the messages name read from the computer by `readImage`, the
 * runs of tool calls between them (`chatToolRun.ts`), the summaries, wakes
 * and runs the person opened kept open, and `older` shown while earlier
 * messages are left out. An appended message adds its row and, with the
 * window full, takes the oldest off the front; every other row stays as
 * drawn, images and all. A run of tool calls that grew or changed is drawn
 * again, with the rows after it.
 */
export function createTranscriptLog(
  frame: ChatFrame,
  older: HTMLElement,
  options: {
    readonly copyText: CopyText;
    readonly readImage?: AskImage;
    readonly holdBack?: (close: () => void) => () => void;
  },
): TranscriptLog {
  const images = createChatImages({ ask: options.readImage, root: frame.scroll, holdBack: options.holdBack });
  const opened = new Set<string>();
  return {
    show(transcript) {
      frame.keepPlace(() => {
        older.hidden = !transcript || transcript.historyComplete;
        const conversationId = transcript?.conversationId ?? transcript?.cursor?.conversation_id;
        frame.showRows(
          chatLines(transcript ?? { entries: [] }).map((line) =>
            isToolRun(line)
              ? toolRunRow(line, opened)
              : chatLogRow(line, { copyText: options.copyText, images, conversationId, opened }),
          ),
        );
        images.prune();
      });
    },
    dispose: () => images.dispose(),
  };
}

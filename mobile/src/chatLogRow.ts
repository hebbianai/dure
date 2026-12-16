/**
 * One row of a session's chat log (`chat.chatRows`): a message bubble with
 * the pictures it names, a compaction's folded row (`chatSummaryRow.ts`), or
 * Dure's inbox wake (`chatInboxWakeRow.ts`).
 */

import type { ChatRow } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import type { LogRow } from "./chatFrame";
import type { ChatImages } from "./chatImagesView";
import { inboxWakeRow } from "./chatInboxWakeRow";
import { messageRow } from "./chatMessageRow";
import { summaryRow } from "./chatSummaryRow";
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
      ),
  };
}

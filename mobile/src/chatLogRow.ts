/**
 * One row of a session's chat log (`chat.chatRows`): a message bubble with
 * the pictures it names, or a compaction's folded row (`chatSummaryRow.ts`).
 */

import type { ChatRow } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import type { LogRow } from "./chatFrame";
import type { ChatImages } from "./chatImagesView";
import { messageRow } from "./chatMessageRow";
import { summaryRow } from "./chatSummaryRow";
import { pictureStrip } from "./composerPictures";
import { heldPictures } from "./sentPictures";

export interface ChatLogRowOptions {
  readonly copyText: CopyText;
  readonly images: ChatImages;
  /** Images are named by their place in this conversation's transcript. */
  readonly conversationId: string | undefined;
  /** The summaries the person opened, by row key. */
  readonly opened: Set<string>;
}

export function chatLogRow(row: ChatRow, options: ChatLogRowOptions): LogRow {
  const { copyText, images, conversationId, opened } = options;
  // Pictures this phone sent show while it holds them; other files by name.
  const files = heldPictures(row.files);
  const key = JSON.stringify([
    row.role,
    row.text,
    row.truncated,
    row.images,
    row.images.length > 0 ? conversationId : undefined,
    files.pictures.map((picture) => picture.id),
    files.names,
    row.summary,
  ]);
  const { summary } = row;
  if (summary) return { key, draw: () => summaryRow(summary, copyText, opened, key) };
  return {
    key,
    draw: () =>
      messageRow(
        row.role,
        row.text,
        row.truncated,
        copyText,
        row.images.length > 0 ? images.render(conversationId, row.images) : pictureStrip(files.pictures),
        files.names,
      ),
  };
}

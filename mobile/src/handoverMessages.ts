import { deletedMessages } from "./agentChat";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { type ChatTranscript, userMatches } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import type { Flight } from "./chatDelivery";
import type { QueuedPrompt, Returned } from "./chatQueue";
import { queuedLook, messageRow } from "./chatMessageRow";
import { t } from "./i18n";
import type { PromptPicture } from "./promptPictures";

export interface TerminalDraft {
  readonly episode: string;
  readonly text: string;
  readonly pictures: readonly PromptPicture[];
  readonly held: readonly string[];
  readonly queueKey?: string;
  readonly queued?: QueuedPrompt;
  /** Keep the answer even if it lands between the two controllers. */
  readonly flight?: Flight;
  readonly returned?: Returned;
}

/** Chat reports a queue preview or an in-place held message. Show the receipt
 * only until that row arrives. The queue may cut the words short. */
export function missingReceipts(texts: readonly string[], timeline?: AgentChatTimeline) {
  const previews = timeline?.queued.map((entry) => entry.preview) ?? [];
  const deleted = deletedMessages(timeline?.items ?? []);
  for (const item of timeline?.items ?? []) {
    if (item.kind === "message" && (item.held || deleted.has(item.client_message_id ?? ""))) previews.push(item.text);
  }
  return texts.filter((text) => {
    const index = previews.findIndex((preview) => text.startsWith(preview.replace(/…$/, "")));
    if (index < 0) return true;
    previews.splice(index, 1);
    return false;
  });
}

export function waitingRow(text: string, copy: CopyText, caption?: string) {
  return queuedLook(messageRow("user", text, false, copy), caption ?? t("agentChat.held"));
}

/** The hub types each person_message separately. InboxMessage.typed replaces
 * tabs with spaces. Match the entire framed entry, never a quote inside it. */
function receiptMatches(page: ChatTranscript | undefined, text: string) {
  return userMatches(page, text, `Message from the person\n\n${text.replaceAll("\t", " ")}`);
}

/** The terminal has no transcript entry until the hub releases the message.
 * A completed turn alone cannot settle it. Count repeated words separately. */
export function terminalReceipts() {
  let held: { text: string; conversation?: string; before: number }[] = [];
  function add(text: string, page?: ChatTranscript, heldBefore?: number) {
    const before = heldBefore ?? receiptMatches(page, text) + held.filter((item) => item.text === text).length;
    held.push({ text, conversation: page?.conversationId, before });
  }
  return {
    add,
    texts: () => held.map((item) => item.text),
    read(page: ChatTranscript) {
      const earlier = new Map<string, number>();
      held = held.filter((item) => {
        if (item.conversation !== page.conversationId) {
          item.before = earlier.get(item.text) ?? 0;
          earlier.set(item.text, item.before + 1);
          item.conversation = page.conversationId;
        }
        return receiptMatches(page, item.text) <= item.before;
      });
    },
  };
}

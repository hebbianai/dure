/** One item of a Chat agent's conversation, as the phone draws it. */
import { splitPromptAttachments } from "@/lib/agents/attachmentPrompt";
import { parseSkippedHooks } from "@/lib/agents/chat/skippedHooks";
import { turnErrorDetail } from "@/lib/agents/chat/turnFailureReason";
import { type AgentChatRecovery, statusKey, unconfirmedKey, unconfirmedMessage } from "./agentChat";
import { detailText, failedTurnRow, type FailureLook } from "./agentChatFailureRow";
import { chatItemNotice } from "./agentChatItemNotice";
import type { AgentChatItem } from "./agentChatItemWire";
import { attachedFiles } from "./chat";
import type { CopyText } from "./chatCodeBlock";
import type { LogRow } from "./chatFrame";
import { messageRow, queuedLook, sendAgainControl, withMeta, withSendAgain } from "./chatMessageRow";
import { noticeRow } from "./chatNoticeRow";
import { skippedHooksRow } from "./chatSkippedHooksRow";
import { summaryRow } from "./chatSummaryRow";
import { cloudChangesRow, type CloudQuestion, knownPlace } from "./cloudChanges";
import { element } from "./dom";
import { t } from "./i18n";
import type { RequestPresses } from "./requestPress";

/** The line of a delivery that could not be confirmed, from what the backend wrote. */
function unconfirmedText(written: string): string {
  const key = unconfirmedKey(written);
  return key ? t(key) : written;
}

/** How one item draws. `failure`: the turn it ends failed, and the computer
 * said why. `unconfirmed`: it is a message nobody knows reached the agent, and
 * what the computer wrote about that. `deleted`: it is a message its sender
 * deleted (#5097). */
export interface ItemRowContext {
  readonly compacting?: string;
  readonly copyText: CopyText;
  readonly opened: Set<string>;
  readonly failure?: FailureLook;
  readonly presses: RequestPresses;
  readonly unconfirmed?: string;
  readonly deleted?: boolean;
  readonly again?: { disabled: boolean; why?: string; send: () => void };
  readonly recover: (recovery: AgentChatRecovery) => void;
  readonly onRemove?: () => void;
  /** Whether to bring its changes out of the cloud, while that is open. */
  readonly question?: CloudQuestion;
}

/** A person's message, or one of theirs that waits: their words with the files
 * they attached by name (`splitPromptAttachments`), as a terminal agent's chat
 * draws them. */
export function personRow(text: string, truncated: boolean, copyText: CopyText): HTMLElement {
  const { body, attachments, replyTo } = splitPromptAttachments(text);
  return messageRow("user", body, truncated, copyText, undefined, attachedFiles(attachments), replyTo);
}

export function itemRow(item: AgentChatItem, context: ItemRowContext): LogRow | undefined {
  const { copyText, opened, failure, presses, unconfirmed, again, recover, onRemove } = context;
  const heldCaption = item.kind === "message" && item.held ? context.compacting ?? t("agentChat.held") : undefined;
  const { question } = context;
  const deleted = item.kind === "message" && item.role === "user" && context.deleted === true;
  const row = (draw: () => HTMLElement): LogRow => ({
    key: JSON.stringify([item, failure, unconfirmed, again, heldCaption, question, deleted]),
    draw,
  });
  const deliveryLine = (line: HTMLElement) => {
    if (!again) return line;
    const control = sendAgainControl();
    control.button.disabled = again.disabled;
    control.note.textContent = again.why ?? "";
    control.button.addEventListener("click", again.send);
    return withSendAgain(line, control);
  };
  switch (item.kind) {
    case "message": {
      // The sentence stands in the message's place, as in a Work
      // conversation, also where its words were read before. Nothing stands
      // under it.
      if (deleted)
        return row(() => {
          const drawn = messageRow("user", t("talk.deleted"), false, copyText);
          drawn.classList.add("chat__row--deleted");
          return drawn;
        });
      if (item.text.trim() === "") return undefined;
      // Dure's notice reads as the desktop draws it; one this phone can't
      // read, as the message it is.
      const notice = item.role === "user" ? chatItemNotice(item.notice) : undefined;
      return row(() => {
        const message = notice
          ? noticeRow(
              notice,
              { markdown: item.text, truncated: item.truncated === true },
              copyText,
              opened,
              `notice:${item.sequence}`,
            )
          : item.role === "user"
            ? personRow(item.text, item.truncated === true, copyText)
            : messageRow(item.role, item.text, item.truncated === true, copyText);
        if (unconfirmed !== undefined) {
          return withMeta(message, deliveryLine(element("span", "chat__meta-text", unconfirmedText(unconfirmed))));
        }
        // The agent has it but has not taken it up: it keeps its place.
        return heldCaption ? queuedLook(message, heldCaption) : message;
      });
    }
    case "status":
      return row(() =>
        failure ? failedTurnRow(failure, presses, recover, onRemove, deliveryLine) : element("p", "agent-chat__status-row", t(statusKey(item.state))),
      );
    case "error":
      return row(() =>
        // Here only while its message is not (`shownItems`).
        unconfirmedMessage(item) !== undefined
          ? element("p", "agent-chat__status-row", unconfirmedText(item.message))
          : element("p", "agent-chat__error-row", detailText(turnErrorDetail(item))),
      );
    case "conversation_summary":
      return row(() => summaryRow(item, copyText, opened, String(item.sequence)));
    case "skipped_hooks": {
      const skipped = parseSkippedHooks({ count: item.count, hooks: item.hooks ?? [] });
      return skipped && row(() => skippedHooksRow(skipped, opened, `hooks:${item.sequence}`));
    }
    case "cloud_changes":
      return knownPlace(item) ? row(() => cloudChangesRow(item, question, presses)) : undefined;
    default:
      return undefined;
  }
}

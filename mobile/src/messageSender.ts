/**
 * How the phone names who sent a message an agent was told, in both chats'
 * rows (`chatNoticeRow.ts`, `chatInboxWakeRow.ts`): an agent on another
 * backend by its Run name there, else a short form of its ID, on this
 * computer's profile of that backend; a sender's own label quoted, as the
 * claim it is.
 */

import { remoteAgentName } from "@/lib/interactions/framedMessage";
import { t } from "./i18n";

export function remoteSenderName(remote: {
  readonly profileId: string;
  readonly agentId: string;
  readonly name?: string;
}): string {
  return t("agentChat.notice.remoteSender", { agent: remoteAgentName(remote), backend: remote.profileId });
}

export function labelSenderName(label: string): string {
  return t("agentChat.notice.labelSender", { label });
}

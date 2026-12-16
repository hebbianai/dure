/**
 * Dure's notice in a chat-owned agent's conversation (#2012, #1799), as the
 * desktop draws it (`ChatNotice`): one quiet line in the agent's turn, never
 * the person's bubble. What became of a Chat lead's child Runs opens onto
 * what the lead was told; a message from an agent on another backend says
 * who it is from and its first line, and opens onto the rest. Never the frame
 * the agent read, which names the sender by ID.
 */

import { agentNoticeGroups, agentNoticeTone } from "@/lib/agents/chat/agentNotice";
import { framedMessagePreview, remoteAgentName } from "@/lib/interactions/framedMessage";
import iconBell from "./assets/icon-bell.svg";
import iconBellRing from "./assets/icon-bell-ring.svg";
import iconInbox from "./assets/icon-inbox.svg";
import type { AgentChatItemNotice } from "./agentChatItemNotice";
import type { CopyText } from "./chatCodeBlock";
import { markdownBlocks } from "./chatMessageRow";
import { foldedRow } from "./chatSummaryRow";
import { element, glyph, withMessageLang } from "./dom";
import { currentLanguage, t } from "./i18n";

type ChildResults = Extract<AgentChatItemNotice, { kind: "child_results" }>;
type RemoteMessage = Extract<AgentChatItemNotice, { kind: "remote_message" }>;

/** The message a notice is, as the computer sent it. */
interface Told {
  readonly markdown: string;
  /** The computer cut it, as it cuts a long message. */
  readonly truncated: boolean;
}

/**
 * The row for `notice`, the message `told` is. `opened` holds the keys of the
 * rows the person opened, so one stays open when the log draws it again;
 * `key` names this one.
 */
export function noticeRow(
  notice: AgentChatItemNotice,
  told: Told,
  copyText: CopyText,
  opened: Set<string>,
  key: string,
): HTMLElement {
  const row = element("div", "chat__notice");
  row.dataset.notice = notice.kind;
  row.append(
    notice.kind === "remote_message"
      ? remoteMessage(notice, told, copyText, opened, key)
      : childResults(notice, told, copyText, opened, key),
  );
  return row;
}

/** What the row opens onto: `markdown`, and the cut mark when the computer cut it. */
function opensOnto(markdown: string, truncated: boolean, copyText: CopyText): HTMLElement[] {
  if (markdown.trim() === "") return [];
  const body = markdownBlocks(markdown, copyText);
  if (truncated) body.push(element("p", "chat__truncated", t("chat.truncated")));
  return body;
}

/** The children and what became of each, grouped by outcome; with more than
 * one child, how many need a look first. A child that asks the lead to act
 * rings the bell in the attention colour. Nothing a child wrote is part of
 * the line. */
function childResults(
  notice: ChildResults,
  told: Told,
  copyText: CopyText,
  opened: Set<string>,
  key: string,
): HTMLElement {
  const list = new Intl.ListFormat(currentLanguage(), { type: "conjunction" });
  const phrases = agentNoticeGroups(notice, () => undefined).map(({ outcome, names }) =>
    t(`agentChat.notice.${outcome}.${names.length === 1 ? "one" : "other"}`, { names: list.format(names) }),
  );
  const said =
    notice.parts.length === 1 ? phrases : [t("agentChat.notice.many", { count: notice.parts.length }), ...phrases];
  const attention = agentNoticeTone(notice) === "attention";
  return foldedRow(
    {
      icon: glyph(
        attention ? iconBellRing : iconBell,
        14,
        attention ? "chat__summary-icon chat__notice-icon--attention" : "chat__summary-icon",
      ),
      parts: said.map((phrase) => element("span", "chat__summary-part", phrase)),
      body: opensOnto(told.markdown, told.truncated, copyText),
    },
    opened,
    key,
  );
}

/** Who a remote message is from, as the app names it (a relayed sender is a
 * claim, quoted), and the first line of what was written, whole: the row
 * opens onto the rest. */
function remoteMessage(
  notice: RemoteMessage,
  told: Told,
  copyText: CopyText,
  opened: Set<string>,
  key: string,
): HTMLElement {
  const { remote, label } = notice.sender;
  const from = remote
    ? t("agentChat.notice.remoteSender", { agent: remoteAgentName(remote), backend: remote.profileId })
    : t("agentChat.notice.labelSender", { label });
  const { title, text } = framedMessagePreview(told.markdown);
  return foldedRow(
    {
      icon: glyph(iconInbox, 14, "chat__summary-icon"),
      parts: [element("span", "chat__summary-part", t("agentChat.notice.remoteMessage", { sender: from }))],
      under: title ? withMessageLang(element("span", "chat__notice-quote", title), title) : undefined,
      body: opensOnto(text, told.truncated, copyText),
    },
    opened,
    key,
  );
}

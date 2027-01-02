/**
 * Dure's notice in a chat-owned agent's conversation (#2012, #1799, #2790),
 * as the desktop draws it (`ChatNotice`): one quiet line in the agent's turn,
 * never the person's bubble. Child results, account and provider moves,
 * and unknown notices open onto what the agent was told. A message
 * from an agent on another backend says who it is
 * from and its first line, in two lines at most, and opens onto the whole
 * message when there is more. Never the frame the agent read, which names
 * the sender by ID.
 */

import { agentNoticeGroups, agentNoticeTone } from "@/lib/agents/chat/agentNotice";
import { stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { framedMessagePreview, remoteQuote } from "@/lib/interactions/framedMessage";
import iconArrowLeftRight from "./assets/icon-arrow-left-right.svg";
import iconBell from "./assets/icon-bell.svg";
import iconBellRing from "./assets/icon-bell-ring.svg";
import iconInbox from "./assets/icon-inbox.svg";
import iconInfo from "./assets/icon-info.svg";
import type { AgentChatItemNotice } from "./agentChatItemNotice";
import type { CopyText } from "./chatCodeBlock";
import { markdownBlocks } from "./chatMessageRow";
import { foldedRow } from "./chatSummaryRow";
import { element, glyph, withMessageLang } from "./dom";
import { currentLanguage, t } from "./i18n";
import { labelSenderName, remoteSenderName } from "./messageSender";

type ChildResults = Extract<AgentChatItemNotice, { kind: "child_results" }>;
type RemoteMessage = Extract<AgentChatItemNotice, { kind: "remote_message" }>;
type Sentence = Extract<AgentChatItemNotice, { kind: "account_move" | "provider_move" | "other" }>;

/** The message a notice is, as the computer sent it. */
interface Told {
  readonly markdown: string;
  /** The computer cut it, as it cuts a long message. */
  readonly truncated: boolean;
}

/**
 * The row for `notice`, the message `told` is. `opened` holds the keys of the
 * rows the person opened, so one stays open when the log draws it again;
 * `key` names this one; `messageIcon` is a remote message's icon.
 */
export function noticeRow(
  notice: AgentChatItemNotice,
  told: Told,
  copyText: CopyText,
  opened: Set<string>,
  key: string,
  messageIcon = iconInbox,
): HTMLElement {
  const row = element("div", "chat__notice");
  row.dataset.notice = notice.kind;
  if (notice.kind === "remote_message") drawRemoteMessage(row, notice, told, copyText, opened, key, messageIcon);
  else if (notice.kind === "child_results") row.append(childResults(notice, told, copyText, opened, key));
  else row.append(sentence(notice, told, copyText, opened, key));
  return row;
}

/** How much of a queued input the computer sends: `PREVIEW_CHARS` in its
 * store. One that long was cut there. */
const QUEUED_PREVIEW_CHARS = 512;
export const queuedPreviewTruncated = (preview: string) => [...preview].length >= QUEUED_PREVIEW_CHARS;

/**
 * The row for a notice that waits for the running turn to end (#2340): the
 * same quiet row, with the desktop's bell for a message no agent has read
 * yet. It is not the person's own message, so nothing in it edits it.
 */
export function queuedNoticeRow(
  notice: AgentChatItemNotice,
  preview: string,
  copyText: CopyText,
  opened: Set<string>,
  key: string,
): HTMLElement {
  const told: Told = { markdown: preview, truncated: queuedPreviewTruncated(preview) };
  const row = noticeRow(notice, told, copyText, opened, key, iconBell);
  row.dataset.queuedNotice = notice.kind;
  return row;
}

/** A remote message's row in `row`, drawn again once its first line is cut,
 * which is known only once the row is laid out, and again whenever its width
 * changes. */
function drawRemoteMessage(
  row: HTMLElement,
  notice: RemoteMessage,
  told: Told,
  copyText: CopyText,
  opened: Set<string>,
  key: string,
  icon: string,
): void {
  let cut = false;
  const drawn = () => remoteMessage(notice, told, cut, copyText, opened, key, icon);
  let message = drawn();
  row.append(message);
  // In its place: a line under it, such as what it waits for, stays.
  const draw = () => {
    const next = drawn();
    message.replaceWith(next);
    message = next;
  };
  if (typeof ResizeObserver === "undefined") return;
  new ResizeObserver(() => {
    const line = row.querySelector<HTMLElement>(".chat__notice-quote");
    // Opened, the line gives way to the whole message and measures nothing.
    if (!line || line.clientHeight === 0) return;
    const now = line.scrollHeight > line.clientHeight + 1;
    if (now === cut) return;
    cut = now;
    draw();
  }).observe(row);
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

/** A move names its destination provider, never an account. An unknown
 * notice keeps the computer's own sentence. */
function noticeSentence(notice: Sentence): string {
  if (notice.kind === "other") return notice.summary;
  const limit = stoppedAtLimit(notice.stoppedBy);
  if (notice.kind === "provider_move") {
    return t(limit ? "agentChat.notice.providerMove.limit" : "agentChat.notice.providerMove.other", {
      provider: PROVIDERS[notice.provider].label,
    });
  }
  return t(limit ? "agentChat.notice.accountMove.limit" : "agentChat.notice.accountMove.other");
}

function sentence(
  notice: Sentence,
  told: Told,
  copyText: CopyText,
  opened: Set<string>,
  key: string,
): HTMLElement {
  return foldedRow(
    {
      icon: glyph(notice.kind === "other" ? iconInfo : iconArrowLeftRight, 14, "chat__summary-icon"),
      parts: [element("span", "chat__summary-part", noticeSentence(notice))],
      body: opensOnto(told.markdown, told.truncated, copyText),
    },
    opened,
    key,
  );
}

/** Who a remote message is from, as the app names it (a relayed sender is a
 * claim, quoted), and the first line of what was written. It opens onto the
 * whole message when that line is `cut` or there is more after it. */
function remoteMessage(
  notice: RemoteMessage,
  told: Told,
  cut: boolean,
  copyText: CopyText,
  opened: Set<string>,
  key: string,
  icon: string,
): HTMLElement {
  const { remote, label } = notice.sender;
  const from = remote ? remoteSenderName(remote) : labelSenderName(label);
  const { title, text } = framedMessagePreview(told.markdown);
  return foldedRow(
    {
      icon: glyph(icon, 14, "chat__summary-icon"),
      parts: [element("span", "chat__summary-part", t("agentChat.notice.remoteMessage", { sender: from }))],
      under: title ? withMessageLang(element("span", "chat__notice-quote", title), title) : undefined,
      body: cut || text ? opensOnto(remoteQuote(told.markdown)?.text ?? "", told.truncated, copyText) : [],
    },
    opened,
    key,
  );
}

/**
 * Dure's inbox wake in a terminal agent's chat (#2009), as the desktop draws
 * it (`ChatInboxWake`): one quiet line, never the person's bubble. A wake for
 * one message says who sent it and its title, and opens onto the message; a
 * digest says how many messages it stands for, and opens onto each with its
 * sender and title. With nothing to name, it says only that a message
 * arrived. The prompt's own words are for the agent and never show.
 */

import { remoteAgentName } from "@/lib/interactions/framedMessage";
import {
  type InboxMessageShown,
  type InboxSender,
  type InboxWakeMessageFacts,
  showInboxWake,
} from "@/lib/interactions/inboxWakeMessages";
import iconInbox from "./assets/icon-inbox.svg";
import type { CopyText } from "./chatCodeBlock";
import { markdownBlocks } from "./chatMessageRow";
import { foldedRow } from "./chatSummaryRow";
import type { InboxMessage, InboxWake } from "./conversationEntryWire";
import { element, glyph, withMessageLang } from "./dom";
import { t } from "./i18n";

/**
 * The row for `wake`. `opened` holds the keys of the rows the person opened,
 * so one stays open when the log draws it again; `key` names this one, and
 * a digest's message rows are named under it.
 */
export function inboxWakeRow(wake: InboxWake, copyText: CopyText, opened: Set<string>, key: string): HTMLElement {
  const told = wake.told ?? [];
  const names = new Map(told.flatMap(({ agent_id, agent_name }) => (agent_id && agent_name ? [[agent_id, agent_name]] : [])));
  const cut = new Set(told.filter((message) => message.truncated).map((message) => message.interaction_id));
  const { count, messages } = showInboxWake(wake.messages, told.map(facts), (agentId) => names.get(agentId));
  const icon = glyph(iconInbox, 14, "chat__summary-icon");
  const opensOnto = (message: InboxMessageShown) => body(message, cut.has(message.key), copyText);
  const [first] = messages;
  if (!first) return foldedRow({ icon, parts: called(count), body: [] }, opened, key);
  if (count === 1) {
    return foldedRow(
      { icon, parts: [part(t("chat.inbox.label")), ...messageParts(first)], body: opensOnto(first) },
      opened,
      key,
    );
  }
  const list = element("div", "chat__inbox-list");
  list.append(
    ...messages.map((message) =>
      foldedRow({ parts: messageParts(message), body: opensOnto(message) }, opened, `${key}:${message.key}`),
    ),
  );
  const unnamed = count - messages.length;
  if (unnamed > 0) {
    list.append(
      element("p", "chat__inbox-more", t(unnamed === 1 ? "chat.inbox.more.one" : "chat.inbox.more.other", { n: unnamed })),
    );
  }
  return foldedRow({ icon, parts: called(count), body: [list] }, opened, key);
}

/** The computer's message in the terms the shared presentation reads. */
function facts(message: InboxMessage): InboxWakeMessageFacts {
  const { remote } = message;
  return {
    interactionId: message.interaction_id,
    ...(message.agent_id === undefined ? {} : { agentId: message.agent_id }),
    ...(message.label === undefined ? {} : { label: message.label }),
    ...(remote
      ? {
          remote: {
            profileId: remote.profile_id,
            agentId: remote.agent_id,
            ...(remote.name === undefined ? {} : { name: remote.name }),
          },
        }
      : {}),
    ...(message.framed ? { framed: true as const } : {}),
    title: message.title,
    text: message.text,
  };
}

/** What a wake is called without its messages: a message, or how many. */
function called(count: number): HTMLElement[] {
  return count === 1
    ? [part(t("chat.inbox.message"))]
    : [part(t("chat.inbox.label")), part(t("chat.inbox.messages", { n: count }))];
}

function part(text: string): HTMLElement {
  return element("span", "chat__summary-part", text);
}

/** Who sent a message, then its title. */
function messageParts(message: InboxMessageShown): HTMLElement[] {
  const title = message.title || t("chat.inbox.message");
  const parts = [withMessageLang(part(title), title)];
  return message.sender ? [part(t("chat.inbox.from", { sender: senderName(message.sender) })), ...parts] : parts;
}

/** The sender in the phone's words, as its notices name one (`chatNoticeRow.ts`). */
function senderName(sender: InboxSender): string {
  switch (sender.kind) {
    case "remote":
      return t("agentChat.notice.remoteSender", {
        agent: remoteAgentName(sender.remote),
        backend: sender.remote.profileId,
      });
    case "agent":
      return sender.name;
    case "label":
      return t("agentChat.notice.labelSender", { label: sender.label });
    case "unnamed_agent":
      return t("chat.inbox.unnamedAgent");
  }
}

/** What a message's row opens onto: its text below the title, and the cut
 * mark when the computer cut it. */
function body({ text }: InboxMessageShown, cut: boolean, copyText: CopyText): HTMLElement[] {
  const blocks = text.trim() === "" ? [] : markdownBlocks(text, copyText);
  if (cut) blocks.push(element("p", "chat__truncated", t("chat.inbox.truncated")));
  return blocks;
}

/**
 * Where an agent's provider compacted its conversation, as both chats draw it
 * (a chat-owned agent's and a terminal agent's) and as the desktop chat does:
 * one quiet line saying so, whether the person ran `/compact`, and when. It
 * opens onto the summary, below the command when that told it more than its
 * name; with neither, it is just the line.
 */

import { momentLabelIn } from "@/lib/ui/clockMoment";
import { commandWithInstructions } from "../../cli/lib/contracts/conversation-summary.mjs";
import iconChevronRight from "./assets/icon-chevron-right.svg";
import iconFoldVertical from "./assets/icon-fold-vertical.svg";
import type { CopyText } from "./chatCodeBlock";
import type { ConversationSummary } from "./conversationEntryWire";
import { markdownBlocks } from "./chatMessageRow";
import { element, glyph, withMessageLang } from "./dom";
import { currentLanguage, t } from "./i18n";

/**
 * A compaction as a chat receives it: a chat-owned agent's
 * `conversation_summary` item, or a terminal agent's entry `summary`. `text`
 * is the summary as Markdown, absent when the provider kept it to itself.
 */
export interface ChatSummary extends Readonly<ConversationSummary> {
  readonly command?: string | null;
}

/**
 * The row for `summary`. `opened` holds the keys of the rows the person
 * opened, so one stays open when the log draws it again, as older rows come
 * in; `key` names this one.
 */
export function summaryRow(summary: ChatSummary, copyText: CopyText, opened: Set<string>, key: string): HTMLElement {
  const parts: HTMLElement[] = [
    element("span", "chat__summary-part", t(summary.automatic ? "chat.summary.automatic" : "chat.summary.label")),
  ];
  if (summary.command) parts.push(element("span", "chat__summary-part", t("chat.summary.typed")));
  if (summary.at_ms) {
    const time = element("time", "chat__summary-part", momentLabelIn(currentLanguage(), summary.at_ms, Date.now()));
    time.dateTime = new Date(summary.at_ms).toISOString();
    parts.push(time);
  }
  const body: HTMLElement[] = [];
  const text = summary.text ?? "";
  const told = commandWithInstructions(summary.command ?? undefined);
  if (text.trim() !== "" || told) {
    if (told) body.push(withMessageLang(element("p", "chat__summary-command", told), told));
    body.push(...markdownBlocks(text, copyText));
    if (summary.truncated) body.push(element("p", "chat__truncated", t("chat.summary.truncated")));
  }
  return foldedRow({ icon: glyph(iconFoldVertical, 14, "chat__summary-icon"), parts, body }, opened, key);
}

/** A quiet row in a chat's log, as a compaction and Dure's notices draw:
 * an icon, then its parts, `under` them a line more, and what it opens
 * onto; with nothing to open onto, it is just the line. A row inside
 * another's opened text, such as one message of an inbox digest, has no
 * icon of its own. */
export interface FoldedRow {
  readonly icon?: HTMLElement;
  readonly parts: readonly HTMLElement[];
  readonly under?: HTMLElement;
  readonly body: readonly HTMLElement[];
}

/**
 * `row` drawn: its parts wrap whole, under the first line's words rather than
 * the icon, each wrapping in itself only when a line can't hold it; a
 * separator stays at the end of its line, the chevron with the last part.
 * `opened` and `key` as for `summaryRow`.
 */
export function foldedRow(row: FoldedRow, opened: Set<string>, key: string): HTMLElement {
  const { icon, parts, under, body } = row;
  const words = element("span", "chat__summary-words");
  parts.forEach((part, index) => {
    if (index > 0) words.append(" ");
    words.append(part);
    if (index < parts.length - 1) {
      const separator = element("span", undefined, "·");
      separator.setAttribute("aria-hidden", "true");
      part.append(" ", separator);
    }
  });
  if (under) words.append(under);
  const lineClass = icon ? "chat__summary-line" : "chat__summary-line chat__summary-line--bare";
  const line = (tag: "p" | "summary", className: string) => {
    const node = element(tag, className);
    if (icon) node.append(icon);
    node.append(words);
    return node;
  };
  if (body.length === 0) return line("p", `chat__summary ${lineClass}`);
  parts[parts.length - 1]?.append(" ", glyph(iconChevronRight, 12, "chat__summary-chevron"));
  const text = element("div", "chat__summary-text");
  text.append(...body);
  const details = element("details", "chat__summary");
  details.append(line("summary", lineClass), text);
  details.open = opened.has(key);
  details.addEventListener("toggle", () => {
    if (details.open) opened.add(key);
    else opened.delete(key);
  });
  return details;
}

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
import { markdownBlocks } from "./chatMessageRow";
import { element, glyph, withMessageLang } from "./dom";
import { currentLanguage, t } from "./i18n";

/**
 * A compaction as a chat receives it: a chat-owned agent's
 * `conversation_summary` item, or a terminal agent's entry `summary`. `text`
 * is the summary as Markdown, absent when the provider kept it to itself.
 */
export interface ChatSummary {
  readonly text?: string;
  readonly truncated?: boolean;
  readonly automatic?: boolean;
  readonly command?: string | null;
  readonly at_ms?: number | null;
}

/**
 * The row for `summary`. `opened` holds the keys of the rows the person
 * opened, so one stays open when the log draws it again, as older rows come
 * in; `key` names this one.
 */
export function summaryRow(summary: ChatSummary, copyText: CopyText, opened: Set<string>, key: string): HTMLElement {
  // Its parts wrap whole, under the first line's words rather than the icon;
  // a separator stays at the end of its line, the chevron with the last part.
  const parts: HTMLElement[] = [
    element("span", "chat__summary-part", t(summary.automatic ? "chat.summary.automatic" : "chat.summary.label")),
  ];
  if (summary.command) parts.push(element("span", "chat__summary-part", t("chat.summary.typed")));
  if (summary.at_ms) {
    const time = element("time", "chat__summary-part", momentLabelIn(currentLanguage(), summary.at_ms, Date.now()));
    time.dateTime = new Date(summary.at_ms).toISOString();
    parts.push(time);
  }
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
  const line = (tag: "p" | "summary", className: string) => {
    const node = element(tag, className);
    node.append(glyph(iconFoldVertical, 14, "chat__summary-icon"), words);
    return node;
  };
  const text = summary.text ?? "";
  const told = commandWithInstructions(summary.command ?? undefined);
  if (text.trim() === "" && !told) return line("p", "chat__summary chat__summary-line");
  parts[parts.length - 1]?.append(" ", glyph(iconChevronRight, 12, "chat__summary-chevron"));
  const body = element("div", "chat__summary-text");
  if (told) body.append(withMessageLang(element("p", "chat__summary-command", told), told));
  body.append(...markdownBlocks(text, copyText));
  if (summary.truncated) body.append(element("p", "chat__truncated", t("chat.summary.truncated")));
  const row = element("details", "chat__summary");
  row.append(line("summary", "chat__summary-line"), body);
  row.open = opened.has(key);
  row.addEventListener("toggle", () => {
    if (row.open) opened.add(key);
    else opened.delete(key);
  });
  return row;
}

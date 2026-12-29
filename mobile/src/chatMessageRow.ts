import "./chatView.css";
import { isShownImageFile } from "@/lib/agents/attachmentPrompt";
import { type ContentBlock, type ContentInline, parseMessageContent } from "@/lib/team/messageContent";
import type { ChatFile, ChatRow, SentPrompt } from "./chat";
import { codeBlock, type CopyText } from "./chatCodeBlock";
import { pictureStrip } from "./composerPictures";
import { element, withMessageLang } from "./dom";
import { fileChip } from "./fileChip";
import { messageLang, t } from "./i18n";
import { openExternal } from "./openExternal";

/** A link in a message: a button that hands its address to the system
 * browser, never an anchor the app's own view could follow. If the browser
 * can't take it, the line after it says why, until the next tap. */
function link(words: readonly Node[], url: string): HTMLElement {
  const button = element("button", "chat__link");
  button.type = "button";
  button.append(...words);
  let failed: HTMLElement | undefined;
  button.addEventListener("click", async () => {
    failed?.remove();
    failed = undefined;
    const failure = await openExternal(url);
    if (!failure) return;
    failed = element("span", "chat__link-failed", t("링크를 열지 못했습니다: {message}", { message: failure }));
    failed.setAttribute("role", "status");
    button.after(failed);
  });
  return button;
}

const HEADINGS = ["h1", "h2", "h3", "h4", "h5", "h6"] as const;

function inlines(nodes: readonly ContentInline[]): Node[] {
  return nodes.map((node): Node => {
    switch (node.type) {
      case "text":
        return document.createTextNode(node.text);
      case "break":
        return element("br");
      case "code":
        return element("code", "chat__inline-code", node.text);
      case "mention":
        return document.createTextNode(`@${node.handle}`);
      case "link":
        // The phone opens the web; any other address is its words, as in
        // the desktop's Chat.
        return /^https?:\/\//i.test(node.href)
          ? link(inlines(node.children), node.href)
          : withInlines(element("span"), node.children);
      case "file_link": {
        // The phone opens no file on its author's computer: the link is the
        // text it was written as, as the desktop shows one it can't open.
        const written = element("span");
        written.append("[", ...inlines(node.children), `](${node.file})`);
        return written;
      }
      case "strong":
        return withInlines(element("strong"), node.children);
      case "emphasis":
        return withInlines(element("em"), node.children);
      case "strike":
        return withInlines(element("del"), node.children);
      default:
        // Every node has its case: one added later fails the type check here.
        return node satisfies never;
    }
  });
}

function withInlines<T extends HTMLElement>(node: T, children: readonly ContentInline[]): T {
  node.append(...inlines(children));
  return node;
}

/** A table cell: its words in a box as wide as they are, up to about 40
 * characters, so a table that scrolls keeps its columns' natural widths. */
function cell(tag: "th" | "td", children: readonly ContentInline[], align: string | null): HTMLElement {
  const node = element(tag);
  if (align) node.style.textAlign = align;
  node.append(withInlines(element("span", "chat__cell"), children));
  return node;
}

function block(item: ContentBlock, copyText: CopyText): HTMLElement {
  switch (item.type) {
    case "paragraph":
      return withInlines(element("p", "chat__p"), item.children);
    case "heading":
      return withInlines(element(HEADINGS[Math.min(Math.max(item.level, 1), 6) - 1], "chat__heading"), item.children);
    case "code_block":
      return codeBlock(item.text, copyText);
    case "quote": {
      const quote = element("blockquote", "chat__quote");
      quote.append(...item.children.map((child) => block(child, copyText)));
      return quote;
    }
    case "list": {
      const list = element(item.ordered ? "ol" : "ul", "chat__list-block");
      if (item.start !== undefined) list.setAttribute("start", String(item.start));
      for (const entry of item.items) {
        const li = element("li");
        if (Array.isArray(entry)) withInlines(li, entry);
        else li.append(...entry.blocks.map((child) => block(child, copyText)));
        list.append(li);
      }
      return list;
    }
    case "table": {
      // It scrolls sideways inside the message rather than widen it.
      const scroller = element("div", "chat__table");
      const table = element("table");
      const head = element("thead");
      const titles = element("tr");
      titles.append(...item.head.map((words, column) => cell("th", words, item.align[column])));
      head.append(titles);
      table.append(head);
      if (item.rows.length > 0) {
        const body = element("tbody");
        for (const row of item.rows) {
          const line = element("tr");
          line.append(...row.map((words, column) => cell("td", words, item.align[column])));
          body.append(line);
        }
        table.append(body);
      }
      scroller.append(table);
      return scroller;
    }
    case "rule":
      return element("hr", "chat__rule");
  }
}

/**
 * `text` read as Markdown by the one message parser (`messageContent.ts`), as
 * an agent's answer is: never HTML, links only to the web and opened outside
 * the app. Its words carry their own language where the phone's would wrap
 * them wrong (`messageLang`), and each code block copies through `copyText`.
 */
export function markdownBlocks(text: string, copyText: CopyText): HTMLElement[] {
  const lang = messageLang(text);
  return parseMessageContent(text).map((item) => {
    const node = block(item, copyText);
    if (lang && item.type !== "code_block") node.lang = lang;
    return node;
  });
}

/**
 * One message as a bubble. The chat of a chat-owned agent draws the same rows.
 * The agent's answer is read as markdown, and each of its code blocks copies
 * through `copyText`; the person's own words are drawn as written. `images`
 * (`chatImagesView`) and `files` sit above the person's words; a message of
 * only images shows them without the bubble's fill. An agent's sit under its
 * words, which say what they are, and above its `question`, whose choices come
 * next.
 */
export function messageRow(
  role: "user" | "agent",
  text: string,
  truncated: boolean,
  copyText: CopyText,
  images?: HTMLElement,
  files: readonly AttachedFile[] = [],
  replyTo?: ChatRow["replyTo"] | HTMLElement,
  question = "",
): HTMLElement {
  const row = element("div", `chat__row chat__row--${role}`);
  const bubble = element("div", "chat__bubble");
  // The words carry their own language where the phone's would wrap them
  // wrong (`messageLang`); the bubble's pictures, code and notes keep the
  // phone's.
  const attached = [...(images ? [images] : []), ...(files.length > 0 ? [attachedFiles(files)] : [])];
  const quote =
    replyTo instanceof HTMLElement
      ? replyTo
      : replyTo
        ? (() => {
            const words = replyTo.words ?? t("chat.quoteEarlier");
            return withMessageLang(element("blockquote", "chat__quote", words), words);
          })()
        : undefined;
  if (role === "agent")
    bubble.append(...(quote ? [quote] : []), ...markdownBlocks(text, copyText), ...attached, ...markdownBlocks(question, copyText));
  else {
    if (quote) bubble.append(quote);
    bubble.append(...attached);
    if (text.trim() !== "") bubble.append(withMessageLang(element("p", "chat__p", text), text));
    else if (images && !quote) bubble.classList.add("chat__bubble--pictures");
  }
  if (truncated) bubble.append(element("p", "chat__truncated", t("chat.truncated")));
  row.append(bubble);
  return row;
}

/** Work and Chat put the same button and its answer at the end of a line. */
export function sendAgainControl() {
  const button = element("button", "chat__meta-action talk__again", t("team.notDelivered.sendAgain"));
  button.type = "button";
  const note = element("span", "talk__again-note");
  note.setAttribute("role", "status");
  return { button, note };
}

export function withSendAgain(line: HTMLElement, { button, note }: ReturnType<typeof sendAgainControl>): HTMLElement {
  const missed = element("span", "talk__missed");
  missed.append(line, button, note);
  return missed;
}

/** A line under a message: when it was said, or what became of it. */
export function withMeta(row: HTMLElement, ...meta: (Node | string)[]): HTMLElement {
  const line = element("div", "chat__meta");
  line.append(...meta);
  row.append(line);
  return row;
}

/**
 * A person's message nothing is working on yet, in the queued look: an
 * outline with no fill, and a line under it saying what it waits for.
 */
export function queuedLook(row: HTMLElement, ...meta: (Node | string)[]): HTMLElement {
  row.classList.add("chat__row--queued");
  return withMeta(row, ...meta);
}

/** A prompt the computer wrote, until a transcript read shows it. */
export function sentRow(prompt: SentPrompt, copy: CopyText, compacting?: string): HTMLElement {
  const row = messageRow("user", prompt.text, false, copy, pictureStrip(prompt.pictures));
  row.classList.add("chat__row--sent");
  return withMeta(row, prompt.whileWorking ? compacting ?? t("chat.sentWhileWorking") : t("chat.sent"));
}

/** A file a message's bubble names, by its own name and what the screen calls
 * it, or its chip as drawn (`talkFiles.ts`). */
type AttachedFile = Pick<ChatFile, "name" | "label"> | HTMLElement;

/** A message's files under its pictures, each by its label as a quiet chip
 * marked image or file as the computer's are (`isShownImageFile`). */
function attachedFiles(files: readonly AttachedFile[]): HTMLElement {
  const list = element("ul", "chat__files");
  for (const file of files) {
    if (file instanceof HTMLElement) list.appendChild(element("li", "chat__file-item")).append(file);
    else list.append(fileChip("li", file.label, isShownImageFile(file.name)));
  }
  return list;
}

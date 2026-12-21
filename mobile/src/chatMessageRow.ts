import "./chatView.css";
import { isShownImageFile } from "@/lib/agents/chat/imagePresentation";
import type { ChatFile } from "./chat";
import { codeBlock, type CopyText } from "./chatCodeBlock";
import { type ChatBlock, type ChatInline, chatBlocks } from "./chatMarkdown";
import { element } from "./dom";
import { fileChip } from "./fileChip";
import { messageLang, t } from "./i18n";
import { openExternal } from "./openExternal";

/** A link in a message: a button that hands its address to the system
 * browser, never an anchor the app's own view could follow. If the browser
 * can't take it, the line after it says why, until the next tap. */
function link(text: string, url: string): HTMLElement {
  const button = element("button", "chat__link", text);
  button.type = "button";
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

function inline(spans: readonly ChatInline[]): Node[] {
  return spans.map((span) => {
    if (span.kind === "code") return element("code", "chat__inline-code", span.text);
    if (span.kind === "strong") return element("strong", undefined, span.text);
    if (span.kind === "em") return element("em", undefined, span.text);
    if (span.kind === "link") return link(span.text, span.url);
    return document.createTextNode(span.text);
  });
}

function block(item: ChatBlock, copyText: CopyText): HTMLElement {
  switch (item.kind) {
    case "paragraph": {
      const paragraph = element("p", "chat__p");
      paragraph.append(...inline(item.inline));
      return paragraph;
    }
    case "code":
      return codeBlock(item.text, copyText);
    case "list": {
      const list = element(item.ordered ? "ol" : "ul", "chat__list-block");
      if (item.ordered && item.start !== 1) list.setAttribute("start", String(item.start));
      for (const entry of item.items) {
        const li = element("li");
        li.append(...inline(entry));
        list.append(li);
      }
      return list;
    }
  }
}

/**
 * `text` read as Markdown, as an agent's answer is: its words carry their own
 * language where the phone's would wrap them wrong (`messageLang`), and each
 * code block copies through `copyText`.
 */
export function markdownBlocks(text: string, copyText: CopyText): HTMLElement[] {
  const lang = messageLang(text);
  return chatBlocks(text).map((item) => {
    const node = block(item, copyText);
    if (lang && item.kind !== "code") node.lang = lang;
    return node;
  });
}

/**
 * One message as a bubble. The chat of a chat-owned agent draws the same rows.
 * The agent's answer is read as markdown, and each of its code blocks copies
 * through `copyText`; the person's own words are drawn as written. `images`
 * (`chatImagesView`) and `files` sit above the person's words; a message of
 * only images shows them without the bubble's fill. An agent's sit under its
 * words, which say what they are.
 */
export function messageRow(
  role: "user" | "agent",
  text: string,
  truncated: boolean,
  copyText: CopyText,
  images?: HTMLElement,
  files: readonly AttachedFile[] = [],
): HTMLElement {
  const row = element("div", `chat__row chat__row--${role}`);
  const bubble = element("div", "chat__bubble");
  // The words carry their own language where the phone's would wrap them
  // wrong (`messageLang`); the bubble's pictures, code and notes keep the
  // phone's.
  const lang = messageLang(text);
  const words = (node: HTMLElement) => {
    if (lang) node.lang = lang;
    return node;
  };
  const attached = [...(images ? [images] : []), ...(files.length > 0 ? [attachedFiles(files)] : [])];
  if (role === "agent") bubble.append(...markdownBlocks(text, copyText), ...attached);
  else {
    bubble.append(...attached);
    if (text.trim() !== "") bubble.append(words(element("p", "chat__p", text)));
    else if (images) bubble.classList.add("chat__bubble--pictures");
  }
  if (truncated) bubble.append(element("p", "chat__truncated", t("chat.truncated")));
  row.append(bubble);
  return row;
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

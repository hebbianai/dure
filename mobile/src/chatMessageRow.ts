import "./chatView.css";
import { isShownImageFile } from "@/lib/agents/chat/imagePresentation";
import iconFile from "./assets/icon-file.svg";
import iconImage from "./assets/icon-image.svg";
import { codeBlock, type CopyText } from "./chatCodeBlock";
import { type ChatBlock, type ChatInline, chatBlocks } from "./chatMarkdown";
import { element, glyph } from "./dom";
import { messageLang, t } from "./i18n";

function inline(spans: readonly ChatInline[]): Node[] {
  return spans.map((span) => {
    if (span.kind === "code") return element("code", "chat__inline-code", span.text);
    if (span.kind === "strong") return element("strong", undefined, span.text);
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
 * (`chatImagesView`) sit above the person's words; a message of only images
 * shows them without the bubble's fill.
 */
export function messageRow(
  role: "user" | "agent",
  text: string,
  truncated: boolean,
  copyText: CopyText,
  images?: HTMLElement,
  files: readonly string[] = [],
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
  if (images) bubble.append(images);
  if (files.length > 0) bubble.append(attachedFiles(files));
  if (role === "agent") bubble.append(...markdownBlocks(text, copyText));
  else if (text.trim() !== "") bubble.append(words(element("p", "chat__p", text)));
  else if (images) bubble.classList.add("chat__bubble--pictures");
  if (truncated) bubble.append(element("p", "chat__truncated", t("chat.truncated")));
  row.append(bubble);
  return row;
}

/** A picture whose name the person never chose: what a paste is called. */
const PASTED_PICTURE = /^image\.(?:png|jpe?g|gif|webp)$/i;

/** The files a person attached, each by name under the pictures, as quiet
 * chips marked image or file as the computer's are (`isShownImageFile`). A
 * pasted picture reads as its place among the message's pictures. */
function attachedFiles(files: readonly string[]): HTMLElement {
  const list = element("ul", "chat__files");
  let pictures = 0;
  for (const name of files) {
    const picture = isShownImageFile(name);
    if (picture) pictures += 1;
    const label = picture && PASTED_PICTURE.test(name) ? t("chat.pictures.picture", { n: pictures }) : name;
    const item = element("li", "chat__file");
    item.append(glyph(picture ? iconImage : iconFile, 12), element("span", "chat__file-name", label));
    list.append(item);
  }
  return list;
}

/**
 * The images of a person's message in Chat (#951): one row of thumbnails in
 * their bubble that scrolls sideways when it does not fit, then one line for
 * those that cannot be shown.
 *
 * Each thumbnail holds the box the phone's layout gives it
 * (`THUMBNAIL_LAYOUT.phone`) from before its bytes arrive, so the
 * conversation does not move when they do. It reads
 * them when it comes into view (`ImageReads`) and opens the viewer when
 * tapped. One that cannot be shown gives its place up to its message's one
 * line, never a broken picture.
 */

import "./chatImagesView.css";

import { THUMBNAIL_LAYOUT, thumbnailBox } from "@/lib/agents/chat/imagePresentation";
import type { ImageRead, ImageReads } from "./chatImages";
import { element } from "./dom";
import { t } from "./i18n";
import { type ImageViewer, openImageViewer } from "./imageViewer";
import type { ConversationImage } from "./ipc";

export interface ChatImages {
  /**
   * Forget the thumbnails of the last paint, which the chat is replacing:
   * the ones still waiting to come into view are not read.
   */
  repaint(): void;
  /** The images of one message of the conversation `conversationId`. */
  render(conversationId: string | undefined, images: readonly ConversationImage[]): HTMLElement;
  /** Stop reading, and close the viewer this chat opened. */
  dispose(): void;
}

const rem = (pixels: number) => `${pixels / 16}rem`;

function imageLabel(image: ConversationImage): string {
  return image.paste_id === undefined
    ? t("chat.image.label")
    : t("chat.image.pasted", { number: image.paste_id });
}

function sizeBox(thumb: HTMLElement, count: number, size?: { width: number; height: number }) {
  const box = thumbnailBox(THUMBNAIL_LAYOUT.phone, count, size);
  thumb.style.width = rem(box.width);
  thumb.style.height = rem(box.height);
}

/** How much before it comes into view a thumbnail asks for its bytes. */
const READ_AHEAD = "200px 0px";

export function createChatImages(reads: ImageReads): ChatImages {
  let viewer: ImageViewer | undefined;
  const waiting = new Map<Element, () => void>();
  const observer =
    typeof IntersectionObserver === "undefined"
      ? undefined
      : new IntersectionObserver(
          (entries) => {
            for (const entry of entries) {
              const load = entry.isIntersecting ? waiting.get(entry.target) : undefined;
              if (!load) continue;
              waiting.delete(entry.target);
              observer?.unobserve(entry.target);
              load();
            }
          },
          { rootMargin: READ_AHEAD },
        );

  const whenSeen = (thumb: HTMLElement, load: () => void) => {
    if (!observer) return load();
    waiting.set(thumb, load);
    observer.observe(thumb);
  };

  const open = (src: string, label: string) => {
    viewer?.close();
    viewer = openImageViewer({ src, label });
  };

  function render(conversationId: string | undefined, images: readonly ConversationImage[]): HTMLElement {
    const holder = element("div", "chat__images");
    const row = element("div", "chat__images-row");
    const note = element("p", "chat__images-unavailable");
    note.hidden = true;
    holder.append(row, note);
    let missing = 0;

    const giveUp = (thumb: HTMLElement) => {
      thumb.remove();
      missing += 1;
      note.textContent =
        missing === 1 ? t("chat.image.unavailable") : t("chat.image.unavailableCount", { count: missing });
      note.hidden = false;
      row.hidden = row.childElementCount === 0;
    };

    for (const image of images) {
      const label = imageLabel(image);
      const size = image.width && image.height ? { width: image.width, height: image.height } : undefined;
      const thumb = element("button", "chat__image");
      thumb.type = "button";
      thumb.disabled = true;
      thumb.setAttribute("aria-label", t("chat.image.open", { name: label }));
      thumb.setAttribute("aria-busy", "true");
      sizeBox(thumb, images.length, size);
      row.append(thumb);

      const show = (read: ImageRead) => {
        if (read.kind === "unavailable") return giveUp(thumb);
        const picture = element("img", "chat__image-picture");
        picture.alt = label;
        picture.draggable = false;
        picture.addEventListener("error", () => giveUp(thumb), { once: true });
        picture.addEventListener(
          "load",
          () => {
            // An image whose header named no size takes its own box now.
            if (!size && picture.naturalWidth > 0 && picture.naturalHeight > 0) {
              sizeBox(thumb, images.length, { width: picture.naturalWidth, height: picture.naturalHeight });
            }
          },
          { once: true },
        );
        picture.src = read.url;
        thumb.replaceChildren(picture);
        thumb.disabled = false;
        thumb.removeAttribute("aria-busy");
        thumb.addEventListener("click", () => open(read.url, label));
      };

      if (conversationId === undefined) {
        giveUp(thumb);
        continue;
      }
      const known = reads.known(conversationId, image);
      if (known) show(known);
      else whenSeen(thumb, () => void reads.read(conversationId, image).then(show));
    }
    return holder;
  }

  return {
    repaint() {
      observer?.disconnect();
      waiting.clear();
    },
    render,
    dispose() {
      observer?.disconnect();
      waiting.clear();
      viewer?.close();
      viewer = undefined;
    },
  };
}

/**
 * The images of a person's message in Chat (#951): one row of thumbnails in
 * their bubble that scrolls sideways when it does not fit, then one line for
 * those that cannot be shown.
 *
 * Each thumbnail holds the box the phone's layout gives it
 * (`THUMBNAIL_LAYOUT.phone`) from before its bytes arrive, so the
 * conversation does not move when they do. It reads them as it nears the
 * chat's view (`ImageReads`) and opens the viewer when tapped. An image the
 * computer says it cannot show gives its place up to its message's one
 * line, never a broken picture. An ask that got no answer keeps the box and
 * asks again a few times (`IMAGE_RETRY_DELAYS_MS`), then waits for a tap.
 */

import "./chatImagesView.css";

import { THUMBNAIL_LAYOUT, thumbnailBox } from "@/lib/agents/chat/imagePresentation";
import iconRefresh from "./assets/icon-refresh-cw.svg";
import { type AskImage, createImageReads, IMAGE_RETRY_DELAYS_MS, type ImageRead } from "./chatImages";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import { type ImageViewer, openImageViewer } from "./imageViewer";
import type { ConversationImage } from "./ipc";

export interface ChatImagesOptions {
  /** How the chat asks the computer for an image; a server has none. */
  readonly ask?: AskImage;
  /** The chat's scroller, which a thumbnail nears before it is seen. */
  readonly root?: Element;
  /** How the viewer takes the platform's Back while it is open. */
  readonly holdBack?: (close: () => void) => () => void;
}

export interface ChatImages {
  /**
   * Forget the thumbnails of the last paint, which the chat is replacing:
   * the ones still waiting to come into view or to ask again are not read.
   */
  repaint(): void;
  /** The images of one message of the conversation `conversationId`. */
  render(conversationId: string | undefined, images: readonly ConversationImage[]): HTMLElement;
  /** Stop reading, drop asks not yet sent, and close the viewer this chat opened. */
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

/** How much before it comes into the chat's view a thumbnail asks for its bytes. */
const READ_AHEAD = "200px 0px";

export function createChatImages(options: ChatImagesOptions = {}): ChatImages {
  const reads = createImageReads(options.ask);
  let viewer: ImageViewer | undefined;
  /** Moves on each repaint: an answer for an older paint's thumbnail is dropped. */
  let paint = 0;
  const waiting = new Map<Element, () => void>();
  const retries = new Set<ReturnType<typeof setTimeout>>();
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
          { root: options.root ?? null, rootMargin: READ_AHEAD },
        );

  const whenSeen = (thumb: HTMLElement, load: () => void) => {
    if (!observer) return load();
    waiting.set(thumb, load);
    observer.observe(thumb);
  };

  const later = (delay: number, run: () => void) => {
    const timer = setTimeout(() => {
      retries.delete(timer);
      run();
    }, delay);
    retries.add(timer);
  };

  const forgetPaint = () => {
    paint += 1;
    observer?.disconnect();
    waiting.clear();
    for (const timer of retries) clearTimeout(timer);
    retries.clear();
  };

  const open = (src: string, label: string) => {
    viewer?.close();
    viewer = openImageViewer({ src, label, holdBack: options.holdBack });
  };

  function render(conversationId: string | undefined, images: readonly ConversationImage[]): HTMLElement {
    const holder = element("div", "chat__images");
    const row = element("div", "chat__images-row");
    const note = element("p", "chat__images-unavailable");
    note.hidden = true;
    holder.append(row, note);
    const painted = paint;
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
      sizeBox(thumb, images.length, size);
      row.append(thumb);
      if (conversationId === undefined) {
        giveUp(thumb);
        continue;
      }
      const conversation = conversationId;

      // What a tap does now: open the picture, ask again, or nothing yet.
      let onTap: (() => void) | undefined;
      thumb.addEventListener("click", () => onTap?.());

      const waitFor = () => {
        onTap = undefined;
        thumb.replaceChildren();
        thumb.className = "chat__image";
        thumb.setAttribute("aria-label", t("chat.image.open", { name: label }));
        thumb.setAttribute("aria-busy", "true");
      };
      const show = (url: string) => {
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
        picture.src = url;
        thumb.replaceChildren(picture);
        thumb.removeAttribute("aria-busy");
        onTap = () => open(url, label);
      };
      const offerRetry = () => {
        thumb.replaceChildren(glyph(iconRefresh, 20));
        thumb.className = "chat__image chat__image--retry";
        thumb.removeAttribute("aria-busy");
        thumb.setAttribute("aria-label", t("chat.image.retry", { name: label }));
        onTap = () => ask(0);
      };
      const settle = (read: ImageRead, attempt: number) => {
        if (read.kind === "image") return show(read.url);
        if (read.kind === "unavailable") return giveUp(thumb);
        const delay = IMAGE_RETRY_DELAYS_MS[attempt];
        if (delay === undefined) return offerRetry();
        later(delay, () => ask(attempt + 1));
      };
      const ask = (attempt: number) => {
        waitFor();
        void reads.read(conversation, image).then((read) => {
          if (painted === paint) settle(read, attempt);
        });
      };

      waitFor();
      const known = reads.known(conversation, image);
      if (known) settle(known, 0);
      else whenSeen(thumb, () => ask(0));
    }
    return holder;
  }

  return {
    repaint: forgetPaint,
    render,
    dispose() {
      forgetPaint();
      reads.dispose();
      viewer?.close();
      viewer = undefined;
    },
  };
}

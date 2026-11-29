/**
 * One image, as large as the screen allows, above everything (#951).
 *
 * One component, so every image the phone opens larger opens the same way.
 * It closes from its button, from Escape, or from a tap beside the picture,
 * and gives focus back to what opened it. A tap on the picture shows it at
 * its own size, to pan across by scrolling; another tap fits it again.
 *
 * It is laid on `document.body` rather than inside the screen that opened it:
 * a screen's glass and its entering motion would make a fixed layer inside
 * them move and clip with them.
 */

import "./imageViewer.css";

import iconX from "./assets/icon-x.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";

export interface ImageViewer {
  /** Take it away, if it is still open. */
  readonly close: () => void;
}

export function openImageViewer(image: { readonly src: string; readonly label: string }): ImageViewer {
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
  const overlay = element("div", "image-viewer");
  overlay.setAttribute("role", "dialog");
  overlay.setAttribute("aria-modal", "true");
  overlay.setAttribute("aria-label", image.label);

  const stage = element("div", "image-viewer__stage");
  const picture = element("img", "image-viewer__image");
  picture.src = image.src;
  picture.alt = image.label;
  picture.draggable = false;
  stage.append(picture);

  const closeButton = element("button", "image-viewer__close");
  closeButton.type = "button";
  closeButton.setAttribute("aria-label", t("chat.image.close"));
  closeButton.append(glyph(iconX, 20));
  overlay.append(stage, closeButton);

  let open = true;
  const close = () => {
    if (!open) return;
    open = false;
    document.removeEventListener("keydown", onKey, true);
    overlay.remove();
    if (opener?.isConnected) opener.focus();
  };
  const onKey = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      event.preventDefault();
      close();
    } else if (event.key === "Tab") {
      // The button is the one thing to reach; focus stays in the viewer.
      event.preventDefault();
      closeButton.focus();
    }
  };

  closeButton.addEventListener("click", close);
  stage.addEventListener("click", (event) => {
    if (event.target === picture) overlay.classList.toggle("image-viewer--actual");
    else close();
  });
  document.addEventListener("keydown", onKey, true);
  document.body.append(overlay);
  closeButton.focus();
  return { close };
}

/**
 * One image, as large as the screen allows, above everything (#951).
 *
 * One component, so every image the phone opens larger opens the same way.
 * Two fingers zoom it, one finger pans it once zoomed, and a double tap
 * (`pairTap`, the app's one rule for a double) zooms in where it lands or
 * fits it again (`imageZoom.ts`; the page itself cannot zoom). It closes
 * from its button, from a swipe down while it is fitted, from a tap beside
 * the picture, from Escape, or from the platform's Back while it holds it,
 * and gives focus back to what opened it.
 *
 * It is laid on `document.body` rather than inside the screen that opened it:
 * a screen's glass and its entering motion would make a fixed layer inside
 * them move and clip with them.
 */

import "./imageViewer.css";

import iconX from "./assets/icon-x.svg";
import { DOUBLE_TAP_MS, DOUBLE_TAP_SLOP, pairTap, type Tap } from "./doubleTap";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import {
  clampView,
  doubleTap,
  FITTED,
  type Point,
  panBy,
  pinch,
  swipeCloses,
  type ZoomBounds,
  type ZoomView,
} from "./imageZoom";

export interface ImageViewer {
  /** Take it away, if it is still open. */
  readonly close: () => void;
}

/** What the fingers on the picture are doing. */
type Gesture =
  | { readonly kind: "none" }
  | { readonly kind: "pan"; readonly last: Point }
  | { readonly kind: "swipe"; readonly from: Point; readonly at: number }
  | { readonly kind: "pinch"; readonly start: ZoomView; readonly distance: number; readonly mid: Point };

export interface ImageViewerOptions {
  readonly src: string;
  readonly label: string;
  /** Take the platform's Back while open; returns the way to give it back. */
  readonly holdBack?: (close: () => void) => () => void;
}

export function openImageViewer(image: ImageViewerOptions): ImageViewer {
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

  let view: ZoomView = FITTED;
  let swipe = 0;
  let gesture: Gesture = { kind: "none" };
  const fingers = new Map<number, Point>();
  /** The finger down now, while it may still be a tap. */
  let tap: (Tap & { readonly onPicture: boolean }) | undefined;
  /** The last tap, waiting for its pair. */
  let pending: Tap | undefined;

  /** The fitted picture's centre on screen, and the sizes the view is bounded by. */
  const frame = (): { centre: Point; bounds: ZoomBounds } => {
    const box = stage.getBoundingClientRect();
    const centre = {
      x: box.left + picture.offsetLeft + picture.offsetWidth / 2,
      y: box.top + picture.offsetTop + picture.offsetHeight / 2,
    };
    return {
      centre,
      bounds: {
        picture: { width: picture.offsetWidth, height: picture.offsetHeight },
        stage: { width: box.width, height: box.height },
        offset: { x: centre.x - (box.left + box.width / 2), y: centre.y - (box.top + box.height / 2) },
      },
    };
  };
  const local = (point: Point): Point => {
    const { centre } = frame();
    return { x: point.x - centre.x, y: point.y - centre.y };
  };
  const draw = (settling: boolean) => {
    overlay.classList.toggle("image-viewer--settling", settling);
    picture.style.transform = `translate(${view.x}px, ${view.y + swipe}px) scale(${view.scale})`;
    overlay.style.setProperty("--image-viewer-fade", String(Math.max(0.2, 1 - swipe / 400)));
  };
  const two = () => {
    const [a, b] = [...fingers.values()];
    return { distance: Math.hypot(a.x - b.x, a.y - b.y) || 1, mid: { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 } };
  };

  let open = true;
  let releaseBack: (() => void) | undefined;
  const close = () => {
    if (!open) return;
    open = false;
    releaseBack?.();
    document.removeEventListener("keydown", onKey, true);
    window.removeEventListener("resize", onResize);
    overlay.remove();
    if (opener?.isConnected) opener.focus();
  };
  // A turned phone fits the picture anew; a zoomed view stays inside it.
  const onResize = () => {
    view = clampView(view, frame().bounds);
    draw(true);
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

  // A touch's pointer events keep going to where it started (implicit
  // capture), so the stage hears every finger until it lifts.
  const onDown = (event: PointerEvent) => {
    const point = { x: event.clientX, y: event.clientY };
    fingers.set(event.pointerId, point);
    if (fingers.size === 2) {
      tap = undefined;
      const { distance, mid } = two();
      gesture = { kind: "pinch", start: view, distance, mid: local(mid) };
    } else if (fingers.size === 1) {
      tap = { ...point, at: event.timeStamp, onPicture: event.target === picture };
      gesture =
        view.scale > 1
          ? { kind: "pan", last: point }
          : { kind: "swipe", from: point, at: event.timeStamp };
    }
  };

  const onMove = (event: PointerEvent) => {
    if (!fingers.has(event.pointerId)) return;
    const point = { x: event.clientX, y: event.clientY };
    fingers.set(event.pointerId, point);
    if (tap && (Math.abs(point.x - tap.x) > DOUBLE_TAP_SLOP || Math.abs(point.y - tap.y) > DOUBLE_TAP_SLOP)) {
      tap = undefined;
    }
    const { bounds } = frame();
    if (gesture.kind === "pinch" && fingers.size === 2) {
      const { distance, mid } = two();
      view = pinch(gesture.start, distance / gesture.distance, gesture.mid, local(mid), bounds);
    } else if (gesture.kind === "pan") {
      view = panBy(view, point.x - gesture.last.x, point.y - gesture.last.y, bounds);
      gesture = { kind: "pan", last: point };
    } else if (gesture.kind === "swipe") {
      swipe = Math.max(0, point.y - gesture.from.y);
    }
    draw(false);
  };

  const onUp = (event: PointerEvent) => {
    if (!fingers.delete(event.pointerId)) return;
    const ended = gesture;
    if (ended.kind === "swipe" && swipeCloses(swipe, event.timeStamp - ended.at)) return close();
    // A tap is a finger that lifts where it landed, before it was held.
    if (tap && event.timeStamp - tap.at <= DOUBLE_TAP_MS) {
      const paired = pairTap(pending, { x: tap.x, y: tap.y, at: event.timeStamp });
      pending = paired.pending;
      if (paired.double) view = doubleTap(view, local(tap), frame().bounds);
      else if (!tap.onPicture && view.scale === 1) return close();
    }
    tap = undefined;
    swipe = 0;
    // A finger left a pinch: the other one pans on from where it is.
    const rest = [...fingers.values()][0];
    gesture = rest && view.scale > 1 ? { kind: "pan", last: rest } : { kind: "none" };
    draw(true);
  };

  stage.addEventListener("pointerdown", onDown);
  stage.addEventListener("pointermove", onMove);
  stage.addEventListener("pointerup", onUp);
  stage.addEventListener("pointercancel", onUp);
  closeButton.addEventListener("click", close);
  document.addEventListener("keydown", onKey, true);
  window.addEventListener("resize", onResize);
  document.body.append(overlay);
  releaseBack = image.holdBack?.(close);
  closeButton.focus();
  return { close };
}

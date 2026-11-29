/**
 * One image, as large as the screen allows, above everything (#951).
 *
 * One component, so every image the phone opens larger opens the same way.
 * Two fingers zoom it, one finger pans it once zoomed, and a double tap
 * zooms in where it lands or fits it again (`imageZoom.ts`; the page itself
 * cannot zoom). It closes from its button, from a swipe down while it is
 * fitted, from a tap beside the picture, or from Escape, and gives focus
 * back to what opened it.
 *
 * It is laid on `document.body` rather than inside the screen that opened it:
 * a screen's glass and its entering motion would make a fixed layer inside
 * them move and clip with them.
 */

import "./imageViewer.css";

import iconX from "./assets/icon-x.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import {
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

/** A tap moves less than this, in CSS pixels. */
const TAP_SLOP = 10;
/** Two taps this close in time are a double tap, in milliseconds. */
const DOUBLE_TAP_MS = 300;

/** What the fingers on the picture are doing. */
type Gesture =
  | { readonly kind: "none" }
  | { readonly kind: "pan"; readonly last: Point }
  | { readonly kind: "swipe"; readonly from: Point; readonly at: number }
  | { readonly kind: "pinch"; readonly start: ZoomView; readonly distance: number; readonly mid: Point };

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

  let view: ZoomView = FITTED;
  let swipe = 0;
  let gesture: Gesture = { kind: "none" };
  const fingers = new Map<number, Point>();
  let tap: { readonly at: Point; readonly time: number; readonly onPicture: boolean } | undefined;
  let lastTap: { readonly at: Point; readonly time: number } | undefined;

  /** The fitted picture's centre on screen, and the sizes the view is bounded by. */
  const frame = (): { centre: Point; bounds: ZoomBounds } => {
    const box = stage.getBoundingClientRect();
    return {
      centre: {
        x: box.left + picture.offsetLeft + picture.offsetWidth / 2,
        y: box.top + picture.offsetTop + picture.offsetHeight / 2,
      },
      bounds: {
        picture: { width: picture.offsetWidth, height: picture.offsetHeight },
        stage: { width: stage.clientWidth, height: stage.clientHeight },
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
      tap = { at: point, time: event.timeStamp, onPicture: event.target === picture };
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
    if (tap && Math.hypot(point.x - tap.at.x, point.y - tap.at.y) > TAP_SLOP) tap = undefined;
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
    if (tap && event.timeStamp - tap.time < DOUBLE_TAP_MS * 2) {
      const at = tap.at;
      if (lastTap && event.timeStamp - lastTap.time < DOUBLE_TAP_MS &&
        Math.hypot(at.x - lastTap.at.x, at.y - lastTap.at.y) < TAP_SLOP * 3) {
        lastTap = undefined;
        view = doubleTap(view, local(at), frame().bounds);
      } else if (!tap.onPicture && view.scale === 1) {
        return close();
      } else {
        lastTap = { at, time: event.timeStamp };
      }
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
  document.body.append(overlay);
  closeButton.focus();
  return { close };
}

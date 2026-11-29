/**
 * Where a picture stands while it is zoomed and panned in the image viewer
 * (#951), as arithmetic.
 *
 * The phone's page cannot zoom (`user-scalable=no`), so the viewer moves the
 * picture itself: `translate(x, y) scale(scale)` about its centre, where
 * scale 1 is the picture fitted to the screen. Points are in CSS pixels from
 * the fitted picture's centre. The view keeps the picture covering the
 * screen wherever it is larger than the screen, and at its fitted place
 * wherever it is not, so it can never be lost off an edge.
 */

export interface ZoomView {
  readonly scale: number;
  readonly x: number;
  readonly y: number;
}

export interface Point {
  readonly x: number;
  readonly y: number;
}

/**
 * The fitted picture's size and the screen's, in CSS pixels, and where the
 * fitted picture's centre sits from the screen's: unequal safe areas move it
 * off centre.
 */
export interface ZoomBounds {
  readonly picture: { readonly width: number; readonly height: number };
  readonly stage: { readonly width: number; readonly height: number };
  readonly offset: Point;
}

export const FITTED: ZoomView = { scale: 1, x: 0, y: 0 };

/** The closest the viewer zooms in, from the fitted picture. */
export const MAX_ZOOM = 5;

/** Where a double tap zooms to. */
export const DOUBLE_TAP_ZOOM = 2.5;

/** How far down a swipe of the fitted picture closes the viewer. */
export const SWIPE_CLOSE_DISTANCE = 120;

/** How fast a shorter swipe down still closes it, in pixels a millisecond,
 * once it has gone at least `SWIPE_FLICK_DISTANCE`. */
const SWIPE_CLOSE_SPEED = 0.6;
const SWIPE_FLICK_DISTANCE = 30;

const clampScale = (scale: number) => Math.min(MAX_ZOOM, Math.max(1, scale));

/** `view` moved back inside the screen: see the module comment. */
export function clampView(view: ZoomView, bounds: ZoomBounds): ZoomView {
  const scale = clampScale(view.scale);
  // Along one axis: a picture wider than the screen keeps both edges at or
  // past the screen's; a narrower one stays where it was fitted.
  const axis = (picture: number, stage: number, offset: number, value: number) => {
    const overhang = (picture * scale - stage) / 2;
    if (overhang <= 0) return 0;
    return Math.min(overhang - offset, Math.max(-overhang - offset, value)) || 0;
  };
  return {
    scale,
    x: axis(bounds.picture.width, bounds.stage.width, bounds.offset.x, view.x),
    y: axis(bounds.picture.height, bounds.stage.height, bounds.offset.y, view.y),
  };
}

/**
 * Zoom to `scale` about the screen point `at`: the part of the picture
 * under `at` stays under it.
 */
export function zoomAt(view: ZoomView, scale: number, at: Point, bounds: ZoomBounds): ZoomView {
  const next = clampScale(scale);
  const ratio = next / view.scale;
  return clampView(
    { scale: next, x: at.x - ratio * (at.x - view.x), y: at.y - ratio * (at.y - view.y) },
    bounds,
  );
}

/**
 * A pinch that started on `start`, with its fingers' midpoint at `from`, now
 * `ratio` times as far apart with their midpoint at `to`: the part of the
 * picture that was under `from` follows the fingers to `to`.
 */
export function pinch(
  start: ZoomView,
  ratio: number,
  from: Point,
  to: Point,
  bounds: ZoomBounds,
): ZoomView {
  const scale = clampScale(start.scale * ratio);
  const grown = scale / start.scale;
  return clampView(
    { scale, x: to.x - grown * (from.x - start.x), y: to.y - grown * (from.y - start.y) },
    bounds,
  );
}

/** One finger moved the zoomed picture by `dx`, `dy`. */
export function panBy(view: ZoomView, dx: number, dy: number, bounds: ZoomBounds): ZoomView {
  return clampView({ ...view, x: view.x + dx, y: view.y + dy }, bounds);
}

/** What a double tap at `at` does: zoom in there, or fit a zoomed picture again. */
export function doubleTap(view: ZoomView, at: Point, bounds: ZoomBounds): ZoomView {
  return view.scale > 1 ? FITTED : zoomAt(view, DOUBLE_TAP_ZOOM, at, bounds);
}

/** A swipe down of the fitted picture that ends here closes the viewer. */
export function swipeCloses(distance: number, milliseconds: number): boolean {
  if (distance >= SWIPE_CLOSE_DISTANCE) return true;
  return distance >= SWIPE_FLICK_DISTANCE && distance / Math.max(1, milliseconds) >= SWIPE_CLOSE_SPEED;
}

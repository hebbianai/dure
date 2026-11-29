import { describe, expect, it } from "vitest";
import {
  clampView,
  DOUBLE_TAP_ZOOM,
  doubleTap,
  FITTED,
  MAX_ZOOM,
  panBy,
  pinch,
  SWIPE_CLOSE_DISTANCE,
  swipeCloses,
  zoomAt,
} from "./imageZoom";

/** A 300 × 200 fitted picture on a 400 × 800 screen. */
const BOUNDS = { picture: { width: 300, height: 200 }, stage: { width: 400, height: 800 }, offset: { x: 0, y: 0 } };

describe("clampView", () => {
  it("keeps the fitted picture centred and no smaller than fitted", () => {
    expect(clampView({ scale: 1, x: 40, y: -30 }, BOUNDS)).toEqual(FITTED);
    expect(clampView({ scale: 0.4, x: 0, y: 0 }, BOUNDS)).toEqual(FITTED);
    expect(clampView({ scale: 9, x: 0, y: 0 }, BOUNDS).scale).toBe(MAX_ZOOM);
  });

  it("lets a zoomed picture move only as far as it overhangs the screen", () => {
    // At 2×: 600 wide overhangs the 400 screen by 100 a side; 400 tall fits in 800.
    expect(clampView({ scale: 2, x: 500, y: 300 }, BOUNDS)).toEqual({ scale: 2, x: 100, y: 0 });
    expect(clampView({ scale: 2, x: -60, y: 0 }, BOUNDS)).toEqual({ scale: 2, x: -60, y: 0 });
  });

  it("measures the overhang from where the picture was fitted, off centre under unequal safe areas", () => {
    // Fitted 30 below the screen's centre: zoomed 5x, 1000 tall over 800, its
    // top may come down 70 and its bottom up 130 before an edge shows.
    const lower = { ...BOUNDS, offset: { x: 0, y: 30 } };
    expect(clampView({ scale: 5, x: 0, y: 500 }, lower).y).toBe(70);
    expect(clampView({ scale: 5, x: 0, y: -500 }, lower).y).toBe(-130);
    // Not yet taller than the screen: it stays where it was fitted.
    expect(clampView({ scale: 2, x: 0, y: 50 }, lower).y).toBe(0);
  });
});

describe("zoomAt and pinch", () => {
  it("keeps the part of the picture under the point where it was", () => {
    // Zooming 2× about a point 50 right of centre moves the centre 50 left.
    expect(zoomAt(FITTED, 2, { x: 50, y: 0 }, BOUNDS)).toEqual({ scale: 2, x: -50, y: 0 });
  });

  it("follows the fingers: their spread scales, their midpoint carries the picture", () => {
    const spread = pinch(FITTED, 2, { x: 50, y: 0 }, { x: 50, y: 0 }, BOUNDS);
    expect(spread).toEqual({ scale: 2, x: -50, y: 0 });
    // The same pinch, its midpoint dragged 30 right.
    expect(pinch(FITTED, 2, { x: 50, y: 0 }, { x: 80, y: 0 }, BOUNDS)).toEqual({ scale: 2, x: -20, y: 0 });
    // Pinching in past fitted stops at fitted.
    expect(pinch(spread, 0.1, { x: 0, y: 0 }, { x: 0, y: 0 }, BOUNDS)).toEqual(FITTED);
  });
});

describe("panBy", () => {
  it("moves a zoomed picture within its overhang", () => {
    const zoomed = { scale: 3, x: 0, y: 0 };
    expect(panBy(zoomed, 40, 120, BOUNDS)).toEqual({ scale: 3, x: 40, y: 0 });
    expect(panBy(zoomed, 1_000, 0, BOUNDS).x).toBe(250);
  });
});

describe("doubleTap", () => {
  it("zooms in where it lands, and fits a zoomed picture again", () => {
    const zoomed = doubleTap(FITTED, { x: 0, y: 0 }, BOUNDS);
    expect(zoomed.scale).toBe(DOUBLE_TAP_ZOOM);
    expect(doubleTap(zoomed, { x: 10, y: 10 }, BOUNDS)).toEqual(FITTED);
  });
});

describe("swipeCloses", () => {
  it("closes on a long swipe down or a quick flick, never on a tap's wobble or a swipe up", () => {
    expect(swipeCloses(SWIPE_CLOSE_DISTANCE, 2_000)).toBe(true);
    expect(swipeCloses(60, 50)).toBe(true);
    expect(swipeCloses(60, 400)).toBe(false);
    expect(swipeCloses(8, 1)).toBe(false);
    expect(swipeCloses(0, 10)).toBe(false);
  });
});

/**
 * The Dure wordmark, drawn from the exported file as a mask (`.dure-wordmark`)
 * so it takes the colour of the screen it sits on instead of the one baked
 * into the export. The home and the pairing screens both head with it.
 */

import wordmarkUrl from "./assets/logo-dure-wordmark.svg";
import { element } from "./dom";

/** The 63×16 Dure wordmark exported from Figma. */
export function dureWordmark(): HTMLElement {
  const mark = element("span", "dure-wordmark");
  mark.style.setProperty("--glyph", `url("${wordmarkUrl}")`);
  mark.setAttribute("role", "img");
  mark.setAttribute("aria-label", "Dure");
  return mark;
}

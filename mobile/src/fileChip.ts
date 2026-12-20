/**
 * A chip for one file a message names: an image or file glyph, then what the
 * screen calls it (`ChatFile.label`). Under a message's pictures for the files
 * the phone does not show, and in a picture's own place in their row when the
 * phone cannot show it. One that opens its file is a button as tall as a
 * finger needs, with a line under the name: the file's kind and size, or what
 * became of opening it.
 */

import iconFile from "./assets/icon-file.svg";
import iconImage from "./assets/icon-image.svg";
import { element, glyph } from "./dom";

export function fileChip(tag: "li" | "span", label: string, picture: boolean): HTMLElement {
  const chip = element(tag, "chat__file");
  chip.append(glyph(picture ? iconImage : iconFile, 12), element("span", "chat__file-name", label));
  return chip;
}

/** What stands under the name of a file that opens. */
export interface OpeningState {
  readonly detail: string;
  /** It is being read: a tap does nothing until it is there. */
  readonly busy: boolean;
}

/** A chip that calls `open` when tapped. `show` changes its line in place, so
 * the rest of its message stays as drawn and the chip keeps focus. */
export function openingChip(
  label: string,
  picture: boolean,
  state: OpeningState,
  open: () => void,
): { readonly item: HTMLElement; readonly show: (state: OpeningState) => void } {
  const item = element("li", "chat__file-item");
  const chip = element("button", "chat__file chat__file--opens");
  chip.type = "button";
  chip.addEventListener("click", () => {
    if (chip.getAttribute("aria-busy") !== "true") open();
  });
  const detail = element("span", "chat__file-detail");
  const words = element("span", "chat__file-words");
  words.append(element("span", "chat__file-name", label), detail);
  chip.append(glyph(picture ? iconImage : iconFile, 20), words);
  item.append(chip);
  const show = (now: OpeningState) => {
    detail.textContent = now.detail;
    chip.setAttribute("aria-busy", String(now.busy));
  };
  show(state);
  return { item, show };
}

/**
 * A quiet chip for one file a person's message names: an image or file glyph,
 * then what the screen calls it (`ChatFile.label`). Under a message's
 * pictures for the files the phone does not show, and in a picture's own
 * place in their row when the phone cannot show it.
 */

import iconFile from "./assets/icon-file.svg";
import iconImage from "./assets/icon-image.svg";
import { element, glyph } from "./dom";

export function fileChip(tag: "li" | "span", label: string, picture: boolean): HTMLElement {
  const chip = element(tag, "chat__file");
  chip.append(glyph(picture ? iconImage : iconFile, 12), element("span", "chat__file-name", label));
  return chip;
}

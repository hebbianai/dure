/**
 * The pictures in a chat's composer (#1749): the attach button at the
 * field's left end, a picture pasted into the field, and the row of
 * thumbnails above the text, each with its own way out.
 *
 * A picture is made ready as it comes in (`preparePicture`), one at a time
 * since a photo is decoded at full size, so the row shows what will go. One
 * that cannot go is not added, and the composer's note says why. The picker
 * and a paste add up to five; pictures taken back from a queued or refused
 * message go in front of those already there, all of them, and the note says
 * when that makes more than five.
 */

import iconImage from "./assets/icon-image.svg";
import iconX from "./assets/icon-x.svg";
import { element, glyph, loader } from "./dom";
import { t } from "./i18n";
import {
  MAX_PROMPT_PICTURES,
  type PictureProblem,
  type PreparedPicture,
  type PromptPicture,
  pictureUrl,
  preparePicture,
} from "./promptPictures";

/** The types the picker offers and a paste may carry: what the computer takes. */
const ACCEPTED = "image/png,image/jpeg,image/gif,image/webp";

/** Why a picture was not added: its own problem, or a computer that takes none. */
export type ComposerPictureProblem = PictureProblem | "unavailable";

export interface ComposerPicturesOptions {
  /**
   * The computer takes pictures for this session. Without it there is no
   * button, and a picture pasted into the field is answered `unavailable`.
   */
  readonly offered: boolean;
  /** The row changed: a picture came, went, or is ready. */
  readonly changed: () => void;
  /** A picture was not added, and why. */
  readonly refused: (problem: ComposerPictureProblem) => void;
  readonly prepare?: (picture: Blob) => Promise<PreparedPicture>;
}

export interface ComposerPictures {
  /** The button at the field's left end; absent when pictures are not offered. */
  readonly attach?: HTMLElement;
  /** The row above the text, hidden while it holds nothing. */
  readonly tray: HTMLElement;
  /** The pictures ready to go, in order. */
  readonly pictures: readonly PromptPicture[];
  /** A picture is still being made ready: the message waits for it. */
  readonly preparing: boolean;
  /** Add pictures from the picker or a paste. */
  add(pictures: readonly Blob[]): Promise<void>;
  /**
   * Take pictures pasted or dropped into `field`. Text pasted with them still
   * pastes as text. Where pictures are not offered, an attempt is answered
   * `unavailable`.
   */
  listen(field: HTMLElement): void;
  /** Put pictures taken back in front of those in the row. */
  putBack(pictures: readonly PromptPicture[]): void;
  /** Empty the row: its pictures went with a message. */
  clear(): void;
}

export function createComposerPictures(options: ComposerPicturesOptions): ComposerPictures {
  const prepare = options.prepare ?? preparePicture;
  let pictures: readonly PromptPicture[] = [];
  let preparing = 0;
  /** Bumped by `clear`: pictures made ready for a row that was emptied meanwhile are dropped. */
  let generation = 0;
  /** The pictures being made ready, one after another, in the order they came. */
  let line: Promise<unknown> = Promise.resolve();
  /** Each picture's square, kept while it is in the row. */
  const tiles = new Map<string, HTMLElement>();
  const waiting: HTMLElement[] = [];

  const tray = element("div", "chat__pictures");
  tray.hidden = true;
  /** The button and its slot, where pictures are offered. */
  let attach: HTMLElement | undefined;
  let button: HTMLButtonElement | undefined;

  const tileOf = (picture: PromptPicture): HTMLElement => {
    const tile = element("div", "chat__picture");
    tile.setAttribute("role", "group");
    const image = element("img", "chat__picture-image");
    image.src = pictureUrl(picture);
    image.alt = "";
    const remove = element("button", "chat__picture-remove");
    remove.type = "button";
    const disc = element("span", "chat__picture-remove-disc");
    disc.append(glyph(iconX, 12));
    remove.append(disc);
    remove.addEventListener("click", () => {
      pictures = pictures.filter((kept) => kept !== picture);
      draw();
      options.changed();
    });
    tile.append(image, remove);
    return tile;
  };

  const draw = () => {
    tray.hidden = pictures.length === 0 && preparing === 0;
    const shown = pictures.map((picture, index) => {
      const tile = tiles.get(picture.id) ?? tileOf(picture);
      tiles.set(picture.id, tile);
      tile.setAttribute("aria-label", t("chat.pictures.picture", { n: index + 1 }));
      tile.lastElementChild?.setAttribute("aria-label", t("chat.pictures.remove", { n: index + 1 }));
      return tile;
    });
    for (const id of tiles.keys()) if (!pictures.some((picture) => picture.id === id)) tiles.delete(id);
    while (waiting.length < preparing) {
      const tile = element("div", "chat__picture chat__picture--preparing");
      tile.setAttribute("role", "status");
      tile.setAttribute("aria-label", t("chat.pictures.preparing"));
      tile.append(loader(16));
      waiting.push(tile);
    }
    waiting.length = preparing;
    tray.replaceChildren(...shown, ...waiting);
    // At the limit the button is dimmed as Send is when there is nothing to send.
    if (button) button.disabled = pictures.length + preparing >= MAX_PROMPT_PICTURES;
  };

  const add = async (files: readonly Blob[]) => {
    const room = Math.max(0, MAX_PROMPT_PICTURES - pictures.length - preparing);
    if (files.length > room) options.refused("count");
    const taken = files.slice(0, room);
    if (taken.length === 0) return;
    const started = generation;
    preparing += taken.length;
    draw();
    options.changed();
    const results = taken.map((file) => {
      const next = line.then(
        (): Promise<PreparedPicture> | PreparedPicture =>
          started === generation ? prepare(file) : { ok: false, problem: "unreadable" },
      ).catch((): PreparedPicture => ({ ok: false, problem: "unreadable" }));
      line = next;
      return next;
    });
    for (const next of results) {
      const result = await next;
      if (started !== generation) return;
      preparing -= 1;
      if (result.ok) pictures = [...pictures, result.picture];
      else options.refused(result.problem);
      draw();
      options.changed();
    }
  };

  if (options.offered) {
    const picker = element("input", "chat__picker");
    picker.type = "file";
    picker.accept = ACCEPTED;
    picker.multiple = true;
    picker.hidden = true;
    picker.addEventListener("change", () => {
      const chosen = [...(picker.files ?? [])];
      // Cleared, so choosing the same picture again is a change too.
      picker.value = "";
      void add(chosen);
    });
    button = element("button", "chat__attach");
    button.type = "button";
    button.setAttribute("aria-label", t("chat.pictures.attach"));
    button.append(glyph(iconImage, 18));
    button.addEventListener("click", () => picker.click());
    attach = element("div", "chat__attach-slot");
    attach.append(button, picker);
  }

  /** A paste's or a drop's pictures; any text with them still goes in as text. */
  const take = (event: Event, data: DataTransfer | null) => {
    const files = [...(data?.files ?? [])].filter((file) => file.type.startsWith("image/"));
    if (files.length === 0) return;
    if (!data?.types.includes("text/plain")) event.preventDefault();
    if (!options.offered) {
      options.refused("unavailable");
      return;
    }
    void add(files);
  };

  return {
    attach,
    tray,
    get pictures() {
      return pictures;
    },
    get preparing() {
      return preparing > 0;
    },
    add,
    listen(field) {
      field.addEventListener("paste", (event) => take(event, event.clipboardData));
      field.addEventListener("drop", (event) => take(event, event.dataTransfer));
    },
    putBack(taken) {
      if (taken.length === 0) return;
      pictures = [...taken, ...pictures];
      draw();
      options.changed();
      if (pictures.length + preparing > MAX_PROMPT_PICTURES) options.refused("count");
    },
    clear() {
      generation++;
      pictures = [];
      preparing = 0;
      draw();
    },
  };
}

/**
 * The pictures of a message on its way, above its words, drawn as the
 * conversation draws a message's images once it shows it. None draws nothing.
 */
export function pictureStrip(
  pictures: readonly PromptPicture[] = [],
  labels: readonly string[] = [],
): HTMLElement | undefined {
  if (pictures.length === 0) return undefined;
  const strip = element("div", "chat__images");
  const row = element("div", "chat__images-row");
  row.append(...localPictures(pictures, labels));
  strip.append(row);
  return strip;
}

/**
 * One box per picture this phone holds, drawn from memory, each by its
 * label where its message gave one (`ChatFile.label`), else by its place.
 */
export function localPictures(pictures: readonly PromptPicture[], labels: readonly string[] = []): HTMLElement[] {
  return pictures.map((picture, index) => {
    const box = element("div", "chat__image chat__image--local");
    const image = element("img", "chat__image-picture");
    image.src = pictureUrl(picture);
    image.alt = labels[index] ?? t("chat.pictures.picture", { n: index + 1 });
    box.append(image);
    return box;
  });
}

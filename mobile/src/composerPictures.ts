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
 *
 * Where a conversation takes other files too (`files`, #2824), the same row
 * holds them beside the pictures, as they are and by name.
 */

import iconFile from "./assets/icon-file.svg";
import iconImage from "./assets/icon-image.svg";
import iconPlus from "./assets/icon-plus-lg.svg";
import iconX from "./assets/icon-x.svg";
import { element, glyph, loader } from "./dom";
import { t } from "./i18n";
import {
  MAX_PROMPT_PICTURES,
  type PictureProblem,
  type PictureType,
  type PreparedPicture,
  type PromptPicture,
  pictureUrl,
  preparePicture,
} from "./promptPictures";

/** The types the picker offers and a paste may carry: what the computer takes. */
const ACCEPTED = "image/png,image/jpeg,image/gif,image/webp";

/**
 * Why a picture or a file was not added: a picture's own problem, a computer
 * that takes none, or a file that is empty, too large or one too many.
 */
export type ComposerProblem = PictureProblem | "unavailable" | "empty" | "large" | "many";

/** What the row holds: a picture made ready, or another file as it is. */
export type ComposerItem = { readonly id: string; readonly name: string } & (
  | { readonly picture: PromptPicture }
  | { readonly file: Blob }
);

export interface ComposerPicturesOptions {
  /**
   * The computer takes pictures for this session. Without it there is no
   * button, and a picture pasted into the field is answered `unavailable`.
   */
  readonly offered: boolean;
  /** Any other file may go too, up to `maxBytes`, and `most` in all. */
  readonly files?: { readonly most: number; readonly maxBytes: number };
  /** The row changed: a picture came, went, or is ready. */
  readonly changed: () => void;
  /** A picture was not added, and why. */
  readonly refused: (problem: ComposerProblem) => void;
  readonly prepare?: (picture: Blob) => Promise<PreparedPicture>;
}

export interface ComposerPictures {
  /** The button at the field's left end; absent when pictures are not offered. */
  readonly attach?: HTMLElement;
  /** The row above the text, hidden while it holds nothing. */
  readonly tray: HTMLElement;
  /** The pictures ready to go, in order. */
  readonly pictures: readonly PromptPicture[];
  /** Those and the other files, in the order they came. */
  readonly items: readonly ComposerItem[];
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
  /** The same for a row that holds other files too. */
  restore(items: readonly ComposerItem[]): void;
  /** Take these out of the row. */
  remove(ids: readonly string[]): void;
  /** Empty the row: its pictures went with a message. */
  clear(): void;
}

const ENDINGS: Record<PictureType, readonly [string, ...string[]]> = {
  "image/png": ["png"],
  "image/jpeg": ["jpg", "jpeg"],
  "image/gif": ["gif"],
  "image/webp": ["webp"],
};

/** A picture in the row. Drawn again it may have another type than its file,
 * whose name then gets the ending of that type. */
function pictureItem(picture: PromptPicture, name = ""): ComposerItem {
  const endings = ENDINGS[picture.mediaType];
  const dot = name.lastIndexOf(".");
  const fits = dot > 0 && endings.includes(name.slice(dot + 1).toLowerCase());
  const stem = dot > 0 ? name.slice(0, dot) : name || "picture";
  return { id: picture.id, name: fits ? name : `${stem}.${endings[0]}`, picture };
}

export function createComposerPictures(options: ComposerPicturesOptions): ComposerPictures {
  const prepare = options.prepare ?? preparePicture;
  const most = options.files?.most ?? MAX_PROMPT_PICTURES;
  const tooMany: ComposerProblem = options.files ? "many" : "count";
  let items: readonly ComposerItem[] = [];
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

  const takeOut = (ids: readonly string[]) => {
    items = items.filter(({ id }) => !ids.includes(id));
    draw();
    options.changed();
  };

  const tileOf = (item: ComposerItem): HTMLElement => {
    const tile = element("div", "chat__picture");
    tile.setAttribute("role", "group");
    if ("picture" in item) {
      const image = element("img", "chat__picture-image");
      image.src = pictureUrl(item.picture);
      image.alt = "";
      tile.append(image);
    } else {
      tile.classList.add("chat__picture--file");
      tile.append(glyph(iconFile, 18), element("span", "chat__picture-name", item.name));
    }
    const remove = element("button", "chat__picture-remove");
    remove.type = "button";
    const disc = element("span", "chat__picture-remove-disc");
    disc.append(glyph(iconX, 12));
    remove.append(disc);
    remove.addEventListener("click", () => takeOut([item.id]));
    tile.append(remove);
    return tile;
  };

  const draw = () => {
    tray.hidden = items.length === 0 && preparing === 0;
    const shown = items.map((item, index) => {
      const tile = tiles.get(item.id) ?? tileOf(item);
      tiles.set(item.id, tile);
      const { name } = item;
      const n = index + 1;
      const [label, remove] =
        "picture" in item
          ? [t("chat.pictures.picture", { n }), t("chat.pictures.remove", { n })]
          : [name, t("chat.files.remove", { name })];
      tile.setAttribute("aria-label", label);
      tile.lastElementChild?.setAttribute("aria-label", remove);
      return tile;
    });
    for (const id of tiles.keys()) if (!items.some((item) => item.id === id)) tiles.delete(id);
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
    if (button) button.disabled = items.length + preparing >= most;
  };

  /** What `blob` is in the row. One that is no picture, or can't be made one
   * that goes, goes as the file it is where files may. */
  const made = async (blob: Blob): Promise<ComposerItem | ComposerProblem> => {
    const name = blob instanceof File ? blob.name : "";
    if (options.files && blob.size === 0) return "empty";
    const result = await prepare(blob);
    if (result.ok) return pictureItem(result.picture, name);
    if (!options.files) return result.problem;
    if (blob.size > options.files.maxBytes) return "large";
    return { id: crypto.randomUUID(), name: name || "file", file: blob };
  };

  const add = async (files: readonly Blob[]) => {
    const room = Math.max(0, most - items.length - preparing);
    if (files.length > room) options.refused(tooMany);
    const taken = files.slice(0, room);
    if (taken.length === 0) return;
    const started = generation;
    preparing += taken.length;
    draw();
    options.changed();
    const results = taken.map((file) => {
      const next = line
        .then((): Promise<ComposerItem | ComposerProblem> | ComposerProblem =>
          started === generation ? made(file) : "unreadable",
        )
        .catch((): ComposerProblem => "unreadable");
      line = next;
      return next;
    });
    for (const next of results) {
      const result = await next;
      if (started !== generation) return;
      preparing -= 1;
      if (typeof result === "string") options.refused(result);
      else items = [...items, result];
      draw();
      options.changed();
    }
  };

  if (options.offered) {
    const picker = element("input", "chat__picker");
    picker.type = "file";
    if (!options.files) picker.accept = ACCEPTED;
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
    button.setAttribute("aria-label", t(options.files ? "chat.files.attach" : "chat.pictures.attach"));
    button.append(glyph(options.files ? iconPlus : iconImage, 18));
    button.addEventListener("click", () => picker.click());
    attach = element("div", "chat__attach-slot");
    attach.append(button, picker);
  }

  /** A paste's or a drop's pictures; any text with them still goes in as text. */
  const take = (event: Event, data: DataTransfer | null) => {
    const files = [...(data?.files ?? [])].filter((file) => options.files || file.type.startsWith("image/"));
    if (files.length === 0) return;
    if (!data?.types.includes("text/plain")) event.preventDefault();
    if (!options.offered) {
      options.refused("unavailable");
      return;
    }
    void add(files);
  };

  const restore = (taken: readonly ComposerItem[]) => {
    if (taken.length === 0) return;
    items = [...taken, ...items];
    draw();
    options.changed();
    if (items.length + preparing > most) options.refused(tooMany);
  };

  return {
    attach,
    tray,
    get pictures() {
      return items.flatMap((item) => ("picture" in item ? [item.picture] : []));
    },
    get items() {
      return items;
    },
    get preparing() {
      return preparing > 0;
    },
    add,
    listen(field) {
      field.addEventListener("paste", (event) => take(event, event.clipboardData));
      field.addEventListener("drop", (event) => take(event, event.dataTransfer));
    },
    putBack: (taken) => restore(taken.map((picture) => pictureItem(picture))),
    restore,
    remove: takeOut,
    clear() {
      generation++;
      items = [];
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

/**
 * The pictures this phone sent, by where the computer saved each, for as long
 * as the app runs (#1749). The conversation shows a message's picture that
 * this phone still holds; one it does not hold (sent from another device, or
 * before the app closed) shows by name.
 */

import type { ChatFile } from "./chat";
import type { ConversationImage } from "./conversationEntryWire";
import type { PromptPicture } from "./promptPictures";

/** The most held, in base64 characters: the last few messages' worth, however large each is. */
const MAX_HELD_CHARACTERS = 64 * 1024 * 1024;

/** By path, oldest first. */
const held = new Map<string, PromptPicture>();
let heldCharacters = 0;

/**
 * Hold a sent message's pictures by the paths the computer saved them at, in
 * order. A path already held keeps its picture: a path names one file.
 */
export function holdSentPictures(
  paths: readonly string[] | undefined,
  pictures: readonly PromptPicture[] | undefined,
): void {
  paths?.forEach((path, index) => {
    const picture = pictures?.[index];
    if (!picture || held.has(path)) return;
    held.set(path, picture);
    heldCharacters += picture.dataB64.length;
  });
  for (const [path, picture] of held) {
    if (heldCharacters <= MAX_HELD_CHARACTERS) break;
    held.delete(path);
    heldCharacters -= picture.dataB64.length;
  }
}

/** A message's files as its bubble shows them. */
export interface HeldFiles {
  /** The pictures this phone holds, shown from memory. */
  readonly pictures: readonly PromptPicture[];
  /** What the screen calls each of them, in the same order. */
  readonly labels: readonly string[];
  /** The pictures the computer shows when asked. */
  readonly asked: readonly ConversationImage[];
  /** The rest, as chips. */
  readonly others: readonly ChatFile[];
}

/** A message's files: the pictures this phone holds, those the computer shows, and the rest as chips. */
export function heldPictures(files: readonly ChatFile[]): HeldFiles {
  const pictures: PromptPicture[] = [];
  const labels: string[] = [];
  const asked: ConversationImage[] = [];
  const others: ChatFile[] = [];
  for (const file of files) {
    const picture = held.get(file.path);
    if (picture) {
      pictures.push(picture);
      labels.push(file.label);
    } else if (file.picture) asked.push(file.picture);
    else others.push(file);
  }
  return { pictures, labels, asked, others };
}

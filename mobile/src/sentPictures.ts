/**
 * The pictures this phone sent, by where the computer saved each, for as long
 * as the app runs (#1749). The conversation shows a message's picture that
 * this phone still holds; one it does not hold (sent from another device, or
 * before the app closed) shows by name.
 */

import type { ChatFile } from "./chat";
import type { PromptPicture } from "./promptPictures";

/** The most pictures held: the last few messages' worth. */
const MAX_HELD = 30;

/** By path, oldest first. */
const held = new Map<string, PromptPicture>();

/** Hold a sent message's pictures by the paths the computer saved them at, in order. */
export function holdSentPictures(
  paths: readonly string[] | undefined,
  pictures: readonly PromptPicture[] | undefined,
): void {
  paths?.forEach((path, index) => {
    const picture = pictures?.[index];
    if (!picture) return;
    held.delete(path);
    held.set(path, picture);
  });
  for (const oldest of held.keys()) {
    if (held.size <= MAX_HELD) break;
    held.delete(oldest);
  }
}

/** A message's files: the pictures this phone holds, and the rest by name. */
export function heldPictures(files: readonly ChatFile[]): {
  readonly pictures: readonly PromptPicture[];
  readonly names: readonly string[];
} {
  const pictures: PromptPicture[] = [];
  const names: string[] = [];
  for (const file of files) {
    const picture = held.get(file.path);
    if (picture) pictures.push(picture);
    else names.push(file.name);
  }
  return { pictures, names };
}

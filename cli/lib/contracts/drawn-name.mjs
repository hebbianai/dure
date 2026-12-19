/** A name that is somebody's text, on one line: a character that draws nothing,
 * breaks the line or moves others is shown by its code. */
export const drawnName = (name) => name.replace(/(?! )[\p{C}\p{Z}]/gu, (character) =>
  `<U+${character.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")}>`);

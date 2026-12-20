/** Validation primitives for JSON values that cross a process or network
 * boundary. Each caller keeps its own rule through the options. */

/** A JSON object: not null and not an array. */
export function record(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/** A record whose own keys are exactly `keys` (an array or a Set). */
export function exactKeys(value, keys) {
  if (!record(value)) return false;
  const expected = keys instanceof Set ? keys : new Set(keys);
  const actual = Object.keys(value);
  return actual.length === expected.size && actual.every((key) => expected.has(key));
}

/** Exactly `keys`, plus any of `optional` that are present: evidence a
 * writer may add that a reader tolerates without requiring it. */
export function exactKeysWithOptional(value, keys, optional) {
  return (
    record(value) &&
    exactKeys(value, [...keys, ...optional.filter((key) => Object.hasOwn(value, key))])
  );
}

const TEXT_SIZE = Object.freeze({
  utf8: (value) => Buffer.byteLength(value, "utf8"),
  utf16: (value) => value.length,
});
const C0_LAST = 0x1f;
const DEL = 0x7f;
const C1_LAST = 0x9f;

function rejectedCharacter(character, multiline, rejectC1) {
  const codePoint = character.codePointAt(0);
  if (codePoint <= C0_LAST) return !(multiline && (character === "\n" || character === "\t"));
  return codePoint === DEL || (rejectC1 && codePoint > DEL && codePoint <= C1_LAST);
}

/** The first control character in `value` that boundedText refuses under the
 * same options, or undefined. */
export function firstControlCharacter(value, { multiline = false, rejectC1 = false } = {}) {
  for (const character of value) {
    if (rejectedCharacter(character, multiline, rejectC1)) return character;
  }
  return undefined;
}

/**
 * A non-empty string of at most `maximum` units with no C0 control or DEL.
 * `unit` counts UTF-8 bytes or UTF-16 code units (`String#length`);
 * `multiline` allows newline and tab; `rejectC1` also refuses U+0080-U+009F.
 */
export function boundedText(
  value,
  maximum,
  { unit = "utf8", multiline = false, rejectC1 = false } = {},
) {
  if (typeof value !== "string" || value.length === 0) return false;
  if (TEXT_SIZE[unit](value) > maximum) return false;
  return firstControlCharacter(value, { multiline, rejectC1 }) === undefined;
}

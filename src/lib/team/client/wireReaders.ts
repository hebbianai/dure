// The small readers the team contract's documents are read with: each says
// whether a value is of a form, and none throws.

export type Document = Record<string, unknown>;

/** The latest time a date can hold (ECMA-262, "Time Values and Time Range"). */
export const LATEST_MS = 8.64e15;

export const record = (value: unknown): Document | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Document)
		: undefined;
export const text = (value: unknown): value is string => typeof value === "string";
export const count = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
/** A time in milliseconds since 1970 that a window can show. Formatting one
 * beyond what a date can hold throws. */
export const moment = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= LATEST_MS;
export const texts = (value: unknown): readonly string[] | undefined =>
	Array.isArray(value) && value.every(text) ? value : undefined;
/** Each item `read` can read; an item it cannot is left out. */
export const each = <T>(value: unknown, read: (item: unknown) => T | undefined): T[] =>
	Array.isArray(value) ? value.flatMap((item) => read(item) ?? []) : [];

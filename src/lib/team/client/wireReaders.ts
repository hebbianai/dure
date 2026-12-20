// Readers of what the team's documents say that more than one of them uses.

/** The latest time a date can hold (ECMA-262, "Time Values and Time Range"). */
export const LATEST_MS = 8.64e15;

/** A time in milliseconds since 1970 that a window can show. Formatting one
 * beyond what a date can hold throws. */
export const moment = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= LATEST_MS;

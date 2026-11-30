/**
 * Unknown-payload guards shared by boundary validators (IPC receipts,
 * persisted JSON, plugin manifests, Hmux wire records).
 *
 * A rule two contracts share lives here under one name with one meaning;
 * decimal strings (u64 ids, epochs, sequences) live in `decimalString.ts`.
 * Keep a shape only one contract uses local to its validator.
 */

/** The value as a plain object record, or undefined (arrays and null fail). */
export function asRecord(value: unknown): Record<string, unknown> | undefined {
	return value !== null && typeof value === "object" && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
	return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function nonEmptyString(value: unknown): value is string {
	return typeof value === "string" && value.length > 0;
}

/** The value when it is a non-empty string, otherwise undefined. */
export function asNonEmptyString(value: unknown): string | undefined {
	return nonEmptyString(value) ? value : undefined;
}

/** A non-empty string of at most `maximumLength` UTF-16 code units. */
export function boundedNonEmptyString(
	value: unknown,
	maximumLength: number,
): value is string {
	return nonEmptyString(value) && value.length <= maximumLength;
}

/** A string with at least one non-whitespace character. */
export function nonBlankString(value: unknown): value is string {
	return typeof value === "string" && value.trim().length > 0;
}

const SAFE_OPAQUE_ID = /^[A-Za-z0-9._:+-]{1,256}$/;

/** Hmux's opaque identity rule (session, workspace, runner, host, terminal
 *  epoch, provider and conversation ids): 1–256 ASCII letters, digits and
 *  `._:+-`. */
export function safeOpaqueId(value: unknown): value is string {
	return typeof value === "string" && SAFE_OPAQUE_ID.test(value);
}

/** Subset check: every observed key is allowed (missing keys are fine). */
export function hasOnlyKeys(
	value: Record<string, unknown>,
	allowed: readonly string[],
): boolean {
	const keys = new Set(allowed);
	return Object.keys(value).every((key) => keys.has(key));
}

export function positiveInteger(value: unknown): value is number {
	return Number.isSafeInteger(value) && Number(value) > 0;
}

/** Epoch-ms style integer: zero allowed, negatives refused. */
export function nonNegativeInteger(value: unknown): value is number {
	return Number.isSafeInteger(value) && Number(value) >= 0;
}

export function errorMessage(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

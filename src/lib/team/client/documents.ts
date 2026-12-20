// The small readers of a host's documents: what a value is, or nothing.

export type HostDocument = Record<string, unknown>;

export const record = (value: unknown): HostDocument | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as HostDocument)
		: undefined;
export const text = (value: unknown): value is string => typeof value === "string";
export const count = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
export const moment = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value);
export const texts = (value: unknown): readonly string[] | undefined =>
	Array.isArray(value) && value.every(text) ? value : undefined;
/** Each item `read` can read; an item it cannot is left out. */
export const each = <T>(value: unknown, read: (item: unknown) => T | undefined): T[] =>
	Array.isArray(value) ? value.flatMap((item) => read(item) ?? []) : [];

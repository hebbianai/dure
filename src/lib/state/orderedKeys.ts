// Ordered key lists kept as plain arrays (pins, open folds). Pure and
// import-free, so the desktop and the phone share it without pulling in
// either client's runtime.

/** `keys` with `key` added at the end; unchanged when it is there already. */
export function withKey(keys: readonly string[], key: string): readonly string[] {
	return keys.includes(key) ? keys : [...keys, key];
}

/** `keys` without `key`; unchanged when it is not there. */
export function withoutKey(keys: readonly string[], key: string): readonly string[] {
	return keys.includes(key) ? keys.filter((other) => other !== key) : keys;
}

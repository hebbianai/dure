/** The shapes the agent conversation's contracts check the same way: its
 * durable ids, tokens and bounded text. */

const DOMAIN_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/;
export const MAX_TOKEN_BYTES = 512;
export const MAX_TEXT_BYTES = 256 * 1024;
const encoder = new TextEncoder();

export function boundedText(
	value: unknown,
	maximum = MAX_TEXT_BYTES,
	allowEmpty = true,
): value is string {
	return (
		typeof value === "string" &&
		(allowEmpty || value.length > 0) &&
		encoder.encode(value).byteLength <= maximum
	);
}

export function domainId(value: unknown): value is string {
	return typeof value === "string" && DOMAIN_ID.test(value);
}

export function token(value: unknown): value is string {
	return (
		boundedText(value, MAX_TOKEN_BYTES, false) &&
		!Array.from(value).some((character) => {
			const code = character.charCodeAt(0);
			return code < 32 || code === 127;
		})
	);
}

export function nullableDomainId(value: unknown): value is string | null {
	return value === null || domainId(value);
}

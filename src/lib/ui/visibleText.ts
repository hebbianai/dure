// Text a person decides on, with nothing hidden in it: a character that draws
// nothing, or turns the text around, could make one name read as another.

/** Code points that draw nothing, draw a blank or change the direction, beyond
 * the control, format and separator characters. As `draws_nothing` in
 * crates/dure-app/provider-hooks/src/native_approval.rs. */
const DRAWS_NOTHING = new RegExp(
	"[" +
		"\\u034f\\u0e00\\u115f\\u1160\\u17b4\\u17b5\\u180b-\\u180f\\u181a-\\u181f\\u1879-\\u187f" +
		"\\u18ab-\\u18af\\u2065\\u2800\\u3164\\ua48d-\\ua48f\\ufa2e\\ufa2f\\ufb0f\\ufe00-\\ufe0f" +
		"\\uff00\\uffa0\\uffbf-\\uffc1\\uffc8\\uffc9\\uffd0\\uffd1\\uffd8\\uffd9\\uffdd-\\uffdf" +
		"\\uffe7\\uffef-\\ufff8\\ufffc\\u{13441}\\u{13442}\\u{16fe4}\\u{1d159}\\u{e0000}-\\u{e0fff}" +
		"\\p{Cc}\\p{Cf}\\p{Zl}\\p{Zp}]",
	"u",
);

export const isUnsafeDisplayCharacter = (character: string): boolean =>
	DRAWS_NOTHING.test(character);

export function escapeCodePoint(character: string): string {
	const codePoint = character.codePointAt(0);
	if (codePoint === undefined) return "";
	const hexadecimal = codePoint.toString(16);
	return codePoint <= 0xffff
		? `\\u${hexadecimal.padStart(4, "0")}`
		: `\\u{${hexadecimal}}`;
}

/** `path` as it is when everything in it can be seen. Otherwise what can't be
 * is spelled out: such characters, blanks other than a space, a space at an end
 * of a name or beside another, and then every backslash, which a spelling
 * starts with. A path that holds such a spelling itself is spelled out too, so
 * two folders never read the same. */
export function visiblePath(path: string): string {
	const characters = Array.from(path);
	const atEdge = (index: number) => /^[ /\\]?$/.test(characters[index] ?? "");
	let hidden = /\\u(?:[0-9a-f]{4}|\{)/i.test(path);
	const spelled = characters.map((character, index) => {
		if (character === "\\") return "\\\\";
		const unseen =
			character === " "
				? atEdge(index - 1) || atEdge(index + 1)
				: /\p{Zs}/u.test(character) || isUnsafeDisplayCharacter(character);
		if (!unseen) return character;
		hidden = true;
		return escapeCodePoint(character);
	});
	return hidden ? spelled.join("") : path;
}

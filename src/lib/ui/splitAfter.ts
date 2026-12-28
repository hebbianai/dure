/** Split after any of the given characters, keeping it with the preceding text. */
export function splitAfter(text: string, characters: string): string[] {
	const parts: string[] = [];
	let part = "";
	for (const character of text) {
		part += character;
		if (characters.includes(character)) {
			parts.push(part);
			part = "";
		}
	}
	if (part || parts.length === 0) parts.push(part);
	return parts;
}

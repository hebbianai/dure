/** The parts of a Host's name, or of a sentence that has one in it, that a line
 *  may end after: a name's parts with the dot that ends each, its last two
 *  together ("example.com"), and a sentence's words and spaces. Joined, they
 *  are `text` again. */
export function hostNameParts(text: string): string[] {
	// Take one space, through the first dot with two labels ahead, or the rest of the word.
	return text.match(/ |[^ ]*?\.(?=[^\s.]+\.[^\s.])|[^ ]+/g) ?? [""];
}

/** A part as three pieces, for where it is wider than a line and has to break
 *  inside: the middle one, its dot with the letter before it and a short ending
 *  such as "com", or the first letter of a longer one, holds together, so that
 *  no line is left with "com" alone. It is short enough for any line. */
export function hostNameEnd(part: string): [before: string, held: string, after: string] {
	const at = /[^-]?\.(?:[^-]{1,4}$|[^-])/u.exec(part);
	if (!at) return [part, "", ""];
	const end = at.index + at[0].length;
	return [part.slice(0, at.index), at[0], part.slice(end)];
}

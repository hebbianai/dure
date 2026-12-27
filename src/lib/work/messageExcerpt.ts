// What a message that search found shows of itself (#3270): its words around
// the first one looked for.
import { markdownPlainText } from "@/lib/markdown/markdownPlainText";

/** How much is said before the first match, and how much in all: two lines of
 * the list, with room to spare. */
const BEFORE = 24;
const MOST = 240;

interface ExcerptPart {
	text: string;
	/** One of the words looked for. */
	match: boolean;
}

/** `body` from a little before the first word of `query` in it, in parts, as
 * one line of plain text. */
export function messageExcerpt(body: string, query: string): ExcerptPart[] {
	const words = query.split(/\s+/u).filter(Boolean).sort((a, b) => b.length - a.length);
	// A search finds "İ" by an "i"; a pattern doesn't fold them.
	const pattern = words
		.map((word) => word.replace(/[\\^$.*+?()[\]{}|]/gu, "\\$&").replace(/i\u0307?|İ/giu, "(?:i\u0307?|İ)"))
		.join("|");
	const search = new RegExp(`(${pattern || "(?!)"})`, "iu");
	const oneLine = (text: string) => text.replace(/\s+/gu, " ").trim();
	const plain = oneLine(markdownPlainText(body));
	// A word may stand only in what the plain text leaves out, as a link's address.
	const text = search.test(plain) ? plain : oneLine(body);
	const first = Math.max(text.search(search), 0);
	const space = first > BEFORE ? text.indexOf(" ", first - BEFORE) + 1 : 0;
	const start = first > BEFORE && (space === 0 || space > first) ? first : space;
	// Not ending in half a character.
	const shown = (start > 0 ? "…" : "") + text.slice(start, start + MOST).replace(/\p{Cs}$/u, "");
	return shown
		.split(new RegExp(search, "giu"))
		.map((part, index) => ({ text: part, match: index % 2 === 1 }))
		.filter((part) => part.text !== "");
}

/**
 * A sentence of this app's with a name in it, as runs to draw. The name and
 * the letters joined to it (a particle, a full stop) are one whole run, so a
 * name is not cut at its hyphen. The text itself stays plain: nothing
 * invisible rides along when a person copies it.
 */

import { element } from "./dom";
import { t } from "./i18n";
import "./textParts.css";

/** One run of a line's words; `whole` is a run the line must not break. */
export interface TextPart {
	readonly text: string;
	readonly whole?: true;
}

/** Where a name goes in a template, so the words around it stay the
 * language's own. Never in the text a person sees or copies. */
const SLOT = "\u0000";

/** The slot with the letters joined to it. */
const JOINED = new RegExp(`(\\S*${SLOT}\\S*)`);

/** What `say` says with `name` wherever it puts the stand-in it is given. */
export function partsNaming(name: string, say: (standIn: string) => string): TextPart[] {
	return say(SLOT)
		.split(JOINED)
		.map((text): TextPart =>
			text.includes(SLOT) ? { text: text.replaceAll(SLOT, () => name), whole: true } : { text },
		)
		.filter((part) => part.text !== "");
}

/** The message `key` with `name` in its `slot`. */
export function partsAround(key: string, slot: string, name: string): TextPart[] {
	return partsNaming(name, (standIn) => t(key, { [slot]: standIn }));
}

/** The runs, to append to a line. */
export function drawParts(parts: readonly TextPart[]): (Node | string)[] {
	return parts.map((part) => (part.whole ? element("span", "text-whole", part.text) : part.text));
}

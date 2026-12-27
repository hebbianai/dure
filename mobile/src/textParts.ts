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

/** The message `key` with `name` in its `slot`, and `vars` in its others. */
export function partsAround(key: string, slot: string, name: string, vars: Record<string, string | number> = {}): TextPart[] {
	const [before, after = ""] = t(key, { ...vars, [slot]: SLOT }).split(SLOT);
	const lead = /\S*$/.exec(before)?.[0] ?? "";
	const tail = /^\S*/.exec(after)?.[0] ?? "";
	const parts: TextPart[] = [
		{ text: before.slice(0, before.length - lead.length) },
		{ text: lead + name + tail, whole: true },
		{ text: after.slice(tail.length) },
	];
	return parts.filter((part) => part.text !== "");
}

/** The runs, to append to a line. */
export function drawParts(parts: readonly TextPart[]): (Node | string)[] {
	return parts.map((part) => (part.whole ? element("span", "text-whole", part.text) : part.text));
}

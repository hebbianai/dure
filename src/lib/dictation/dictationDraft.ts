import { withDictation } from "@/lib/dictation/dictationText";
import type { DictationWords } from "@/lib/ipc/dictation";

type Part = { kind: "typed" | "settled" | "provisional"; text: string };
type Selection = { start: number; end: number };

export interface DictationDraft extends DictationWords {
	parts: Part[];
	/** Words of this unfinished phrase the person already corrected. */
	corrected?: number;
}

/** Keep only speech between renders. A queued message restored to the
 * underlying draft, for example, must survive both Stop and Escape. */
export function speechRanges({ parts, settled, provisional, corrected }: DictationDraft) {
	let at = 0;
	const ranges = [];
	for (const part of parts) {
		if (part.kind === "typed") at += part.text.length;
		else ranges.push({ at, part });
	}
	return { ranges, settled, provisional, corrected };
}

export function typedDraft(text: string, speech?: ReturnType<typeof speechRanges>): DictationDraft {
	const parts: Part[] = [];
	let start = 0;
	for (const { at, part } of speech?.ranges ?? []) {
		if (at > start) parts.push({ kind: "typed", text: text.slice(start, at) });
		parts.push(part);
		start = at;
	}
	if (start < text.length) parts.push({ kind: "typed", text: text.slice(start) });
	return { parts, corrected: speech?.corrected, settled: speech?.settled ?? "", provisional: speech?.provisional ?? "" };
}

export function draftText(parts: Part[]): string {
	return parts.map((p) => p.text).join("");
}

export function typedText(parts: Part[]): string {
	return draftText(parts.filter((part) => part.kind === "typed"));
}

// Offsets, like textarea selectionStart, are UTF-16 code units.
function split(parts: Part[], offset: number): [Part[], Part[]] {
	const left: Part[] = [];
	const right: Part[] = [];
	for (const part of parts) {
		if (offset > 0) left.push({ ...part, text: part.text.slice(0, offset) });
		if (offset < part.text.length) right.push({ ...part, text: part.text.slice(Math.max(0, offset)) });
		offset -= part.text.length;
	}
	return [left, right];
}

/** Only the replacement belongs to the person. The caret disambiguates
 * identical runs of text, including a typed copy of a dictated word. */
export function editDictation(draft: DictationDraft, next: string, caret: number, replaced?: Selection): DictationDraft {
	const before = draftText(draft.parts);
	let end = before.length;
	let tail = next.length;
	while (tail > caret && end > (replaced?.end ?? 0) && before[end - 1] === next[tail - 1]) {
		end--;
		tail--;
	}
	let start = 0;
	const limit = Math.min(end, caret, replaced?.start ?? caret);
	while (start < limit && before[start] === next[start]) start++;
	const [left] = split(draft.parts, start);
	const [, right] = split(draft.parts, end);
	const text = next.slice(start, tail);
	if (text) {
		const last = left[left.length - 1];
		if (last?.kind === "typed") last.text += text;
		else left.push({ kind: "typed", text });
	}
	const parts = [...left, ...right];
	// An edit inside a guess accepts the visible phrase as corrected. Its
	// untouched words still belong to this recording for Escape. Further
	// readings of the same phrase can only extend it.
	const guess = draft.parts.findIndex((p) => p.kind === "provisional");
	if (guess >= 0) {
		const at = draftText(draft.parts.slice(0, guess)).length;
		if (start < at + draft.parts[guess]!.text.length && end > at) {
			for (const part of parts) {
				if (part.kind === "provisional") part.kind = "settled";
			}
			return { ...draft, parts, corrected: draft.provisional.split(/\s+/u).length };
		}
	}
	return { ...draft, parts };
}

function without(parts: Part[], selection: Selection, remove: (part: Part) => boolean) {
	const keep = (part: Part) => !remove(part);
	const position = (offset: number) => draftText(split(parts, offset)[0].filter(keep)).length;
	return {
		parts: parts.filter(keep),
		selection: { start: position(selection.start), end: position(selection.end) },
	};
}

export function discardDictation(draft: DictationDraft, selection: Selection) {
	return without(draft.parts, selection, (part) => part.kind !== "typed").selection;
}

/** A newer reading replaces the last guess where it appeared. When there
 * is no guess in flight, the next phrase follows the person's cursor. */
export function followDictation(draft: DictationDraft, words: DictationWords, selection: Selection) {
	const phrase = words.settled.slice(draft.settled.length).trim();
	const corrected = phrase ? undefined : draft.corrected;
	const remaining = (text: string, count?: number) =>
		count ? text.split(/\s+/u).slice(count).join(" ") : text;
	const added = remaining(phrase, draft.corrected);
	const guess = draft.parts.findIndex((p) => p.kind === "provisional");
	const kept = without(draft.parts, selection, (p) => p.kind === "provisional");
	const at = guess < 0 ? kept.selection.end : draftText(draft.parts.slice(0, guess)).length;
	const [left, right] = split(kept.parts, at);
	const parts = [...left];
	const insert = (text: string, kind: Part["kind"]) => {
		if (!text) return;
		const prefix = draftText(parts);
		const suffix = withDictation(prefix, text).slice(prefix.length);
		parts.push({ kind, text: suffix });
	};
	insert(added, "settled");
	insert(remaining(words.provisional, corrected), "provisional");
	const inserted = draftText(parts).length - at;
	const space = inserted && /^[^\s\p{P}]/u.test(draftText(right)) ? " " : "";
	const last = parts[parts.length - 1];
	if (space && last) last.text += space;
	const move = (n: number, before: number) =>
		n < at || (guess >= 0 && before === at) ? n : n + inserted + (n > at ? space.length : 0);
	return {
		draft: { ...words, corrected, parts: [...parts, ...right] },
		selection: { start: move(kept.selection.start, selection.start), end: move(kept.selection.end, selection.end) },
		added,
	};
}

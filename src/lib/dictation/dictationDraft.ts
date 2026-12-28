import { withDictation } from "@/lib/dictation/dictationText";
import type { DictationWords } from "@/lib/ipc/dictation";

type Part = { kind: "typed" | "settled" | "provisional"; text: string };
type Selection = { start: number; end: number };

export interface DictationDraft extends DictationWords {
	parts: Part[];
	/** Words of this unfinished phrase the person already corrected. */
	corrected?: Selection & { heard: string };
}

/** Speech is anchored to typed offsets. Keep the last typed string only
 * as the baseline for detecting an outside edit, never as the draft. */
export function speechRanges({ parts, settled, provisional, corrected }: DictationDraft) {
	let at = 0;
	const ranges = [];
	for (const part of parts) {
		if (part.kind === "typed") at += part.text.length;
		else ranges.push({ at, part });
	}
	return { ranges, settled, provisional, corrected, against: typedText(parts) };
}

function project(text: string, speech?: ReturnType<typeof speechRanges>) {
	const parts: Part[] = [];
	let start = 0;
	const edit = speech && speech.against !== text ? changedRange(speech.against, text) : undefined;
	for (const range of speech?.ranges ?? []) {
		const at = edit ? moved(range.at, edit) : range.at;
		if (at > start) parts.push({ kind: "typed", text: text.slice(start, at) });
		parts.push(range.part);
		start = at;
	}
	if (start < text.length) parts.push({ kind: "typed", text: text.slice(start) });
	return parts;
}

export function typedDraft(text: string, speech?: ReturnType<typeof speechRanges>): DictationDraft {
	const parts = project(text, speech);
	let corrected = speech?.corrected;
	if (speech && corrected && speech.against !== text) {
		const before = draftText(project(speech.against, speech));
		corrected = moveCorrection(corrected, changedRange(before, draftText(parts)));
	}
	return { parts, corrected, settled: speech?.settled ?? "", provisional: speech?.provisional ?? "" };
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

// Selection before input and caret after it disambiguate a replacement
// sharing letters with the guess, or an identical typed copy of a word.
function changedRange(before: string, next: string, caret?: number, replaced?: Selection) {
	let end = before.length;
	let tail = next.length;
	while (tail > (caret ?? 0) && end > (replaced?.end ?? 0) && before[end - 1] === next[tail - 1]) {
		end--;
		tail--;
	}
	let start = 0;
	const limit = Math.min(end, tail, caret ?? tail, replaced?.start ?? tail);
	while (start < limit && before[start] === next[start]) start++;
	return { start, end, tail };
}

function moved(at: number, { start, end, tail }: ReturnType<typeof changedRange>) {
	return at <= start ? at : Math.max(tail, at + tail - end);
}

function moveCorrection(old: NonNullable<DictationDraft["corrected"]>, edit: ReturnType<typeof changedRange>) {
	// Adjacent typing continues the correction, including after a selection
	// was replaced by the first keystroke.
	const end = edit.start === old.end ? edit.tail : moved(old.end, edit);
	return { heard: old.heard, start: moved(old.start, edit), end };
}

export function editDictation(draft: DictationDraft, next: string, caret: number, replaced?: Selection): DictationDraft {
	const edit = changedRange(draftText(draft.parts), next, caret, replaced);
	const { start, end, tail } = edit;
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
			const corrected = {
				heard: draft.provisional,
				start: Math.min(draft.corrected?.start ?? at, start),
				end: moved(at + draft.parts[guess]!.text.length, edit),
			};
			return { ...draft, parts, corrected };
		}
	}
	const corrected = draft.corrected && moveCorrection(draft.corrected, edit);
	return { ...draft, parts, corrected };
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

// The reader can repeat either the guess or the correction, including
// changes to word breaks. Consume the matching prefix before extending it.
function afterCorrection(text: string, draft: DictationDraft): string {
	if (!draft.corrected || !text) return text;
	const { start, end, heard } = draft.corrected;
	const written = draftText(draft.parts).slice(start, end).trim();
	const prefix = [heard, written]
		.filter((part) => part && text.startsWith(part))
		.sort((a, b) => b.length - a.length)[0];
	if (prefix) return text.slice(prefix.length).trimStart();
	// If both changed again the reader has no word timings. Respect the
	// corrected span and take only the continuation of the old phrase.
	return text.split(/\s+/u).slice(heard.split(/\s+/u).length).join(" ");
}

/** A newer reading replaces the last guess where it appeared. When there
 * is no guess in flight, the next phrase follows the person's cursor. */
export function followDictation(draft: DictationDraft, words: DictationWords, selection: Selection) {
	const phrase = words.settled.slice(draft.settled.length).trim();
	const corrected = phrase ? undefined : draft.corrected;
	const added = afterCorrection(phrase, draft);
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
	insert(corrected ? afterCorrection(words.provisional, draft) : words.provisional, "provisional");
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

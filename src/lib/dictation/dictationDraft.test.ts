import { describe, expect, it } from "vitest";
import { discardDictation, draftText, editDictation, followDictation, speechRanges, typedDraft, typedText } from "./dictationDraft";

const caret = (at: number) => ({ start: at, end: at });

describe("speech in a draft", () => {
	it("replaces a guess at the original cursor even after a move, then follows the new cursor", () => {
		const first = followDictation(typedDraft("🚲 south"), { settled: "", provisional: "east" }, caret(2));
		expect(draftText(first.draft.parts)).toBe("🚲 east south");
		expect(first.selection).toEqual(caret(7));
		const settled = followDictation(first.draft, { settled: "west", provisional: "" }, caret(0));
		expect(draftText(settled.draft.parts)).toBe("🚲 west south");
		expect(settled.selection).toEqual(caret(0));
		const next = followDictation(settled.draft, { settled: "west north", provisional: "" }, caret(0));
		expect(draftText(next.draft.parts)).toBe("north 🚲 west south");
		expect(next.added).toBe("north");
		expect(typedText(next.draft.parts)).toBe("🚲 south");
	});

	it("keeps typed edits on both sides and inside the dictated words on Escape", () => {
		const first = followDictation(typedDraft("a b"), { settled: "one", provisional: "two" }, caret(1));
		const typed = editDictation(first.draft, "a o!ne two b", 4);
		const more = editDictation(typed, "a o!ne two bc", 13);
		expect(typedText(more.parts)).toBe("a! bc");
		expect(discardDictation(more, { start: 4, end: 13 })).toEqual({ start: 2, end: 5 });
		const last = followDictation(more, { settled: "one three", provisional: "" }, caret(13));
		expect(draftText(last.draft.parts)).toBe("a o!ne three bc");
	});

	it("uses the caret to disambiguate an identical typed copy and a deletion", () => {
		const first = followDictation(typedDraft(""), { settled: "go", provisional: "" }, caret(0));
		const typed = editDictation(first.draft, "gogo", 2);
		const erased = editDictation(typed, "go", 2);
		expect(typedText(erased.parts)).toBe("go");
		expect(draftText(followDictation(erased, { settled: "go", provisional: "" }, caret(2)).draft.parts)).toBe("go");
	});

	it("keeps a cursor moved to the start and a correction of the whole guess", () => {
		const first = followDictation(typedDraft(""), { settled: "", provisional: "cap" }, caret(0));
		const next = followDictation(first.draft, { settled: "", provisional: "cat" }, caret(0));
		expect(next.selection).toEqual(caret(0));
		const edit = editDictation(next.draft, "car", 3, { start: 0, end: 3 });
		const last = followDictation(edit, { settled: "cat", provisional: "" }, caret(3));
		expect(draftText(last.draft.parts)).toBe("car");
	});

	it("does not repeat a typed correction when the reading agrees and continues", () => {
		const first = followDictation(typedDraft(""), { settled: "", provisional: "go left" }, caret(0));
		const edit = editDictation(first.draft, "go right", 8, { start: 3, end: 7 });
		const next = followDictation(edit, { settled: "", provisional: "go right now" }, caret(8));
		expect(draftText(next.draft.parts)).toBe("go right now");
		expect(typedText(next.draft.parts)).toBe("right");
		const last = followDictation(next.draft, { settled: "go right now.", provisional: "" }, caret(12));
		expect(draftText(last.draft.parts)).toBe("go right now.");
	});

	it.each([["some thing", "something"], ["something", "some thing"]])(
		"keeps the continuation after correcting %s to %s", (heard, written) => {
			const first = followDictation(typedDraft(""), { settled: "", provisional: heard }, caret(0));
			const edit = editDictation(first.draft, written, written.length, { start: 0, end: heard.length });
			const settled = `${written} else`;
			const last = followDictation(edit, { settled, provisional: "" }, caret(written.length));
			expect(draftText(last.draft.parts)).toBe(settled);
			expect(typedText(last.draft.parts)).toBe(written);
		},
	);

	it("moves the speech along when a picker replaces an earlier query", () => {
		const first = followDictation(typedDraft("@idx "), { settled: "Check", provisional: "" }, caret(5));
		const change = typedDraft("src/index.ts ", speechRanges(first.draft));
		expect(draftText(change.parts)).toBe("src/index.ts Check");
	});

	it("tracks a correction across keystrokes and a file pick before it", () => {
		const first = followDictation(typedDraft("@idx "), { settled: "", provisional: "some thing" }, caret(5));
		let edit = editDictation(first.draft, "@idx s", 6, { start: 5, end: 15 });
		for (const letter of "omething") {
			const next = draftText(edit.parts) + letter;
			edit = editDictation(edit, next, next.length);
		}
		const picked = typedDraft("src/index.ts something", speechRanges(edit));
		const last = followDictation(picked, { settled: "something else", provisional: "" }, caret(22));
		expect(draftText(last.draft.parts)).toBe("src/index.ts something else");
		expect(typedText(last.draft.parts)).toBe("src/index.ts something");
	});
});

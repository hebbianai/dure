import { describe, expect, it, vi } from "vitest";
import { dropPressSelection, selectionAtPress } from "@/lib/ui/pressedSelection";

const box = (left: number, top: number, right: number, bottom: number) => ({ left, top, right, bottom });

function selection(words: string, boxes: ReturnType<typeof box>[][] = []) {
	return {
		isCollapsed: words === "",
		rangeCount: boxes.length,
		getRangeAt: (index: number) => ({ getClientRects: () => boxes[index] }),
		toString: () => words,
		removeAllRanges: vi.fn(),
	} as unknown as Selection & { removeAllRanges: ReturnType<typeof vi.fn> };
}

describe("selectionAtPress", () => {
	it("finds a press on the selected words, on any of their lines", () => {
		const selected = selection("two lines", [[box(10, 10, 90, 24), box(10, 26, 40, 40)]]);
		expect(selectionAtPress(selected, 20, 30)).toEqual({ onWords: true, words: "two lines" });
		expect(selectionAtPress(selected, 60, 30)).toEqual({ onWords: false, words: "two lines" });
	});

	it("finds nothing selected without a selection", () => {
		expect(selectionAtPress(null, 1, 1)).toEqual({ onWords: false, words: "" });
		expect(selectionAtPress(selection(""), 1, 1)).toEqual({ onWords: false, words: "" });
	});
});

describe("dropPressSelection", () => {
	it("takes away the word the press selected", () => {
		const now = selection("word");
		dropPressSelection(now, { onWords: false, words: "" });
		expect(now.removeAllRanges).toHaveBeenCalled();
	});

	it("keeps what was selected before the press", () => {
		const now = selection("a sentence");
		dropPressSelection(now, { onWords: false, words: "a sentence" });
		expect(now.removeAllRanges).not.toHaveBeenCalled();
	});

	it("leaves a menu opened without a press alone", () => {
		const now = selection("a sentence");
		dropPressSelection(now, undefined);
		expect(now.removeAllRanges).not.toHaveBeenCalled();
	});
});

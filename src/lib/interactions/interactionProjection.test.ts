import { describe, expect, it } from "vitest";
import {
	answerFitsResponse,
	type DecisionResponseProjection,
} from "@/lib/interactions/interactionProjection";

describe("answerFitsResponse", () => {
	it("counts a text answer in UTF-8 bytes against both bounds", () => {
		const response: DecisionResponseProjection = {
			kind: "text",
			minBytes: 10,
			maxBytes: 12,
		};
		expect(answerFitsResponse({ kind: "text", value: "hi" }, response)).toBe(
			false,
		);
		expect(
			answerFitsResponse({ kind: "text", value: "ten bytes!" }, response),
		).toBe(true);
		// Four Korean syllables are 12 bytes; five are 15.
		expect(
			answerFitsResponse({ kind: "text", value: "가나다라" }, response),
		).toBe(true);
		expect(
			answerFitsResponse({ kind: "text", value: "가나다라마" }, response),
		).toBe(false);
	});

	it("takes only offered options, within the selection bounds", () => {
		const response: DecisionResponseProjection = {
			kind: "select",
			options: [
				{ id: "a", label: "A" },
				{ id: "b", label: "B" },
			],
			minSelections: 1,
			maxSelections: 1,
		};
		expect(
			answerFitsResponse({ kind: "select", optionIds: ["a"] }, response),
		).toBe(true);
		expect(
			answerFitsResponse({ kind: "select", optionIds: ["a", "b"] }, response),
		).toBe(false);
		expect(
			answerFitsResponse({ kind: "select", optionIds: ["z"] }, response),
		).toBe(false);
		expect(answerFitsResponse({ kind: "text", value: "a" }, response)).toBe(
			false,
		);
	});
});

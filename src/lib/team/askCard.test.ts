import { describe, expect, it } from "vitest";
import { askNoteKey, FIELD_ANSWER_BYTES, fieldsAnswer, settledAnswer } from "@/lib/team/askCard";
import type { TeamAsk } from "@/lib/team/teamModel";

const choices: TeamAsk["response"] = {
	kind: "select",
	options: [
		{ id: "o1", label: "Yes" },
		{ id: "o2", label: "No" },
	],
	minSelections: 1,
	maxSelections: 1,
};

describe("the card under a question", () => {
	it("knows how the question was settled once the settling message is there", () => {
		const answered: TeamAsk = { response: choices, state: "answered", settledBy: 4 };
		const chose = { seq: 4, answers: { seq: 3, value: { kind: "select" as const, optionIds: ["o2"] } } };
		expect(settledAnswer(answered, [{ seq: 3 }, chose])).toEqual({ kind: "select", optionIds: ["o2"] });
		expect(settledAnswer(answered, [{ seq: 3 }, { seq: 4 }])).toBe("words");
		// Not loaded yet: it says nothing rather than guess.
		expect(settledAnswer(answered, [{ seq: 3 }])).toBeUndefined();
		expect(settledAnswer({ response: choices, state: "open" }, [chose])).toBeUndefined();
	});

	it("sends fields trimmed, with at least one filled in and none over the limit", () => {
		const fields = [
			{ id: "when", label: "When?", value: "Tomorrow" },
			{ id: "who", label: "Who?" },
		];
		expect(fieldsAnswer(fields, {})).toEqual({
			kind: "fields",
			values: [
				{ id: "when", value: "Tomorrow" },
				{ id: "who", value: "" },
			],
		});
		expect(fieldsAnswer(fields, { when: "  Monday ", who: " Ana" })).toEqual({
			kind: "fields",
			values: [
				{ id: "when", value: "Monday" },
				{ id: "who", value: "Ana" },
			],
		});
		expect(fieldsAnswer(fields, { when: "   " })).toBeUndefined();
		// Bytes, as the host counts them: 343 three-byte characters are over.
		expect(fieldsAnswer(fields, { who: "가".repeat(Math.ceil(FIELD_ANSWER_BYTES / 3) + 1) })).toBeUndefined();
		expect(fieldsAnswer(fields, { who: "a".repeat(FIELD_ANSWER_BYTES) })).toBeDefined();
	});

	it("says a form it can't draw is answered in a newer Dure, and never asks for words", () => {
		const unknown: TeamAsk = { response: { kind: "unknown" }, state: "open" };
		expect(askNoteKey(unknown, undefined)).toBe("team.question.newerDure");
		expect(askNoteKey({ ...unknown, state: "answered" }, "words")).toBe("team.question.newerDure");
		expect(askNoteKey({ response: choices, state: "withdrawn" }, undefined)).toBe("team.question.withdrawn");
		expect(askNoteKey({ response: choices, state: "passed" }, undefined)).toBe("team.question.passed");
		expect(askNoteKey({ response: choices, state: "answered" }, "words")).toBe("team.question.answeredInWords");
		expect(askNoteKey({ response: choices, state: "answered" }, { kind: "select", optionIds: ["o1"] })).toBeUndefined();
		expect(askNoteKey({ response: choices, state: "open" }, undefined)).toBeUndefined();
	});
});

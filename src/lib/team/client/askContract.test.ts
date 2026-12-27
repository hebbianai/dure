import { describe, expect, it } from "vitest";
import { readAnswers, readAsk } from "@/lib/team/client/askContract";

const select = {
	kind: "select",
	options: [
		{ id: "o1", label: "Keep the old tokens", descriptionMarkdown: "needs a migration" },
		{ id: "o2", label: "Start fresh" },
	],
	minSelections: 1,
	maxSelections: 1,
};

describe("an agent's question, read at the boundary", () => {
	it("reads choices and fields in the host's form", () => {
		expect(readAsk({ response: select, state: "answered", settledBy: 42, settledAtMs: 9 })).toEqual({
			response: select,
			state: "answered",
			settledBy: 42,
			settledAtMs: 9,
		});
		const fields = {
			kind: "fields",
			fields: [{ id: "f1", label: "When should it go out?", value: "Tomorrow, 9:00 AM" }, { id: "f2", label: "Who?" }],
		};
		expect(readAsk({ response: fields, state: "open" })).toEqual({ response: fields, state: "open" });
		// Asked in words only: no card.
		expect(readAsk({ state: "open" })).toEqual({ state: "open" });
	});

	it("reads a form it can't draw whole as unknown, never as a card missing part of it", () => {
		const unknown = (response: unknown) => readAsk({ response, state: "open" })?.response;
		expect(unknown({ kind: "secret", name: "npm token" })).toEqual({ kind: "unknown" });
		// One choice it can't read would offer a different question.
		expect(unknown({ ...select, options: [...select.options, { id: "o3" }] })).toEqual({ kind: "unknown" });
		expect(unknown({ ...select, options: [] })).toEqual({ kind: "unknown" });
		expect(unknown({ ...select, maxSelections: 3 })).toEqual({ kind: "unknown" });
		expect(unknown({ ...select, minSelections: 2 })).toEqual({ kind: "unknown" });
		const field = (id: string) => ({ id, label: id });
		expect(unknown({ kind: "fields", fields: ["a", "b", "c", "d", "e"].map(field) })).toEqual({ kind: "unknown" });
		expect(unknown({ kind: "fields", fields: [] })).toEqual({ kind: "unknown" });
		expect(unknown("select")).toEqual({ kind: "unknown" });
		expect(readAsk({ response: select, state: "reopened" })?.state).toBe("unknown");
	});

	it("reads a secret of which nothing more is told as one given elsewhere (#3487)", () => {
		const secret = { kind: "secret" };
		expect(readAsk({ response: secret, state: "open" })).toEqual({ response: { kind: "secretElsewhere" }, state: "open" });
		expect(readAsk({ response: { ...secret, label: "npm token" }, state: "open" })?.response).toEqual({ kind: "unknown" });
	});

	it("reads what an answer chose or filled in, and an answer in words as one without a value", () => {
		const chosen = { kind: "select", optionIds: ["o2"] };
		expect(readAnswers({ seq: 41, value: chosen })).toEqual({ seq: 41, value: chosen });
		const filled = { kind: "fields", values: [{ id: "f1", value: "Monday" }] };
		expect(readAnswers({ seq: 41, value: filled })).toEqual({ seq: 41, value: filled });
		expect(readAnswers({ seq: 41 })).toEqual({ seq: 41 });
		// A value of a form this build can't read is still not words.
		expect(readAnswers({ seq: 41, value: { kind: "secret" } })).toEqual({ seq: 41, value: { kind: "unknown" } });
		expect(readAnswers({ seq: 41, value: { kind: "select", optionIds: [1] } })).toEqual({
			seq: 41,
			value: { kind: "unknown" },
		});
		expect(readAnswers({ seq: "41" })).toBeUndefined();
	});

	it("reads whether a question asks leave and the project it was asked for (#2846)", () => {
		expect(readAsk({ response: select, state: "open", permission: true, project: "/work/dure/.git" })).toEqual({
			response: select,
			state: "open",
			permission: true,
			project: "/work/dure/.git",
		});
		// Leave only when it says so, and no project without a name.
		expect(readAsk({ state: "open", permission: "yes", project: "" })).toEqual({ state: "open" });
		expect(readAsk({ state: "open", permission: false, project: 7 })).toEqual({ state: "open" });
	});
});

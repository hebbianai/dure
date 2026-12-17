import { describe, expect, it } from "vitest";
import {
	agentResultRead,
	resultRead,
	unconfirmedReadMarks,
	withReadMarks,
	withReadThrough,
} from "./agentReadMarks";

describe("agent read marks", () => {
	it("only ever read further, and keep the object when nothing moves", () => {
		const marks = withReadThrough(undefined, "terminal-1", 3);
		expect(marks).toEqual({ "terminal-1": 3 });
		expect(withReadThrough(marks, "terminal-1", 2)).toBe(marks);
		expect(withReadThrough(marks, "terminal-1", 3)).toBe(marks);
		expect(withReadThrough(undefined, "terminal-1", 0)).toBeUndefined();
		expect(withReadThrough(marks, "terminal-1", 5)).toEqual({ "terminal-1": 5 });
		// Another count keeps its own mark beside this one.
		expect(withReadThrough(marks, "terminal-2", 1)).toEqual({
			"terminal-1": 3,
			"terminal-2": 1,
		});
	});

	it("merge a backend's report without lowering any mark", () => {
		const marks = { "terminal-1": 4, "terminal-2": 1 };
		expect(withReadMarks(marks, { "terminal-1": 2 })).toBe(marks);
		expect(withReadMarks(marks, { "terminal-1": 6, "terminal-3": 1 })).toEqual({
			"terminal-1": 6,
			"terminal-2": 1,
			"terminal-3": 1,
		});
		expect(withReadMarks(undefined, {})).toBeUndefined();
	});

	it("name what the backend has not confirmed yet", () => {
		expect(
			unconfirmedReadMarks(
				{ "terminal-1": 4, "terminal-2": 1, "terminal-3": 2 },
				{ "terminal-1": 4, "terminal-2": 2 },
			),
		).toEqual([["terminal-3", 2]]);
		expect(unconfirmedReadMarks(undefined, { "terminal-1": 1 })).toEqual([]);
		expect(unconfirmedReadMarks({ "terminal-1": 1 }, undefined)).toEqual([
			["terminal-1", 1],
		]);
	});

	it("say the newest result is read only in the count the agent counts now", () => {
		const turns = { terminalEpoch: "terminal-2", completed: 3 };
		expect(agentResultRead(turns, { "terminal-1": 9, "terminal-2": 2 })).toEqual({
			terminalEpoch: "terminal-2",
			turns: 3,
			readThrough: 2,
		});
		expect(agentResultRead(turns, undefined).readThrough).toBe(0);
		expect(resultRead(agentResultRead(turns, { "terminal-2": 3 }))).toBe(true);
		expect(resultRead(agentResultRead(turns, { "terminal-2": 2 }))).toBe(false);
		// A mark from an earlier count reads none of this count's turns.
		expect(resultRead(agentResultRead(turns, { "terminal-1": 9 }))).toBe(false);
	});

	it("say nothing without a mark, or before the count's first finished turn", () => {
		expect(resultRead(undefined)).toBeUndefined();
		expect(
			resultRead({ terminalEpoch: "terminal-3", turns: 0, readThrough: 0 }),
		).toBeUndefined();
	});
});

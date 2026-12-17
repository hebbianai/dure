import { describe, expect, it } from "vitest";
import {
	agentResultRead,
	carriedWatchedCount,
	resultRead,
	resultUnread,
	unconfirmedReadMarks,
	withCarriedReadMark,
	withReadMarks,
	withReadThrough,
} from "./agentReadMarks";

describe("agent read marks", () => {
	it("only ever read further, and keep the object when nothing moves", () => {
		const marks = withReadThrough(undefined, "terminal-1", 3);
		expect(marks).toEqual({ "terminal-1": 3 });
		expect(withReadThrough(marks, "terminal-1", 2)).toBe(marks);
		expect(withReadThrough(marks, "terminal-1", 3)).toBe(marks);
		// Turn 0 is a mark too: the count's starting result was read.
		expect(withReadThrough(undefined, "terminal-1", 0)).toEqual({ "terminal-1": 0 });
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
		expect(unconfirmedReadMarks({ "terminal-2": 0 }, { "terminal-1": 1 })).toEqual([
			["terminal-2", 0],
		]);
		expect(unconfirmedReadMarks({ "terminal-2": 0 }, { "terminal-2": 0 })).toEqual([]);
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
		expect(agentResultRead(turns, undefined)).toEqual({
			terminalEpoch: "terminal-2",
			turns: 3,
		});
		// No mark in this count: the mark says nothing.
		expect(resultRead(agentResultRead(turns, undefined))).toBeUndefined();
		expect(resultRead(agentResultRead(turns, { "terminal-2": 3 }))).toBe(true);
		expect(resultRead(agentResultRead(turns, { "terminal-2": 2 }))).toBe(false);
		// A mark from an earlier count says nothing of this count's turns.
		expect(resultRead(agentResultRead(turns, { "terminal-1": 9 }))).toBeUndefined();
	});

	it("say nothing without a mark in the agent's count", () => {
		expect(resultRead(undefined)).toBeUndefined();
		expect(resultRead({ terminalEpoch: "terminal-3", turns: 0 })).toBeUndefined();
		expect(resultRead({ terminalEpoch: "terminal-3", turns: 2 })).toBeUndefined();
		// Its starting result read: the newest one is read.
		expect(
			resultRead({ terminalEpoch: "terminal-3", turns: 0, readThrough: 0 }),
		).toBe(true);
	});

	it("carry a count read through its last turn into the new Host's start", () => {
		const read = { "terminal-1": 3 };
		const fresh = { terminalEpoch: "terminal-2", completed: 0 };
		const before = { terminalEpoch: "terminal-1", completed: 3 };
		expect(withCarriedReadMark(read, before, fresh)).toEqual({
			"terminal-1": 3,
			"terminal-2": 0,
		});
		// Its last turn unread, the new Host shows an unread result.
		expect(withCarriedReadMark({ "terminal-1": 2 }, before, fresh)).toEqual({
			"terminal-1": 2,
		});
		expect(withCarriedReadMark(undefined, before, fresh)).toBeUndefined();
		// The same count, a first reading, or a count already past its start.
		expect(withCarriedReadMark(read, before, { ...before, completed: 4 })).toBe(read);
		expect(withCarriedReadMark(read, undefined, fresh)).toBe(read);
		expect(withCarriedReadMark(read, before, { ...fresh, completed: 1 })).toBe(read);
		// A start read before carries on through the next new Host.
		expect(
			withCarriedReadMark({ "terminal-2": 0 }, fresh, {
				terminalEpoch: "terminal-3",
				completed: 0,
			}),
		).toEqual({ "terminal-2": 0, "terminal-3": 0 });
	});

	it("call a result unread past its count's mark, or one this window watched finish unmarked", () => {
		const turns = { terminalEpoch: "terminal-2", completed: 3 };
		expect(resultUnread(turns, { "terminal-2": 2 }, undefined)).toBe(true);
		expect(resultUnread(turns, { "terminal-2": 3 }, "terminal-2")).toBe(false);
		// A count nobody marked says nothing, unless this window watched it.
		expect(resultUnread(turns, { "terminal-1": 9 }, undefined)).toBe(false);
		expect(resultUnread(turns, undefined, "terminal-2")).toBe(true);
		expect(resultUnread(turns, undefined, "terminal-1")).toBe(false);
		// An unread result carried into a new count before its first turn.
		expect(resultUnread({ ...turns, completed: 0 }, undefined, "terminal-2")).toBe(true);
		expect(resultUnread(undefined, { "terminal-2": 0 }, "terminal-2")).toBe(false);
	});

	it("carry an unread result into a new Host's start, and nothing else", () => {
		const before = { terminalEpoch: "terminal-1", completed: 3 };
		const fresh = { terminalEpoch: "terminal-2", completed: 0 };
		// Unread at the end of the count before: unread in the new one.
		expect(carriedWatchedCount("terminal-1", undefined, before, fresh)).toBe("terminal-2");
		expect(carriedWatchedCount(undefined, { "terminal-1": 2 }, before, fresh)).toBe("terminal-2");
		// Read through its end, or never tracked: nothing carries.
		expect(carriedWatchedCount("terminal-1", { "terminal-1": 3 }, before, fresh)).toBe("terminal-1");
		expect(carriedWatchedCount(undefined, undefined, before, fresh)).toBeUndefined();
		// The same count, or a count already past its start.
		expect(carriedWatchedCount("terminal-1", undefined, before, { ...before, completed: 4 })).toBe(
			"terminal-1",
		);
		expect(carriedWatchedCount("terminal-1", undefined, before, { ...fresh, completed: 1 })).toBe(
			"terminal-1",
		);
	});
});

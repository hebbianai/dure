import { describe, expect, it } from "vitest";
import { logChange } from "./chatFrame";

describe("logChange", () => {
	it("keeps every row when nothing changed", () => {
		expect(logChange(["a", "b"], ["a", "b"])).toEqual({ dropped: 0, kept: 2 });
	});

	it("keeps every row and adds the appended ones", () => {
		expect(logChange(["a", "b"], ["a", "b", "c", "d"])).toEqual({
			dropped: 0,
			kept: 2,
		});
	});

	it("drops the oldest rows a full window lets go and keeps the rest", () => {
		expect(logChange(["a", "b", "c", "d"], ["c", "d", "e", "f"])).toEqual({
			dropped: 2,
			kept: 2,
		});
	});

	it("draws a changed last row again alone", () => {
		expect(
			logChange(["a", "b", "tool running"], ["a", "b", "tool done"]),
		).toEqual({
			dropped: 0,
			kept: 2,
		});
	});

	it("keeps the longest run when messages repeat", () => {
		expect(logChange(["ok", "ok", "b"], ["ok", "b", "c"])).toEqual({
			dropped: 1,
			kept: 2,
		});
	});

	it("keeps nothing from another conversation, an empty log or an emptied one", () => {
		expect(logChange(["a", "b"], ["x", "y"])).toBeUndefined();
		expect(logChange([], ["a"])).toBeUndefined();
		expect(logChange(["a"], [])).toBeUndefined();
	});
});

import { describe, expect, it } from "vitest";
import {
	NONE_OPEN,
	roomFor,
	OPEN_MIN_WIDTH_PX,
	hasRoomBeside,
	type OpenConversations,
	opensElsewhere,
	withClosed,
	withOpenedBeside,
	withReplaced,
	withShown,
} from "./openConversations";

const of = (selected: string | null, ...columns: string[]): OpenConversations => ({ columns, selected });

describe("the conversations open side by side (#2651)", () => {
	it("shows a clicked row in the selected one's place", () => {
		expect(withShown(NONE_OPEN, "a")).toEqual(of("a", "a"));
		expect(withShown(of("a", "a"), "b")).toEqual(of("b", "b"));
		expect(withShown(of("b", "a", "b", "c"), "d")).toEqual(of("d", "a", "d", "c"));
	});

	it("selects a clicked row that is open already where it stands", () => {
		expect(withShown(of("a", "a", "b", "c"), "c")).toEqual(of("c", "a", "b", "c"));
		const same = of("a", "a", "b");
		expect(withShown(same, "a")).toBe(same);
	});

	it("opens one beside the others at the right end, and selects it", () => {
		expect(withOpenedBeside(of("a", "a"), "b")).toEqual(of("b", "a", "b"));
		expect(withOpenedBeside(of("a", "a", "b"), "c")).toEqual(of("c", "a", "b", "c"));
	});

	it("opens one between two open ones", () => {
		expect(withOpenedBeside(of("a", "a", "b"), "c", 1)).toEqual(of("c", "a", "c", "b"));
		expect(withOpenedBeside(of("a", "a", "b"), "c", 0)).toEqual(of("c", "c", "a", "b"));
		expect(withOpenedBeside(of("a", "a", "b"), "c", 9)).toEqual(of("c", "a", "b", "c"));
	});

	it("shows one in another's column, unless that closed meanwhile (#4172)", () => {
		expect(withReplaced(of("a", "a", "b"), "a", "c")).toEqual(of("c", "c", "b"));
		expect(withReplaced(of("b", "a", "b"), "a", "c")).toEqual(of("b", "c", "b"));
		expect(withReplaced(of("a", "a", "b"), "a", "b")).toEqual(of("b", "a", "b"));
		const closed = of("b", "b");
		expect(withReplaced(closed, "a", "c")).toBe(closed);
	});

	it("moves one that is open already, and never opens it twice", () => {
		expect(withOpenedBeside(of("b", "a", "b", "c"), "a")).toEqual(of("a", "b", "c", "a"));
		expect(withOpenedBeside(of("b", "a", "b", "c"), "c", 0)).toEqual(of("c", "c", "a", "b"));
		// Before the third from the first place is between the other two.
		expect(withOpenedBeside(of("b", "a", "b", "c"), "a", 2)).toEqual(of("a", "b", "a", "c"));
	});

	it("says where a drop would change nothing", () => {
		const state = of("a", "a", "b", "c");
		expect(opensElsewhere(state, "b", 1)).toBe(false);
		expect(opensElsewhere(state, "b", 2)).toBe(false);
		expect(opensElsewhere(state, "b", 0)).toBe(true);
		expect(opensElsewhere(state, "b", 3)).toBe(true);
		expect(opensElsewhere(state, "d", 1)).toBe(true);
	});

	it("has room for one more while each keeps its least width, and always for a move", () => {
		const two = of("a", "a", "b");
		expect(hasRoomBeside(two, "c", roomFor(3 * OPEN_MIN_WIDTH_PX))).toBe(true);
		expect(hasRoomBeside(two, "c", roomFor(3 * OPEN_MIN_WIDTH_PX - 1))).toBe(false);
		expect(hasRoomBeside(two, "b", 1)).toBe(true);
		// One always shows, however narrow the window.
		expect(roomFor(0)).toBe(1);
		expect(hasRoomBeside(NONE_OPEN, "a", roomFor(0))).toBe(true);
	});

	it("selects the one beside a closed one", () => {
		expect(withClosed(of("b", "a", "b", "c"), "b")).toEqual(of("c", "a", "c"));
		expect(withClosed(of("c", "a", "b", "c"), "c")).toEqual(of("b", "a", "b"));
		expect(withClosed(of("a", "a", "b", "c"), "b")).toEqual(of("a", "a", "c"));
		expect(withClosed(of("a", "a"), "a")).toEqual(NONE_OPEN);
	});

	it("leaves the rest as it is when one that isn't open is closed", () => {
		const state = of("a", "a", "b");
		expect(withClosed(state, "x")).toBe(state);
	});
});

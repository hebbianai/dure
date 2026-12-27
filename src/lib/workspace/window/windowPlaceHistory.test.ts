import { describe, expect, it } from "vitest";
import { type WindowPlace, WindowPlaceHistory } from "./windowPlaceHistory";

const a: WindowPlace = { kind: "work", key: "a" };
const b: WindowPlace = { kind: "work", key: "b" };
const fresh: WindowPlace = { kind: "new" };
const desk: WindowPlace = {
	kind: "space",
	space: "desk",
	pane: "notes",
	tab: "spaces",
};
const project: WindowPlace = {
	kind: "space",
	space: "project",
	pane: "readme",
	tab: "spaces",
};
const exists = () => true;

describe("window visit history", () => {
	it("replays Work, New and project panes in visit order in both directions", () => {
		const history = new WindowPlaceHistory();
		for (const place of [a, b, fresh, desk, project]) history.visit(place);
		for (const place of [desk, fresh, b, a])
			expect(history.move("back", exists)).toEqual(place);
		expect(history.canMove("back", exists)).toBe(false);
		for (const place of [b, fresh, desk, project])
			expect(history.move("forward", exists)).toEqual(place);
		expect(history.canMove("forward", exists)).toBe(false);
	});

	it("does not turn messages, list reordering or an identical selection into visits", () => {
		const history = new WindowPlaceHistory();
		history.visit(a);
		history.visit(b);
		history.visit({ ...b });
		expect(history.move("back", exists)).toEqual(a);
		history.visit({ ...a });
		expect(history.move("forward", exists)).toEqual(b);
	});

	it("skips deleted places and duplicate current places when a close selects a previous pane", () => {
		const history = new WindowPlaceHistory();
		for (const place of [a, desk, project, desk]) history.visit(place);
		const available = (place: WindowPlace) => place !== project;
		expect(history.canMove("back", available)).toBe(true);
		expect(history.move("back", available)).toEqual(a);
		expect(history.canMove("back", available)).toBe(false);
		expect(history.move("forward", available)).toEqual(desk);
		expect(history.canMove("forward", available)).toBe(false);
	});

	it("drops the forward branch only after a different place is visited", () => {
		const history = new WindowPlaceHistory();
		for (const place of [a, b, fresh]) history.visit(place);
		history.move("back", exists);
		history.visit(desk);
		expect(history.move("forward", exists)).toBeUndefined();
		expect(history.move("back", exists)).toEqual(b);
	});

	it("fills a cold Space's pane without adding another stop", () => {
		const history = new WindowPlaceHistory();
		history.visit(a);
		history.visit({ ...desk, pane: undefined });
		history.visit(desk);
		expect(history.move("back", exists)).toEqual(a);
		expect(history.move("forward", exists)).toEqual(desk);
	});

	it("keeps windows independent and bounds old visits", () => {
		const one = new WindowPlaceHistory();
		const two = new WindowPlaceHistory();
		two.visit(a);
		for (let i = 0; i < 110; i++) one.visit({ kind: "work", key: String(i) });
		let count = 0;
		while (one.move("back", exists)) count++;
		expect(count).toBe(100);
		expect(two.canMove("back", exists)).toBe(false);
		expect(two.current).toEqual(a);
	});
});

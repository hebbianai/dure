import { describe, expect, it } from "vitest";
import {
	type DockedTerminalLift,
	layOutDockedTerminal,
	scrollDockedTerminal,
} from "@/lib/terminal/geometry/dockedTerminalLift";

const start: DockedTerminalLift = { lift: 0, following: true };

describe("a terminal above a docked message", () => {
	it("raises a full screen so that its last line stays in view", () => {
		expect(layOutDockedTerminal(start, 640, 600)).toEqual({
			lift: 40,
			following: true,
		});
	});

	it("leaves short output where it is", () => {
		expect(layOutDockedTerminal(start, 54, 259)).toEqual(start);
		expect(scrollDockedTerminal(start, 54, 54, 259)).toBeUndefined();
	});

	it("follows new output and a smaller pane until a person scrolls up", () => {
		const docked = layOutDockedTerminal(start, 640, 600);
		expect(layOutDockedTerminal(docked, 640, 200).lift).toBe(440);
		const up = scrollDockedTerminal(docked, -30, 640, 600);
		expect(up).toEqual({ lift: 10, following: false });
		expect(layOutDockedTerminal(up as DockedTerminalLift, 700, 600)).toEqual(up);
		const back = scrollDockedTerminal(up as DockedTerminalLift, 500, 700, 600);
		expect(back).toEqual({ lift: 100, following: true });
		expect(layOutDockedTerminal(back as DockedTerminalLift, 720, 600).lift).toBe(120);
	});

	it("gives a wheel turn to the terminal once all of the grid was shown", () => {
		const docked = layOutDockedTerminal(start, 640, 600);
		const top = scrollDockedTerminal(docked, -54, 640, 600);
		expect(top).toEqual({ lift: 0, following: false });
		expect(
			scrollDockedTerminal(top as DockedTerminalLift, -54, 640, 600),
		).toBeUndefined();
		expect(scrollDockedTerminal(docked, 54, 640, 600)).toBeUndefined();
	});

	it("never stays above what is left when the pane grows", () => {
		const up = { lift: 300, following: false };
		expect(layOutDockedTerminal(up, 640, 600)).toEqual({
			lift: 40,
			following: true,
		});
	});
});

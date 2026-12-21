import { describe, expect, it } from "vitest";
import {
	backgroundWorkHiddenCount,
	backgroundWorkShown,
	backgroundWorkStanding,
	backgroundWorkTally,
	formatBackgroundWorkElapsed,
} from "@/lib/agents/backgroundWorkRows";

const NOW = 1_793_600_000_000;
const MINUTE = 60_000;
const counts = (shells: number, subagents = 0) => ({
	subagents,
	workflows: 0,
	shells,
	monitors: 0,
});

describe("backgroundWorkShown", () => {
	it("shows what runs, then what ended beside it", () => {
		expect(backgroundWorkShown({ items: ["a", "b"], ended: ["c"] })).toEqual([
			"a",
			"b",
			"c",
		]);
		expect(backgroundWorkShown({ items: ["a"] })).toEqual(["a"]);
	});

	it("shows nothing while nothing runs, whatever ended", () => {
		expect(backgroundWorkShown({ items: [], ended: ["c"] })).toEqual([]);
	});
});

describe("backgroundWorkStanding", () => {
	it("counts an ended item's time from its end, whatever it last did", () => {
		expect(
			backgroundWorkStanding({
				startedUnixMs: NOW - 9 * MINUTE,
				lastActivityUnixMs: NOW - 5 * MINUTE,
				end: { outcome: "failed", endedUnixMs: NOW - 3 * MINUTE },
			}),
		).toEqual({ status: "failed", atUnixMs: NOW - 3 * MINUTE });
	});

	it("counts a running item's time from its last activity, or not at all", () => {
		expect(
			backgroundWorkStanding({
				startedUnixMs: NOW - 9 * MINUTE,
				lastActivityUnixMs: NOW - MINUTE,
			}),
		).toEqual({ status: "running", atUnixMs: NOW - MINUTE });
		// A shell records nothing while it runs: its time is how long it ran.
		expect(backgroundWorkStanding({ startedUnixMs: NOW })).toEqual({
			status: "running",
			atUnixMs: undefined,
		});
	});
});

describe("backgroundWorkTally", () => {
	it("counts everything running, then how the shown rows ended, most telling first", () => {
		expect(
			backgroundWorkTally(counts(5, 2), [
				"running",
				"completed",
				"failed",
				"completed",
				"stopped",
			]),
		).toEqual([
			{ status: "running", n: 7 },
			{ status: "failed", n: 1 },
			{ status: "stopped", n: 1 },
			{ status: "completed", n: 2 },
		]);
	});

	it("leaves out a way nothing ended", () => {
		expect(backgroundWorkTally(counts(1), ["running"])).toEqual([
			{ status: "running", n: 1 },
		]);
	});
});

describe("backgroundWorkHiddenCount", () => {
	it("counts the running items a truncated list left out", () => {
		expect(backgroundWorkHiddenCount(counts(70), 64)).toBe(6);
		expect(backgroundWorkHiddenCount(counts(2), 2)).toBe(0);
	});
});

describe("formatBackgroundWorkElapsed", () => {
	it("reads seconds, minutes, then hours and minutes", () => {
		expect(formatBackgroundWorkElapsed(-5, "en")).toBe("0 sec");
		expect(formatBackgroundWorkElapsed(45_000, "en")).toBe("45 sec");
		expect(formatBackgroundWorkElapsed(9 * MINUTE, "en")).toBe("9 min");
		expect(formatBackgroundWorkElapsed(65 * MINUTE, "en")).toBe("1 hr 5 min");
		expect(formatBackgroundWorkElapsed(60 * MINUTE, "en")).toBe("1 hr");
	});

	it("says them in the language asked for", () => {
		expect(formatBackgroundWorkElapsed(45_000, "ko")).toBe("45초");
		expect(formatBackgroundWorkElapsed(9 * MINUTE, "ko")).toBe("9분");
		expect(formatBackgroundWorkElapsed(65 * MINUTE, "ko")).toBe("1시간 5분");
	});
});

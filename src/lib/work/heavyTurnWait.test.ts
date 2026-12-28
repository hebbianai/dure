import { describe, expect, it } from "vitest";
import {
	formatHeavyTurnWait,
	HEAVY_TURN_PROGRAM_MAX_BYTES,
	normalizeHeavyTurnLimit,
	parseHeavyTurnWait,
	sameHeavyTurnWait,
} from "./heavyTurnWait";

describe("parseHeavyTurnWait", () => {
	it("accepts valid wait summaries and strips unsafe program strings", () => {
		expect(
			parseHeavyTurnWait({ program: "cargo", ahead: 2, sinceMs: 1_700_000_000_000 }),
		).toEqual({ program: "cargo", ahead: 2, sinceMs: 1_700_000_000_000 });
		expect(
			parseHeavyTurnWait({ program: "SECRET=1", ahead: 1, sinceMs: 1_700_000_000_000 }),
		).toEqual({ ahead: 1, sinceMs: 1_700_000_000_000 });
		expect(
			parseHeavyTurnWait({ program: "/usr/bin/cargo", ahead: 1, sinceMs: 1_700_000_000_000 }),
		).toEqual({ ahead: 1, sinceMs: 1_700_000_000_000 });
		expect(
			parseHeavyTurnWait({
				program: "a".repeat(HEAVY_TURN_PROGRAM_MAX_BYTES + 1),
				ahead: 1,
				sinceMs: 1_700_000_000_000,
			}),
		).toEqual({ ahead: 1, sinceMs: 1_700_000_000_000 });
		expect(
			parseHeavyTurnWait({
				program: "cargo\u202Egpj.exe",
				ahead: 1,
				sinceMs: 1_700_000_000_000,
			}),
		).toEqual({ ahead: 1, sinceMs: 1_700_000_000_000 });
		expect(
			parseHeavyTurnWait({
				program: "car\u200Bgo",
				ahead: 1,
				sinceMs: 1_700_000_000_000,
			}),
		).toEqual({ ahead: 1, sinceMs: 1_700_000_000_000 });
	});

	it("drops malformed counts or timestamps without throwing", () => {
		expect(parseHeavyTurnWait(null)).toBeUndefined();
		expect(parseHeavyTurnWait({ ahead: 0, sinceMs: 1_700_000_000_000 })).toBeUndefined();
		expect(parseHeavyTurnWait({ ahead: 1, sinceMs: 0 })).toBeUndefined();
		expect(parseHeavyTurnWait({ ahead: 1, sinceMs: 9_000_000_000_000_000 })).toBeUndefined();
	});
});

describe("formatHeavyTurnWait", () => {
	const labels = {
		one: () => "Waits for 1 other heavy command",
		other: (count: number) => `Waits for ${count} other heavy commands`,
		elapsed: (time: string) => `, ${time} so far`,
	};

	it("formats singular, plural, no-break elapsed time, and optional program name", () => {
		expect(
			formatHeavyTurnWait({ ahead: 1, sinceMs: 1_000, program: "cargo" }, "2 min", labels),
		).toBe("Waits for 1 other heavy command, 2\u00A0min so far · cargo");
		expect(
			formatHeavyTurnWait({ ahead: 3, sinceMs: 1_000, program: "pnpm" }, "", labels),
		).toBe("Waits for 3 other heavy commands · pnpm");
		expect(
			formatHeavyTurnWait({ ahead: 1, sinceMs: 1_000 }, "1 hr 5 min", labels),
		).toBe("Waits for 1 other heavy command, 1\u00A0hr 5\u00A0min so far");
	});
});

describe("sameHeavyTurnWait and normalizeHeavyTurnLimit", () => {
	it("compares wait values structurally and clamps limits into 1..=64", () => {
		expect(
			sameHeavyTurnWait(
				{ ahead: 1, sinceMs: 100, program: "cargo" },
				{ ahead: 1, sinceMs: 100, program: "cargo" },
			),
		).toBe(true);
		expect(
			sameHeavyTurnWait(
				{ ahead: 1, sinceMs: 100, program: "cargo" },
				{ ahead: 2, sinceMs: 100, program: "cargo" },
			),
		).toBe(false);
		expect(normalizeHeavyTurnLimit("0", 3)).toBe(1);
		expect(normalizeHeavyTurnLimit("99", 3)).toBe(64);
		expect(normalizeHeavyTurnLimit("4", 2)).toBe(4);
		expect(normalizeHeavyTurnLimit("", 2)).toBe(2);
	});
});

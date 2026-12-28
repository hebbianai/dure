import { describe, expect, it } from "vitest";
import {
	formatHeavyTurnWait,
	HEAVY_TURN_PROGRAM_MAX_BYTES,
	heavyTurnProgramName,
	normalizeHeavyTurnLimit,
	parseHeavyTurnWait,
	sameHeavyTurnWait,
} from "./heavyTurnWait";

describe("heavyTurnProgramName", () => {
	it("extracts only the safe executable basename and drops arguments and paths", () => {
		expect(heavyTurnProgramName("cargo test --token=supersecret")).toBe("cargo");
		expect(heavyTurnProgramName("/Users/dev/.cargo/bin/cargo build --release")).toBe("cargo");
		expect(heavyTurnProgramName("C:\\tools\\nodejs\\node.exe script.mjs")).toBe("node.exe");
		expect(heavyTurnProgramName("'/opt/my tools/pytest' -k secret")).toBe("pytest");
		expect(heavyTurnProgramName("'/opt/o'\\''clock/cargo' test")).toBe("cargo");
		expect(heavyTurnProgramName('"C:\\Program Files\\Rust\\cargo.exe" test')).toBe("cargo.exe");
		expect(heavyTurnProgramName("env API_TOKEN=secret node app.js")).toBe("env");
	});

	it("rejects assignments, traversal names, unterminated quotes, and oversized names", () => {
		expect(heavyTurnProgramName("API_TOKEN=secret cargo test")).toBeUndefined();
		expect(heavyTurnProgramName("..")).toBeUndefined();
		expect(heavyTurnProgramName(".")).toBeUndefined();
		expect(heavyTurnProgramName("   ")).toBeUndefined();
		expect(heavyTurnProgramName("'unterminated")).toBeUndefined();
		expect(heavyTurnProgramName("a".repeat(HEAVY_TURN_PROGRAM_MAX_BYTES + 1))).toBeUndefined();
	});
});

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
	};

	it("formats singular, plural, elapsed time, and optional program name", () => {
		expect(
			formatHeavyTurnWait({ ahead: 1, sinceMs: 1_000, program: "cargo" }, "2 min", labels),
		).toBe("Waits for 1 other heavy command (2 min) · cargo");
		expect(
			formatHeavyTurnWait({ ahead: 3, sinceMs: 1_000, program: "pnpm" }, "", labels),
		).toBe("Waits for 3 other heavy commands · pnpm");
		expect(
			formatHeavyTurnWait({ ahead: 1, sinceMs: 1_000 }, "5 min", labels),
		).toBe("Waits for 1 other heavy command (5 min)");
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

import { describe, expect, it } from "vitest";
import {
	compareVersions,
	extractVersion,
	isNewerVersion,
} from "@/lib/updates/version";

describe("extractVersion", () => {
	it("extracts from claude --version output", () => {
		expect(extractVersion("2.1.252 (Claude Code)")).toEqual({
			raw: "2.1.252",
			segments: [2, 1, 252],
		});
	});
	it("extracts from codex --version output", () => {
		expect(extractVersion("codex-cli 0.151.0")).toEqual({
			raw: "0.151.0",
			segments: [0, 151, 0],
		});
	});
	it("extracts a bare registry version", () => {
		expect(extractVersion("0.152.1")?.segments).toEqual([0, 152, 1]);
	});
	it("returns null for unparsable or empty input", () => {
		expect(extractVersion("not a version")).toBeNull();
		expect(extractVersion(undefined)).toBeNull();
		expect(extractVersion(null)).toBeNull();
		expect(extractVersion("")).toBeNull();
	});
});

describe("compareVersions", () => {
	const v = (input: string) => {
		const parsed = extractVersion(input);
		if (!parsed) throw new Error(`fixture must parse: ${input}`);
		return parsed;
	};
	it("orders numerically, not lexicographically", () => {
		expect(compareVersions(v("2.1.252"), v("2.1.258"))).toBeLessThan(0);
		expect(compareVersions(v("10.0.0"), v("9.9.9"))).toBeGreaterThan(0);
	});
	it("treats missing segments as zero", () => {
		expect(compareVersions(v("1.2"), v("1.2.0"))).toBe(0);
		expect(compareVersions(v("1.2"), v("1.2.1"))).toBeLessThan(0);
	});
	it("returns zero for equal versions", () => {
		expect(compareVersions(v("0.151.0"), v("0.151.0"))).toBe(0);
	});
});

describe("isNewerVersion", () => {
	it("is true only for a strictly later release", () => {
		expect(isNewerVersion("0.2.76", "0.2.75")).toBe(true);
		expect(isNewerVersion("0.10.0", "0.9.99")).toBe(true);
		expect(isNewerVersion("0.2.75", "0.2.75")).toBe(false);
		expect(isNewerVersion("0.2.74", "0.2.75")).toBe(false);
	});
	it("never signals an update for unparsable input", () => {
		expect(isNewerVersion("latest", "0.2.75")).toBe(false);
		expect(isNewerVersion("0.2.76", undefined)).toBe(false);
	});
});

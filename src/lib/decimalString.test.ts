import { describe, expect, it } from "vitest";
import {
	compareDecimalStrings,
	isCanonicalDecimalString,
	isDecimalU64,
	isImmediateCanonicalDecimalSuccessor,
} from "@/lib/decimalString";

const U64_MAX = "18446744073709551615";
const NOT_DECIMAL = [
	"",
	"01",
	"00",
	"-1",
	"+1",
	" 1",
	"1 ",
	"1.0",
	"1e3",
	"0x1",
	"١",
	1,
	1n,
	null,
	undefined,
];

describe("isCanonicalDecimalString", () => {
	it.each(["0", "1", "10", U64_MAX, "18446744073709551616", "9".repeat(64)])(
		"accepts %s, with no upper bound",
		(value) => {
			expect(isCanonicalDecimalString(value)).toBe(true);
		},
	);

	it.each(NOT_DECIMAL)("rejects %o", (value) => {
		expect(isCanonicalDecimalString(value)).toBe(false);
		expect(isCanonicalDecimalString(value, { nonZero: true })).toBe(false);
	});

	it("refuses only zero when nonZero is set", () => {
		expect(isCanonicalDecimalString("0", { nonZero: true })).toBe(false);
		expect(isCanonicalDecimalString("1", { nonZero: true })).toBe(true);
		expect(isCanonicalDecimalString("10", { nonZero: true })).toBe(true);
	});
});

describe("isDecimalU64", () => {
	it.each(["0", "1", "4294967296", "9007199254740993", U64_MAX])(
		"accepts %s",
		(value) => {
			expect(isDecimalU64(value)).toBe(true);
		},
	);

	it.each([
		"18446744073709551616",
		"99999999999999999999",
		"100000000000000000000",
		...NOT_DECIMAL,
	])("rejects %o", (value) => {
		expect(isDecimalU64(value)).toBe(false);
		expect(isDecimalU64(value, { nonZero: true })).toBe(false);
	});

	it("rejects a very long decimal by its length", () => {
		expect(isDecimalU64("9".repeat(100_000))).toBe(false);
	});

	it("refuses only zero when nonZero is set", () => {
		expect(isDecimalU64("0", { nonZero: true })).toBe(false);
		expect(isDecimalU64("1", { nonZero: true })).toBe(true);
		expect(isDecimalU64(U64_MAX, { nonZero: true })).toBe(true);
	});
});

describe("isImmediateCanonicalDecimalSuccessor", () => {
	it.each([
		["1", "0"],
		["10", "9"],
		["1000", "999"],
		["18446744073709551616", "18446744073709551615"],
	])("accepts %s immediately after %s", (value, previous) => {
		expect(isImmediateCanonicalDecimalSuccessor(value, previous)).toBe(true);
	});

	it.each([
		["0", "0"],
		["12", "10"],
		["9", "10"],
		["01", "0"],
		["1", "00"],
		["x", "1"],
		[undefined, "1"],
	])("rejects %s after %s", (value, previous) => {
		expect(isImmediateCanonicalDecimalSuccessor(value, previous)).toBe(false);
	});
});

describe("compareDecimalStrings", () => {
	it("선행 0을 정규화해 비교한다 — canonical 보장이 없는 id/seq용", () => {
		expect(compareDecimalStrings("007", "8")).toBeLessThan(0);
		expect(compareDecimalStrings("010", "9")).toBeGreaterThan(0);
		expect(compareDecimalStrings("000", "0")).toBe(0);
		expect(compareDecimalStrings("123456789012345678901", "123456789012345678902")).toBeLessThan(0);
	});
});

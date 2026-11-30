import { describe, expect, it } from "vitest";
import {
	asNonEmptyString,
	asRecord,
	boundedNonEmptyString,
	errorMessage,
	hasOnlyKeys,
	isRecord,
	nonBlankString,
	nonEmptyString,
	nonNegativeInteger,
	positiveInteger,
	safeOpaqueId,
} from "./payloadGuards";

describe("payloadGuards", () => {
	it("asRecord accepts plain objects only", () => {
		expect(asRecord({ a: 1 })).toEqual({ a: 1 });
		expect(asRecord([])).toBeUndefined();
		expect(asRecord(null)).toBeUndefined();
		expect(asRecord("x")).toBeUndefined();
	});

	it("isRecord mirrors asRecord as a predicate", () => {
		expect(isRecord({})).toBe(true);
		expect(isRecord([])).toBe(false);
		expect(isRecord(null)).toBe(false);
	});

	it("nonEmptyString refuses empty and non-strings", () => {
		expect(nonEmptyString("a")).toBe(true);
		expect(nonEmptyString(" ")).toBe(true);
		expect(nonEmptyString("")).toBe(false);
		expect(nonEmptyString(1)).toBe(false);
	});

	it("asNonEmptyString returns the string or undefined", () => {
		expect(asNonEmptyString("a")).toBe("a");
		expect(asNonEmptyString(" ")).toBe(" ");
		expect(asNonEmptyString("")).toBeUndefined();
		expect(asNonEmptyString(1)).toBeUndefined();
		expect(asNonEmptyString(undefined)).toBeUndefined();
	});

	it("boundedNonEmptyString counts UTF-16 code units up to the maximum", () => {
		expect(boundedNonEmptyString("a".repeat(256), 256)).toBe(true);
		expect(boundedNonEmptyString("a".repeat(257), 256)).toBe(false);
		expect(boundedNonEmptyString("\u{1F600}", 2)).toBe(true);
		expect(boundedNonEmptyString("\u{1F600}", 1)).toBe(false);
		expect(boundedNonEmptyString("", 256)).toBe(false);
		expect(boundedNonEmptyString(1, 256)).toBe(false);
	});

	it("nonBlankString needs a non-whitespace character", () => {
		expect(nonBlankString("a")).toBe(true);
		expect(nonBlankString(" a ")).toBe(true);
		expect(nonBlankString("")).toBe(false);
		expect(nonBlankString(" \t\n")).toBe(false);
		expect(nonBlankString(1)).toBe(false);
	});

	it.each([
		"a",
		"session-1",
		"A.b_c:d+e-f",
		"0",
		"x".repeat(256),
	])("safeOpaqueId accepts %o", (value) => {
		expect(safeOpaqueId(value)).toBe(true);
	});

	it.each([
		"",
		"x".repeat(257),
		"a b",
		"a/b",
		"a\nb",
		"é",
		"a\u0000",
		1,
		null,
		undefined,
	])("safeOpaqueId rejects %o", (value) => {
		expect(safeOpaqueId(value)).toBe(false);
	});

	it("hasOnlyKeys is a subset check — missing keys pass, extras fail", () => {
		expect(hasOnlyKeys({ a: 1 }, ["a", "b"])).toBe(true);
		expect(hasOnlyKeys({}, ["a"])).toBe(true);
		expect(hasOnlyKeys({ c: 1 }, ["a", "b"])).toBe(false);
	});

	it("integer guards pin zero and float boundaries", () => {
		expect(positiveInteger(1)).toBe(true);
		expect(positiveInteger(0)).toBe(false);
		expect(positiveInteger(1.5)).toBe(false);
		expect(nonNegativeInteger(0)).toBe(true);
		expect(nonNegativeInteger(-1)).toBe(false);
	});

	it("errorMessage unwraps Error and stringifies the rest", () => {
		expect(errorMessage(new Error("boom"))).toBe("boom");
		expect(errorMessage("raw")).toBe("raw");
	});
});

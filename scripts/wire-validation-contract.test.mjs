import { describe, expect, it } from "vitest";
import {
  isDureBackendProfileIdV1,
  isDureSlugV1,
} from "../cli/lib/contracts/protocol-identity.mjs";
import {
  boundedText,
  exactKeys,
  exactKeysWithOptional,
  record,
} from "../cli/lib/contracts/wire-validation.mjs";

describe("wire validation primitives", () => {
  it("accepts only JSON objects as records", () => {
    expect(record({})).toBe(true);
    for (const value of [null, undefined, [], "x", 1, true]) expect(record(value)).toBe(false);
  });

  it("requires exactly the listed keys, from an array or a Set", () => {
    for (const keys of [["a", "b"], new Set(["a", "b"])]) {
      expect(exactKeys({ a: 1, b: 2 }, keys)).toBe(true);
      expect(exactKeys({ b: 2, a: 1 }, keys)).toBe(true);
      expect(exactKeys({ a: 1 }, keys)).toBe(false);
      expect(exactKeys({ a: 1, b: 2, c: 3 }, keys)).toBe(false);
      expect(exactKeys([1, 2], keys)).toBe(false);
      expect(exactKeys(null, keys)).toBe(false);
    }
  });

  it("tolerates listed optional keys and nothing else", () => {
    expect(exactKeysWithOptional({ a: 1 }, ["a"], ["detail"])).toBe(true);
    expect(exactKeysWithOptional({ a: 1, detail: "x" }, ["a"], ["detail"])).toBe(true);
    expect(exactKeysWithOptional({ a: 1, other: "x" }, ["a"], ["detail"])).toBe(false);
    expect(exactKeysWithOptional({ detail: "x" }, ["a"], ["detail"])).toBe(false);
    expect(exactKeysWithOptional(null, ["a"], ["detail"])).toBe(false);
  });
});

describe("boundedText", () => {
  it("refuses empty and non-string values", () => {
    for (const value of ["", null, undefined, 7, ["x"]]) expect(boundedText(value, 16)).toBe(false);
  });

  it("measures UTF-8 bytes by default and UTF-16 code units on request", () => {
    expect(boundedText("éé", 4)).toBe(true);
    expect(boundedText("ééé", 4)).toBe(false);
    expect(boundedText("ééé", 4, { unit: "utf16" })).toBe(true);
    expect(boundedText("\u{1F600}", 2, { unit: "utf16" })).toBe(true);
    expect(boundedText("\u{1F600}x", 2, { unit: "utf16" })).toBe(false);
  });

  it("refuses an unknown unit instead of guessing one", () => {
    expect(() => boundedText("x", 1, { unit: "bytes" })).toThrow(TypeError);
  });

  it.each([
    // [text, default, multiline, rejectC1, multiline + rejectC1]
    ["plain text", true, true, true, true],
    ["a\u0000b", false, false, false, false],
    ["a\u001fb", false, false, false, false],
    ["a\u007fb", false, false, false, false],
    ["a\nb", false, true, false, true],
    ["a\tb", false, true, false, true],
    ["a\rb", false, false, false, false],
    ["a\u0085b", true, true, false, false],
    ["a\u009fb", true, true, false, false],
    ["a b", true, true, true, true],
    ["a b", true, true, true, true],
  ])("decides %j the way each call-site rule did", (text, plain, multiline, c1, both) => {
    expect(boundedText(text, 64)).toBe(plain);
    expect(boundedText(text, 64, { multiline: true })).toBe(multiline);
    expect(boundedText(text, 64, { rejectC1: true })).toBe(c1);
    expect(boundedText(text, 64, { multiline: true, rejectC1: true })).toBe(both);
  });
});

describe("slug identities", () => {
  it("accepts lower-case names that start and end with a letter or digit", () => {
    for (const name of ["a", "dure", "codex-1", "team.primary", "a_b", "x".repeat(64)]) {
      expect(isDureSlugV1(name)).toBe(true);
      expect(isDureBackendProfileIdV1(name)).toBe(true);
    }
  });

  it("refuses other names and non-strings", () => {
    for (const name of ["", "Dure", "-a", "a-", "a b", "a/b", "x".repeat(65), null, 7]) {
      expect(isDureSlugV1(name)).toBe(false);
      expect(isDureBackendProfileIdV1(name)).toBe(false);
    }
  });
});

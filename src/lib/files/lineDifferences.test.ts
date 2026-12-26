import { expect, it } from "vitest";
import { lineDifferences } from "@/lib/files/lineDifferences";

it("names the lines each text has alone, in order", () => {
	expect(lineDifferences("a\nb\nc\nd", "new\na\nb\nchanged\nd")).toEqual({ one: [3], other: [1, 4] });
	expect(lineDifferences("a\nb", "b\na")).toEqual({ one: [1], other: [2] });
});

it("finds nothing where only the line endings differ", () => {
	expect(lineDifferences("a\r\nb\r\n", "a\nb\n")).toEqual({ one: [], other: [] });
});

it("counts every line of a file that is empty now", () => {
	expect(lineDifferences("", "a\nb\n")).toEqual({ one: [], other: [1, 2] });
});

it("counts all lines between the first and the last difference of very long texts", () => {
	const lines = (name: string) => ["same", ...Array.from({ length: 3_000 }, (_, at) => `${name} ${at}`), "same"].join("\n");
	const { one, other } = lineDifferences(lines("one"), lines("other"));
	expect([one.length, one[0], one[one.length - 1], other.length]).toEqual([3_000, 2, 3_001, 3_000]);
});

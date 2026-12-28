import { describe, expect, it } from "vitest";
import { hostNameParts } from "@/lib/ssh/hostNameParts";
import { splitAfter } from "@/lib/ui/splitAfter";

function* texts() {
	yield* [
		"", "plain", "/", "//", "/a//b/", ":_.", ".a:b__c.", " ", "  a  b ",
		".a.b", "a..b.c.", "a.b..c", "a.b.c d.e.f", "a.b.\tc", "a.b.\u00a0c",
		"/\n:\r\n_\u2028.\u2029/", "𐐀/🚀.𐐀.中", "e\u0301:_🚀/", "\ud800/\udc00",
	];
	const alphabet = Array.from("abc/.:_ .-\t\n\r\u2028\u2029\u00a0𐐀🚀中");
	let seed = 4964;
	const pick = (size: number) => {
		seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
		return Math.floor((seed / 2 ** 32) * size);
	};
	for (let i = 0; i < 4096; i++) {
		yield Array.from({ length: pick(80) }, () => alphabet[pick(alphabet.length)]).join("");
	}
}

describe("line breaks on older WebKit", () => {
	it.each([
		["codes", (text: string) => splitAfter(text, ":_."), /(?<=[:_.])/],
		["commands and branches", (text: string) => splitAfter(text, "/"), /(?<=\/)/],
		["account folders", (text: string) => splitAfter(text, "/"), /(?<=\/)/u],
		["host names", hostNameParts, /(?<=\.)(?=[^\s.]+\.[^\s.])|(?<= )|(?= )/],
	] as const)("keeps the same parts for %s", (_, split, previous) => {
		for (const text of texts()) {
			const parts = split(text);
			expect(parts, text).toEqual(text.split(previous));
			expect(parts.join("")).toBe(text);
		}
	});
});

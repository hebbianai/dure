import { describe, expect, it } from "vitest";
import { visiblePath } from "./visibleText";

describe("a path a person decides on", () => {
	it("reads as it is where everything in it can be seen", () => {
		for (const path of ["/work/my folder/한글", "/Users/dev/café (2026)/a-b_c", "/tmp/日本語/😀", "C:\\Users\\dev\\a b"])
			expect(visiblePath(path)).toBe(path);
	});

	it.each([
		["/work/cedar ", "/work/cedar\\u0020"],
		["/work/cedar /x", "/work/cedar\\u0020/x"],
		["/work/a  b", "/work/a\\u0020\\u0020b"],
		["/work/cedar\u3164", "/work/cedar\\u3164"],
		["/work/cedar\u2800", "/work/cedar\\u2800"],
		["/work/cedar\u115f", "/work/cedar\\u115f"],
		["/work/ce\u034fdar", "/work/ce\\u034fdar"],
		["/work/ce\u200bdar", "/work/ce\\u200bdar"],
		["/work/a\u00a0b", "/work/a\\u00a0b"],
		["/work/\u202egnp.exe", "/work/\\u202egnp.exe"],
		["/work/a\nb", "/work/a\\u000ab"],
		["/work/a\u{e0041}", "/work/a\\u{e0041}"],
		// A folder named like the spelling isn't the folder it spells.
		["/work/ce\\u200bdar", "/work/ce\\\\u200bdar"],
		["C:\\work\\a\u3164", "C:\\\\work\\\\a\\u3164"],
	])("spells out what can't be seen in %j", (path, shown) => {
		expect(visiblePath(path)).toBe(shown);
	});
});

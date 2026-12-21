import { describe, expect, it } from "vitest";
import { compactDurationIn } from "@/lib/ui/compactDuration";

describe("compactDurationIn", () => {
	it("says each part in the language's own narrow unit", () => {
		expect(compactDurationIn("en", [[45, "second"]])).toBe("45s");
		expect(compactDurationIn("en", [[10, "minute"]])).toBe("10m");
		expect(compactDurationIn("ko", [[45, "second"]])).toBe("45초");
		expect(compactDurationIn("ko", [[10, "minute"]])).toBe("10분");
	});

	it("joins the parts as the language joins units", () => {
		expect(compactDurationIn("en", [[2, "day"], [5, "hour"]])).toBe("2d 5h");
		expect(compactDurationIn("ko", [[2, "day"], [5, "hour"]])).toBe("2일 5시간");
	});

	it("keeps the width of a time that runs: two digits after the first part", () => {
		expect(compactDurationIn("en", [[2, "minute"], [5, "second"]], true)).toBe("2m 05s");
		expect(compactDurationIn("en", [[1, "hour"], [2, "minute"]], true)).toBe("1h 02m");
		expect(compactDurationIn("ko", [[1, "hour"], [2, "minute"]], true)).toBe("1시간 02분");
		expect(compactDurationIn("en", [[12, "minute"]], true)).toBe("12m");
	});

	it("says no letter put after a number by hand in a language that writes none", () => {
		for (const language of ["ko", "zh"]) {
			expect(compactDurationIn(language, [[1, "hour"], [5, "minute"]])).not.toMatch(/[a-z]/i);
		}
	});

	it("says nothing for no parts", () => {
		expect(compactDurationIn("en", [])).toBe("");
	});
});

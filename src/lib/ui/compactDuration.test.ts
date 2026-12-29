import { describe, expect, it } from "vitest";
import { compactDurationIn, rawDurationIn, timeUntilIn } from "@/lib/ui/compactDuration";

describe("compactDurationIn", () => {
	it("uses narrow units on request without changing the default formatter", () => {
		expect(compactDurationIn("en", [[5, "minute"]], "narrow")).toBe("5m");
		expect(compactDurationIn("en", [[5, "minute"]])).toBe("5 min");
		expect(compactDurationIn("ko", [[5, "minute"]], "narrow")).toBe("5분");
	});

	it("says each part in the language's own short unit", () => {
		expect(compactDurationIn("en", [[45, "second"]])).toBe("45 sec");
		expect(compactDurationIn("en", [[10, "minute"]])).toBe("10 min");
		expect(compactDurationIn("ko", [[45, "second"]])).toBe("45초");
		expect(compactDurationIn("ko", [[10, "minute"]])).toBe("10분");
	});

	it("puts a space between the parts, and pads none", () => {
		expect(compactDurationIn("en", [[1, "hour"], [5, "minute"]])).toBe("1 hr 5 min");
		expect(compactDurationIn("en", [[2, "day"], [5, "hour"]])).toBe("2 days 5 hr");
		expect(compactDurationIn("ko", [[1, "hour"], [5, "minute"]])).toBe("1시간 5분");
		expect(compactDurationIn("ko", [[2, "day"], [5, "hour"]])).toBe("2일 5시간");
	});

	it("says what is left in whole days or hours, never less than an hour", () => {
		const hour = 3_600_000;
		expect(timeUntilIn("en", 50 * hour, hour)).toBe("2 days");
		expect(timeUntilIn("en", 48.5 * hour, hour)).toBe("47 hr");
		expect(timeUntilIn("ko", hour, 2 * hour)).toBe("1시간");
	});

	it("says no Latin letter in a language that writes its units otherwise", () => {
		for (const language of ["ko", "ja", "zh"]) {
			expect(compactDurationIn(language, [[1, "hour"], [5, "minute"]])).not.toMatch(/[a-z]/i);
			expect(compactDurationIn(language, [[2, "day"], [45, "second"]])).not.toMatch(/[a-z]/i);
		}
	});

	it("leaves out a part that is zero, and says zero when all are", () => {
		expect(compactDurationIn("en", [[1, "hour"], [0, "minute"]])).toBe("1 hr");
		expect(compactDurationIn("en", [[0, "day"], [3, "hour"]])).toBe("3 hr");
		expect(compactDurationIn("en", [[0, "minute"], [0, "second"]])).toBe("0 sec");
		expect(compactDurationIn("en", [])).toBe("");
	});
});

describe("rawDurationIn", () => {
	it("says the raw form a computer keeps or sends in the language asked for", () => {
		expect(rawDurationIn("en", "1d 2h")).toBe("1 day 2 hr");
		expect(rawDurationIn("en", " 45m ")).toBe("45 min");
		expect(rawDurationIn("ko", "1d 2h")).toBe("1일 2시간");
		expect(rawDurationIn("ko", "3h 40m")).toBe("3시간 40분");
	});

	it("gives back text that is not in that form as it came", () => {
		expect(rawDurationIn("en", "soon")).toBe("soon");
		expect(rawDurationIn("ko", "3h 40x")).toBe("3h 40x");
		expect(rawDurationIn("en", "")).toBe("");
	});
});

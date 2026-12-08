import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import { clockTime, dayLabel, momentLabel } from "@/lib/team/teamTime";

const at = (year: number, month: number, day: number, hour = 9) =>
	new Date(year, month - 1, day, hour, 30).getTime();
const dayOf = (ms: number) => {
	const day = new Date(ms);
	day.setHours(0, 0, 0, 0);
	return day.getTime();
};

beforeEach(() => setLang("en"));
afterEach(() => setLang("en"));

describe("dayLabel", () => {
	const now = at(2027, 1, 2, 12);
	it("names today, yesterday, then a weekday within the week", () => {
		expect(dayLabel(dayOf(now), now)).toBe("Today");
		expect(dayLabel(dayOf(at(2027, 1, 1)), now)).toBe("Yesterday");
		// Four days back is the previous year, and still only a weekday.
		expect(dayLabel(dayOf(at(2026, 12, 29)), now)).toBe("Tuesday");
	});

	it("gives a date further back, with its year only for another year", () => {
		expect(dayLabel(dayOf(at(2026, 12, 1)), now)).toBe("Dec 1, 2026");
		expect(dayLabel(dayOf(at(2027, 1, 2)), at(2027, 3, 1))).toBe("Jan 2");
	});
});

describe("momentLabel", () => {
	it("is a time today and says the day otherwise", () => {
		const now = at(2027, 1, 2, 12);
		expect(momentLabel(at(2027, 1, 2, 9), now)).toBe(clockTime(at(2027, 1, 2, 9)));
		expect(momentLabel(at(2027, 1, 3, 9), now)).toBe("Sun 9:30 AM");
		expect(momentLabel(at(2026, 12, 1, 9), now)).toBe("Dec 1, 9:30 AM");
	});
});

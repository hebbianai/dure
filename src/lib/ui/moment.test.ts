import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import { clockTime, momentLabel } from "@/lib/ui/moment";

const at = (year: number, month: number, day: number, hour = 9) =>
	new Date(year, month - 1, day, hour, 30).getTime();

beforeEach(() => setLang("en"));
afterEach(() => setLang("en"));

describe("momentLabel", () => {
	it("is a time today and says the day otherwise", () => {
		const now = at(2027, 1, 2, 12);
		expect(momentLabel(at(2027, 1, 2, 9), now)).toBe(clockTime(at(2027, 1, 2, 9)));
		expect(momentLabel(at(2027, 1, 3, 9), now)).toBe("Sun 9:30 AM");
		expect(momentLabel(at(2026, 12, 1, 9), now)).toBe("Dec 1, 9:30 AM");
	});
});

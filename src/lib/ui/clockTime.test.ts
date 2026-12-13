import { describe, expect, it } from "vitest";
import { clockTimeLabel } from "@/lib/ui/clockTime";

describe("clockTimeLabel", () => {
	it("reads as a clock time today and adds the weekday on another day", () => {
		const now = new Date(2026, 10, 26, 1, 0).getTime();
		const today = new Date(2026, 10, 26, 3, 10).getTime();
		const tomorrow = new Date(2026, 10, 27, 3, 10).getTime();
		expect(clockTimeLabel(today, "en", now)).toBe("3:10 AM");
		expect(clockTimeLabel(tomorrow, "en", now)).toBe("Fri 3:10 AM");
	});
});

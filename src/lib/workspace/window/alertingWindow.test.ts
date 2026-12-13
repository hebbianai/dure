import { describe, expect, it } from "vitest";
import { alertingWindowLabel } from "@/lib/workspace/window/alertingWindow";

describe("alertingWindowLabel", () => {
	it("is the main window while it is open", () => {
		expect(alertingWindowLabel(["win-200-0", "main", "win-100-1"])).toBe(
			"main",
		);
	});

	it("is the full window torn out first once main is closed", () => {
		expect(
			alertingWindowLabel([
				"win-1700000000200-0",
				"win-1700000000100-3",
				"win-1700000000100-1",
			]),
		).toBe("win-1700000000100-1");
		// Numbers, not text: 99 ms came before 100 ms.
		expect(alertingWindowLabel(["win-100-0", "win-99-0"])).toBe("win-99-0");
	});

	it("is never a window that is not a full one", () => {
		expect(
			alertingWindowLabel(["win-popout-desk-1", "diff-1", "win-300-0"]),
		).toBe("win-300-0");
		expect(
			alertingWindowLabel(["win-popout-desk-1", "settings"]),
		).toBeUndefined();
		expect(alertingWindowLabel([])).toBeUndefined();
	});
});

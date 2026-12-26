import { describe, expect, it } from "vitest";
import { isMonoRowDetail } from "@/lib/spaces/rowInfoLine";

describe("a row's second line", () => {
	it("sets what the agent was told, and its conversation's title, in the UI font", () => {
		expect(isMonoRowDetail("activity")).toBe(false);
		expect(isMonoRowDetail("conversation")).toBe(false);
		expect(isMonoRowDetail("location")).toBe(true);
	});

	it("keeps a detail of unknown source in mono, as an older computer's phone rows are", () => {
		expect(isMonoRowDetail(undefined)).toBe(true);
		expect(isMonoRowDetail("a newer source")).toBe(true);
	});
});

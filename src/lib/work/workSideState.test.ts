import { describe, expect, it } from "vitest";
import {
	resolveWorkSideTab,
	stepWorkSideTab,
	WORK_SIDE_TABS,
} from "@/lib/work/workSideState";

describe("workSideState", () => {
	it("resolves a remembered tab when available, otherwise falls back to the first tab", () => {
		expect(resolveWorkSideTab("about", WORK_SIDE_TABS)).toBe("about");
		expect(resolveWorkSideTab("work", WORK_SIDE_TABS)).toBe("work");
		expect(resolveWorkSideTab("about", ["work"])).toBe("work");
		expect(resolveWorkSideTab("about", [])).toBe("work");
	});

	it("steps across tabs with arrow keys, Home, and End", () => {
		expect(stepWorkSideTab("work", WORK_SIDE_TABS, "ArrowRight")).toBe("about");
		expect(stepWorkSideTab("about", WORK_SIDE_TABS, "ArrowRight")).toBe("work");
		expect(stepWorkSideTab("work", WORK_SIDE_TABS, "ArrowLeft")).toBe("about");
		expect(stepWorkSideTab("about", WORK_SIDE_TABS, "ArrowLeft")).toBe("work");
		expect(stepWorkSideTab("about", WORK_SIDE_TABS, "Home")).toBe("work");
		expect(stepWorkSideTab("work", WORK_SIDE_TABS, "End")).toBe("about");
		expect(stepWorkSideTab("work", WORK_SIDE_TABS, "Enter")).toBeUndefined();
		expect(stepWorkSideTab("work", [], "ArrowRight")).toBeUndefined();
	});
});

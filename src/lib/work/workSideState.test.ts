import { describe, expect, it } from "vitest";
import {
	resolveWorkSideTab,
	stepWorkSideTab,
	workSideTabs,
} from "@/lib/work/workSideState";

describe("workSideState", () => {
	it("orders Work, optional Team, Files, and About", () => {
		expect(workSideTabs({ hasTeam: false })).toEqual([
			"work",
			"files",
			"about",
		]);
		expect(workSideTabs({ hasTeam: true })).toEqual([
			"work",
			"team",
			"files",
			"about",
		]);
	});

	it("offers Changes only for a reviewable conversation and restores it there", () => {
		const tabs = workSideTabs({ hasTeam: true, hasReview: true });
		expect(tabs).toEqual(["work", "team", "files", "review", "about"]);
		expect(resolveWorkSideTab("review", tabs)).toBe("review");
		expect(resolveWorkSideTab("review", workSideTabs({ hasTeam: true }))).toBe("work");
	});

	it("resolves a remembered tab when available, otherwise falls back to the first tab", () => {
		const withoutTeam = workSideTabs({ hasTeam: false });
		const withTeam = workSideTabs({ hasTeam: true });
		expect(resolveWorkSideTab("about", withoutTeam)).toBe("about");
		expect(resolveWorkSideTab("files", withoutTeam)).toBe("files");
		expect(resolveWorkSideTab("team", withTeam)).toBe("team");
		expect(resolveWorkSideTab("team", withoutTeam)).toBe("work");
		expect(resolveWorkSideTab("about", [])).toBe("work");
	});

	it("steps across tabs with arrow keys, Home, and End", () => {
		const tabs = workSideTabs({ hasTeam: true });
		expect(stepWorkSideTab("work", tabs, "ArrowRight")).toBe("team");
		expect(stepWorkSideTab("team", tabs, "ArrowRight")).toBe("files");
		expect(stepWorkSideTab("files", tabs, "ArrowRight")).toBe("about");
		expect(stepWorkSideTab("about", tabs, "ArrowRight")).toBe("work");
		expect(stepWorkSideTab("work", tabs, "ArrowLeft")).toBe("about");
		expect(stepWorkSideTab("about", tabs, "Home")).toBe("work");
		expect(stepWorkSideTab("work", tabs, "End")).toBe("about");
		expect(stepWorkSideTab("work", tabs, "Enter")).toBeUndefined();
		expect(stepWorkSideTab("work", [], "ArrowRight")).toBeUndefined();
	});
});

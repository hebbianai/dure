import { describe, expect, it } from "vitest";
import {
	isWorkSideRowTab,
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
		expect(workSideTabs({ hasTeam: false, hasTerminal: true })).toEqual([
			"work",
			"files",
			"terminal",
			"about",
		]);
		expect(
			workSideTabs({ hasWork: false, hasTeam: true, hasFiles: false }),
		).toEqual(["team", "about"]);
		expect(
			workSideTabs({
				hasWork: false,
				hasTeam: false,
				hasFiles: false,
				hasTerminal: true,
			}),
		).toEqual(["terminal", "about"]);
	});

	it("falls back away from work when work and files tabs are omitted", () => {
		const withTeam = workSideTabs({
			hasWork: false,
			hasTeam: true,
			hasFiles: false,
		});
		const withoutTeam = workSideTabs({
			hasWork: false,
			hasTeam: false,
			hasFiles: false,
		});
		expect(resolveWorkSideTab("work", withTeam)).toBe("team");
		expect(resolveWorkSideTab("files", withTeam)).toBe("team");
		expect(resolveWorkSideTab("work", withoutTeam)).toBe("about");
		expect(resolveWorkSideTab("about", withTeam)).toBe("about");
	});

	it("keeps review out of the side tab bar and falls back to work when resolved as a tab", () => {
		const tabs = workSideTabs({ hasTeam: true });
		expect(tabs).toEqual(["work", "team", "files", "about"]);
		expect(resolveWorkSideTab("review", tabs)).toBe("work");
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

	it("promotes Details (about) into the visible tab strip while keeping personal Shell in More", () => {
		expect(isWorkSideRowTab("work")).toBe(true);
		expect(isWorkSideRowTab("team")).toBe(true);
		expect(isWorkSideRowTab("files")).toBe(true);
		expect(isWorkSideRowTab("about")).toBe(true);
		expect(isWorkSideRowTab("terminal")).toBe(false);
	});
});
